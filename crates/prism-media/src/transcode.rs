use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use prism_core::{PrismError, Result};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::decision::PlaybackDecision;
use crate::hw::{HardwareProfile, HwBackend};

pub struct ActiveSession {
    pub id: String,
    pub user_id: String,
    pub item_id: String,
    pub work_dir: PathBuf,
    pub start_offset_secs: f64,
    pub decision: PlaybackDecision,
    pub last_access: Instant,
    pub child: Option<Child>,
}

/// Manages on-demand fMP4/CMAF HLS FFmpeg transcode & remux sessions inside `/cache/transcode/`.
/// Automatically reaps idle sessions and kills FFmpeg processes cleanly.
#[derive(Clone)]
pub struct TranscodeManager {
    cache_root: PathBuf,
    sessions: Arc<Mutex<HashMap<String, ActiveSession>>>,
}

impl TranscodeManager {
    pub fn new(cache_root: PathBuf) -> Self {
        let mgr = Self {
            cache_root,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        };
        let reaper = mgr.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            loop {
                interval.tick().await;
                reaper.reap_idle_sessions(Duration::from_secs(180)).await;
            }
        });
        mgr
    }

    pub async fn start_session(
        &self,
        user_id: String,
        item_id: String,
        source_path: &Path,
        start_offset_secs: f64,
        decision: PlaybackDecision,
        hw: &HardwareProfile,
    ) -> Result<String> {
        let session_id = Uuid::new_v4().to_string();
        let work_dir = self.cache_root.join(&session_id);
        tokio::fs::create_dir_all(&work_dir).await?;

        let playlist_path = work_dir.join("index.m3u8");
        let segment_pattern = work_dir.join("seg_%05d.m4s");

        let args = build_ffmpeg_hls_args(
            source_path,
            start_offset_secs,
            &decision,
            hw,
            &playlist_path,
            &segment_pattern,
        );

        info!(
            session_id = %session_id,
            method = ?decision.play_method,
            backend = ?decision.hw_backend,
            video_copy = decision.video_copy,
            start_offset_secs,
            "starting on-demand CMAF HLS ffmpeg session"
        );

        let mut child = Command::new("ffmpeg")
            .args(&args)
            .current_dir(&work_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| PrismError::Internal(format!("failed to spawn ffmpeg: {e}")))?;

        // CRITICAL: Drain stderr asynchronously so ffmpeg never deadlocks on a full 64KB OS pipe buffer,
        // while keeping the last few lines for actionable error diagnostics if ffmpeg exits early.
        let stderr_tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        if let Some(stderr) = child.stderr.take() {
            let tail_buf = stderr_tail.clone();
            let sid = session_id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    debug!(session_id = %sid, ffmpeg = %line, "ffmpeg stderr");
                    let mut buf = tail_buf.lock().await;
                    if buf.len() >= 12 {
                        buf.remove(0);
                    }
                    buf.push(line);
                }
            });
        }

        {
            let mut map = self.sessions.lock().await;
            // Clean up any previous session for the same (user, item) to avoid runaway ffmpeg procs
            let stale_ids: Vec<String> = map
                .values()
                .filter(|s| s.user_id == user_id && s.item_id == item_id)
                .map(|s| s.id.clone())
                .collect();
            for stale_id in stale_ids {
                if let Some(mut old) = map.remove(&stale_id) {
                    if let Some(ref mut c) = old.child {
                        let _ = c.kill().await;
                    }
                    let old_dir = old.work_dir;
                    tokio::spawn(async move {
                        let _ = tokio::fs::remove_dir_all(old_dir).await;
                    });
                }
            }

            map.insert(
                session_id.clone(),
                ActiveSession {
                    id: session_id.clone(),
                    user_id,
                    item_id,
                    work_dir: work_dir.clone(),
                    start_offset_secs,
                    decision,
                    last_access: Instant::now(),
                    child: Some(child),
                },
            );
        }

        // Wait up to 15s for init.mp4 + index.m3u8 + first segment so Safari/hls.js starts cleanly
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if playlist_path.exists() {
                if let Ok(text) = tokio::fs::read_to_string(&playlist_path).await {
                    if text.contains("seg_00000.m4s") {
                        return Ok(session_id);
                    }
                }
            }
            // Check if ffmpeg exited early with an error
            let exited_err = {
                let mut map = self.sessions.lock().await;
                if let Some(sess) = map.get_mut(&session_id) {
                    if let Some(ref mut child) = sess.child {
                        match child.try_wait() {
                            Ok(Some(status)) if !status.success() => Some(status.code()),
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(code) = exited_err {
                // Brief grace period for stderr reader task to finish flushing final lines
                tokio::time::sleep(Duration::from_millis(50)).await;
                let tail = stderr_tail.lock().await.join(" | ");
                warn!(session_id = %session_id, code = ?code, stderr = %tail, "ffmpeg exited early");
                self.stop_session(&session_id).await;
                let detail = if tail.is_empty() {
                    format!("ffmpeg transcode exited early with status {code:?}")
                } else {
                    format!("ffmpeg exited ({code:?}): {tail}")
                };
                return Err(PrismError::Internal(detail));
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }

        if playlist_path.exists() {
            Ok(session_id)
        } else {
            self.stop_session(&session_id).await;
            Err(PrismError::Internal(
                "timed out waiting for HLS playlist generation".to_string(),
            ))
        }
    }

    pub async fn get_session_file(
        &self,
        session_id: &str,
        user_id: &str,
        file_name: &str,
    ) -> Result<PathBuf> {
        // Strict filename sanitization (no path traversal)
        if file_name.contains('/') || file_name.contains('\\') || file_name.contains("..") {
            return Err(PrismError::BadRequest("invalid HLS file name".to_string()));
        }

        let work_dir = {
            let mut map = self.sessions.lock().await;
            let sess = map
                .get_mut(session_id)
                .ok_or_else(|| PrismError::NotFound("transcode session not found".to_string()))?;
            if sess.user_id != user_id {
                return Err(PrismError::NotFound(
                    "transcode session not found".to_string(),
                ));
            }
            sess.last_access = Instant::now();
            sess.work_dir.clone()
        };

        let target = work_dir.join(file_name);
        if target.exists() {
            return Ok(target);
        }

        // Briefly wait if segment is currently being finalized by ffmpeg
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if target.exists() {
                return Ok(target);
            }
        }

        Err(PrismError::NotFound("HLS segment not ready".to_string()))
    }

    pub async fn stop_session_for_user(&self, session_id: &str, user_id: &str) {
        let should_stop = {
            let map = self.sessions.lock().await;
            map.get(session_id)
                .map(|s| s.user_id == user_id)
                .unwrap_or(false)
        };
        if should_stop {
            self.stop_session(session_id).await;
        }
    }

    pub async fn stop_session(&self, session_id: &str) {
        let removed = {
            let mut map = self.sessions.lock().await;
            map.remove(session_id)
        };
        if let Some(mut sess) = removed {
            if let Some(ref mut child) = sess.child {
                let _ = child.kill().await;
            }
            let _ = tokio::fs::remove_dir_all(&sess.work_dir).await;
            info!(session_id = %session_id, "stopped and cleaned transcode session");
        }
    }

    async fn reap_idle_sessions(&self, max_idle: Duration) {
        let expired: Vec<String> = {
            let map = self.sessions.lock().await;
            map.values()
                .filter(|s| s.last_access.elapsed() > max_idle)
                .map(|s| s.id.clone())
                .collect()
        };
        for id in expired {
            warn!(session_id = %id, "reaping idle transcode session");
            self.stop_session(&id).await;
        }
    }
}

fn build_ffmpeg_hls_args(
    source_path: &Path,
    start_offset_secs: f64,
    decision: &PlaybackDecision,
    hw: &HardwareProfile,
    playlist_path: &Path,
    segment_pattern: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-y".into(),
    ];

    // Hardware input initialization when transcoding video
    if !decision.video_copy {
        match decision.hw_backend {
            HwBackend::Nvenc => {
                args.extend(["-hwaccel".into(), "cuda".into()]);
            }
            HwBackend::Vaapi => {
                if let Some(ref dev) = hw.active_device {
                    args.extend([
                        "-vaapi_device".into(),
                        dev.clone(),
                        "-hwaccel".into(),
                        "vaapi".into(),
                        "-hwaccel_output_format".into(),
                        "vaapi".into(),
                    ]);
                }
            }
            _ => {}
        }
    }

    if start_offset_secs > 0.5 {
        args.extend(["-ss".into(), format!("{start_offset_secs:.3}")]);
    }

    args.extend(["-i".into(), source_path.to_string_lossy().to_string()]);

    // Stream mapping: first video stream + selected audio stream (no embedded subs in HLS video stream)
    args.extend(["-map".into(), "0:v:0".into()]);
    if let Some(audio_idx) = decision.selected_audio_stream {
        args.extend(["-map".into(), format!("0:{audio_idx}")]);
    } else {
        args.extend(["-map".into(), "0:a:0?".into()]);
    }
    args.push("-sn".into());

    // Video encoding / copy
    if decision.video_copy {
        args.extend(["-c:v".into(), "copy".into()]);
        if decision.target_video_codec == "hevc" || decision.target_video_codec == "h265" {
            // CRITICAL FOR SAFARI: Apple AVFoundation / MMS requires `hvc1` box tag in fMP4!
            args.extend(["-tag:v".into(), "hvc1".into()]);
        }
    } else {
        let bitrate_k = (decision.target_bitrate_bps.unwrap_or(8_000_000) / 1000).clamp(800, 40_000);
        let maxrate_k = (bitrate_k as f64 * 1.25) as i64;
        let bufsize_k = bitrate_k * 2;
        let mut vf_parts: Vec<String> = Vec::new();

        match decision.hw_backend {
            HwBackend::Nvenc => {
                if decision.hdr_tonemap {
                    vf_parts.push(
                        "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p".into(),
                    );
                } else if decision.target_video_codec != "hevc" {
                    vf_parts.push("format=yuv420p".into());
                }
                if let Some(h) = decision.target_height {
                    vf_parts.push(format!("scale=-2:{h}"));
                }
                if !vf_parts.is_empty() {
                    args.extend(["-vf".into(), vf_parts.join(",")]);
                }
                let enc = if decision.target_video_codec == "hevc" {
                    "hevc_nvenc"
                } else {
                    "h264_nvenc"
                };
                args.extend([
                    "-c:v".into(),
                    enc.into(),
                    "-preset".into(),
                    "p4".into(),
                    "-tune".into(),
                    "hq".into(),
                    "-rc".into(),
                    "vbr".into(),
                    "-b:v".into(),
                    format!("{bitrate_k}k"),
                    "-maxrate".into(),
                    format!("{maxrate_k}k"),
                    "-bufsize".into(),
                    format!("{bufsize_k}k"),
                ]);
                if enc == "hevc_nvenc" {
                    args.extend(["-tag:v".into(), "hvc1".into()]);
                }
            }
            HwBackend::Vaapi => {
                if let Some(h) = decision.target_height {
                    vf_parts.push(format!("scale_vaapi=w=-2:h={h}:format=nv12"));
                } else {
                    vf_parts.push("scale_vaapi=format=nv12".into());
                }
                args.extend(["-vf".into(), vf_parts.join(",")]);
                let enc = if decision.target_video_codec == "hevc" {
                    "hevc_vaapi"
                } else {
                    "h264_vaapi"
                };
                args.extend([
                    "-c:v".into(),
                    enc.into(),
                    "-b:v".into(),
                    format!("{bitrate_k}k"),
                    "-maxrate".into(),
                    format!("{maxrate_k}k"),
                    "-bufsize".into(),
                    format!("{bufsize_k}k"),
                ]);
                if enc == "hevc_vaapi" {
                    args.extend(["-tag:v".into(), "hvc1".into()]);
                }
            }
            HwBackend::VideoToolbox => {
                if decision.target_video_codec != "hevc" {
                    vf_parts.push("format=yuv420p".into());
                }
                if let Some(h) = decision.target_height {
                    vf_parts.push(format!("scale=-2:{h}"));
                }
                if !vf_parts.is_empty() {
                    args.extend(["-vf".into(), vf_parts.join(",")]);
                }
                let enc = if decision.target_video_codec == "hevc" {
                    "hevc_videotoolbox"
                } else {
                    "h264_videotoolbox"
                };
                args.extend([
                    "-c:v".into(),
                    enc.into(),
                    "-b:v".into(),
                    format!("{bitrate_k}k"),
                ]);
                if enc == "hevc_videotoolbox" {
                    args.extend(["-tag:v".into(), "hvc1".into()]);
                }
            }
            HwBackend::Cpu | HwBackend::Qsv => {
                if decision.hdr_tonemap {
                    vf_parts.push(
                        "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p".into(),
                    );
                } else {
                    vf_parts.push("format=yuv420p".into());
                }
                if let Some(h) = decision.target_height {
                    vf_parts.push(format!("scale=-2:{h}"));
                }
                args.extend(["-vf".into(), vf_parts.join(",")]);
                let threads = hw.cpu_threads.clamp(2, 16);
                args.extend([
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                    "-profile:v".into(),
                    "high".into(),
                    "-threads".into(),
                    threads.to_string(),
                    "-b:v".into(),
                    format!("{bitrate_k}k"),
                    "-maxrate".into(),
                    format!("{maxrate_k}k"),
                    "-bufsize".into(),
                    format!("{bufsize_k}k"),
                ]);
            }
        }

        // Keyframe interval aligned to 4s HLS segments
        args.extend([
            "-g".into(),
            "96".into(),
            "-keyint_min".into(),
            "48".into(),
            "-sc_threshold".into(),
            "0".into(),
        ]);
    }

    // Audio encoding / copy (TrueHD / DTS-HD MA -> clean stereo AAC-LC 256k for universal mobile/Safari)
    if decision.audio_copy {
        args.extend(["-c:a".into(), "copy".into()]);
    } else {
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-ac".into(),
            "2".into(),
            "-b:a".into(),
            "256k".into(),
            "-ar".into(),
            "48000".into(),
        ]);
    }

    // CMAF fMP4 HLS output (native to both Safari ManagedMediaSource and Chrome/Firefox hls.js)
    // `temp_file` writes segments/playlists atomically so clients never read half-written files.
    // `avoid_negative_ts make_zero` keeps PTS/DTS monotonic after fast `-ss` remux seeks.
    args.extend([
        "-avoid_negative_ts".into(),
        "make_zero".into(),
        "-f".into(),
        "hls".into(),
        "-hls_time".into(),
        "4".into(),
        "-hls_list_size".into(),
        "0".into(),
        "-hls_playlist_type".into(),
        "event".into(),
        "-hls_segment_type".into(),
        "fmp4".into(),
        "-hls_fmp4_init_filename".into(),
        "init.mp4".into(),
        "-hls_flags".into(),
        "independent_segments+temp_file".into(),
        "-hls_segment_filename".into(),
        segment_pattern.to_string_lossy().to_string(),
        playlist_path.to_string_lossy().to_string(),
    ]);

    args
}
