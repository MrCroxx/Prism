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

/// Pause ffmpeg once it has produced this many 4s segments ahead of playback (30 * 4s = 120s).
const THROTTLE_PAUSE_AHEAD_SEGS: u64 = 30;
/// Resume a paused ffmpeg once lookahead drops below this many segments (15 * 4s = 60s).
const THROTTLE_RESUME_AHEAD_SEGS: u64 = 15;
/// Always keep at least this many played segments behind the playhead (30 * 4s = 120s) for instant
/// short backward seeks even when pruning a long high-bitrate movie.
const MIN_BACK_BUFFER_SEGS: u64 = 30;
/// Default per-session cache budget (1.5 GiB) so multiple streams fit safely inside a 4 GiB tmpfs.
/// Overridable via `PRISM_SESSION_CACHE_MB`.
const DEFAULT_SESSION_CACHE_MB: u64 = 1536;

pub struct ActiveSession {
    pub id: String,
    pub user_id: String,
    pub item_id: String,
    pub work_dir: PathBuf,
    pub start_offset_secs: f64,
    pub decision: PlaybackDecision,
    pub last_access: Instant,
    pub child: Option<Child>,
    pub highest_requested_seg: u64,
    pub highest_produced_seg: u64,
    pub pruned_before_seg: u64,
    pub throttled: bool,
}

/// Manages on-demand fMP4/CMAF HLS FFmpeg transcode & remux sessions inside `/cache/transcode/`.
/// Throttles ahead-of-playback encoding (SIGSTOP/SIGCONT), prunes oldest played segments under a
/// rolling cache budget, cleans orphaned directories on startup, and reaps idle sessions cleanly.
#[derive(Clone)]
pub struct TranscodeManager {
    cache_root: PathBuf,
    session_max_bytes: u64,
    sessions: Arc<Mutex<HashMap<String, ActiveSession>>>,
}

impl TranscodeManager {
    pub fn new(cache_root: PathBuf) -> Self {
        // Sweep orphaned session dirs left behind by crashes/restarts so tmpfs never leaks.
        cleanup_orphaned_cache_dirs(&cache_root);

        let session_cache_mb = std::env::var("PRISM_SESSION_CACHE_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_SESSION_CACHE_MB)
            .clamp(256, 16_384);

        let mgr = Self {
            cache_root,
            session_max_bytes: session_cache_mb * 1024 * 1024,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        };
        let supervisor = mgr.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            let mut idle_ticks: u32 = 0;
            loop {
                tick.tick().await;
                supervisor.maintain_sessions().await;
                idle_ticks = idle_ticks.wrapping_add(1);
                if idle_ticks % 15 == 0 {
                    supervisor.reap_idle_sessions(Duration::from_secs(180)).await;
                }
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
                    highest_requested_seg: 0,
                    highest_produced_seg: 0,
                    pruned_before_seg: 0,
                    throttled: false,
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

        let requested_seg = parse_segment_index(file_name);

        let (work_dir, pruned_before_seg) = {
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

            if let Some(seg_idx) = requested_seg {
                if seg_idx > sess.highest_requested_seg {
                    sess.highest_requested_seg = seg_idx;
                }
                let need_resume = sess.throttled
                    && (sess.highest_produced_seg
                        < sess
                            .highest_requested_seg
                            .saturating_add(THROTTLE_RESUME_AHEAD_SEGS)
                        || !sess.work_dir.join(file_name).exists());
                if need_resume {
                    if let Some(pid) = sess.child.as_ref().and_then(|c| c.id()) {
                        resume_process(pid);
                        sess.throttled = false;
                        debug!(
                            session_id = %session_id,
                            seg_idx,
                            highest_produced = sess.highest_produced_seg,
                            "resumed throttled ffmpeg session"
                        );
                    }
                }
            }

            (sess.work_dir.clone(), sess.pruned_before_seg)
        };

        let target = work_dir.join(file_name);
        if target.exists() {
            return Ok(target);
        }

        // Distinguish a pruned historical segment (HTTP 410 Gone) from a not-yet-encoded segment
        // so the player can seamlessly open a fresh seek session without falling back to transcode.
        if let Some(seg_idx) = requested_seg {
            if seg_idx < pruned_before_seg {
                return Err(PrismError::Gone(
                    "HLS segment pruned from rolling cache".to_string(),
                ));
            }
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

    async fn maintain_sessions(&self) {
        let snapshots: Vec<(String, PathBuf, u64)> = {
            let map = self.sessions.lock().await;
            map.values()
                .map(|s| (s.id.clone(), s.work_dir.clone(), s.highest_requested_seg))
                .collect()
        };

        for (sid, work_dir, req_seg_snap) in snapshots {
            let segs = scan_session_segments(&work_dir).await;
            let highest_produced = segs.last().map(|(idx, _, _)| *idx).unwrap_or(0);

            // 1. Prune oldest already-played segments when session cache exceeds soft budget
            let pruned_before =
                prune_old_segments(&segs, req_seg_snap, self.session_max_bytes).await;

            // 2. Update session state and throttle/resume ffmpeg ahead-of-playback buffer
            let mut map = self.sessions.lock().await;
            let Some(sess) = map.get_mut(&sid) else {
                continue;
            };
            sess.highest_produced_seg = sess.highest_produced_seg.max(highest_produced);
            if pruned_before > sess.pruned_before_seg {
                sess.pruned_before_seg = pruned_before;
                debug!(
                    session_id = %sid,
                    pruned_before,
                    "pruned old HLS segments to keep session within cache budget"
                );
            }

            let Some(ref mut child) = sess.child else {
                continue;
            };
            // Check if ffmpeg already finished naturally
            if matches!(child.try_wait(), Ok(Some(_))) {
                sess.throttled = false;
                continue;
            }
            let Some(pid) = child.id() else {
                continue;
            };

            let ahead = sess
                .highest_produced_seg
                .saturating_sub(sess.highest_requested_seg);
            if !sess.throttled && ahead >= THROTTLE_PAUSE_AHEAD_SEGS {
                if pause_process(pid) {
                    sess.throttled = true;
                    debug!(
                        session_id = %sid,
                        ahead_segs = ahead,
                        highest_produced = sess.highest_produced_seg,
                        highest_requested = sess.highest_requested_seg,
                        "throttled ffmpeg ahead-of-playback buffer"
                    );
                }
            } else if sess.throttled && ahead < THROTTLE_RESUME_AHEAD_SEGS {
                if resume_process(pid) {
                    sess.throttled = false;
                    debug!(
                        session_id = %sid,
                        ahead_segs = ahead,
                        "resumed throttled ffmpeg session"
                    );
                }
            }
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

fn parse_segment_index(file_name: &str) -> Option<u64> {
    file_name
        .strip_prefix("seg_")?
        .strip_suffix(".m4s")?
        .parse::<u64>()
        .ok()
}

fn cleanup_orphaned_cache_dirs(cache_root: &Path) {
    let Ok(entries) = std::fs::read_dir(cache_root) else {
        return;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    if removed > 0 {
        info!(
            removed,
            cache_root = %cache_root.display(),
            "cleaned orphaned transcode cache directories on startup"
        );
    }
}

async fn scan_session_segments(work_dir: &Path) -> Vec<(u64, u64, PathBuf)> {
    let mut out = Vec::new();
    let Ok(mut rd) = tokio::fs::read_dir(work_dir).await else {
        return out;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(idx) = parse_segment_index(name_str) else {
            continue;
        };
        let size = entry.metadata().await.map(|m| m.len()).unwrap_or(0);
        out.push((idx, size, entry.path()));
    }
    out.sort_unstable_by_key(|(idx, _, _)| *idx);
    out
}

/// Prunes oldest already-played `.m4s` segments when a session exceeds `max_bytes`, always keeping
/// at least `MIN_BACK_BUFFER_SEGS` behind `highest_requested_seg`. Returns the new `pruned_before`
/// segment index (0 if nothing was deleted).
async fn prune_old_segments(
    segs: &[(u64, u64, PathBuf)],
    highest_requested_seg: u64,
    max_bytes: u64,
) -> u64 {
    let mut total_bytes: u64 = segs.iter().map(|(_, sz, _)| *sz).sum();
    if total_bytes <= max_bytes {
        return 0;
    }

    let target_bytes = (max_bytes * 80) / 100;
    let keep_from = highest_requested_seg.saturating_sub(MIN_BACK_BUFFER_SEGS);
    let mut pruned_before: u64 = 0;

    for (idx, sz, path) in segs {
        if total_bytes <= target_bytes || *idx >= keep_from {
            break;
        }
        if tokio::fs::remove_file(path).await.is_ok() {
            total_bytes = total_bytes.saturating_sub(*sz);
            pruned_before = pruned_before.max(idx + 1);
        }
    }

    pruned_before
}

#[cfg(unix)]
fn send_signal(pid: u32, sig: i32) -> bool {
    let Ok(raw_pid) = i32::try_from(pid) else {
        return false;
    };
    if raw_pid <= 0 {
        return false;
    }
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // SAFETY: `raw_pid` is strictly positive (single process target) and `sig` is SIGSTOP/SIGCONT.
    unsafe { kill(raw_pid, sig) == 0 }
}

#[cfg(unix)]
fn pause_process(pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    const SIGSTOP: i32 = 17;
    #[cfg(not(target_os = "macos"))]
    const SIGSTOP: i32 = 19;
    send_signal(pid, SIGSTOP)
}

#[cfg(unix)]
fn resume_process(pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    const SIGCONT: i32 = 19;
    #[cfg(not(target_os = "macos"))]
    const SIGCONT: i32 = 18;
    send_signal(pid, SIGCONT)
}

#[cfg(not(unix))]
fn pause_process(_pid: u32) -> bool {
    false
}

#[cfg(not(unix))]
fn resume_process(_pid: u32) -> bool {
    false
}

fn build_sw_video_filter(decision: &PlaybackDecision, eff_out_h: i32) -> Option<String> {
    let is_uhd = eff_out_h > 1200;

    if decision.hdr_tonemap {
        let tin = match decision.source_color_transfer.as_deref() {
            Some("arib-std-b67") => "arib-std-b67",
            _ => "smpte2084",
        };
        let dither = if is_uhd { "ordered" } else { "error_diffusion" };
        // Scale down inside the initial BT.2020 zscale pass when downscaling (4x faster on 4K->1080p),
        // convert directly to 32-bit linear float RGB (`gbrpf32le`) with BT.709 primaries in one pass,
        // apply Mobius tone mapping with highlight desaturation, then dither to BT.709 TV-range 8-bit.
        let first_zscale = if let Some(h) = decision.target_height {
            format!(
                "zscale=w=-2:h={h}:f=lanczos:t=linear:npl=100:p=bt709:min=bt2020nc:m=bt709:pin=bt2020:tin={tin}"
            )
        } else {
            format!(
                "zscale=t=linear:npl=100:p=bt709:min=bt2020nc:m=bt709:pin=bt2020:tin={tin}"
            )
        };
        return Some(format!(
            "{first_zscale},format=gbrpf32le,tonemap=tonemap=mobius:desat=2,zscale=t=bt709:m=bt709:r=tv:d={dither},format=yuv420p"
        ));
    }

    let sws_dither = if is_uhd { "bayer" } else { "ed" };
    let need_8bit = decision.target_video_codec != "hevc";

    // Always scale BEFORE dropping 10-bit to 8-bit, and enable Lanczos + error-diffusion/Bayer
    // dithering to avoid gradient banding on 10-bit anime & cinema sources.
    match (decision.target_height, need_8bit) {
        (Some(h), true) => Some(format!(
            "scale=-2:{h}:flags=lanczos+accurate_rnd+full_chroma_int:sws_dither={sws_dither},format=yuv420p"
        )),
        (None, true) => Some(format!(
            "scale=flags=lanczos+accurate_rnd+full_chroma_int:sws_dither={sws_dither},format=yuv420p"
        )),
        (Some(h), false) => Some(format!(
            "scale=-2:{h}:flags=lanczos+accurate_rnd+full_chroma_int"
        )),
        (None, false) => None,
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

    let vaapi_has_hw_tonemap = hw
        .backends
        .iter()
        .find(|b| b.backend == HwBackend::Vaapi)
        .map(|b| b.hdr_tonemap)
        .unwrap_or(false);
    let vaapi_sw_tonemap =
        decision.hw_backend == HwBackend::Vaapi && decision.hdr_tonemap && !vaapi_has_hw_tonemap;

    // Hardware input initialization & filter threading when transcoding video
    if !decision.video_copy {
        if decision.hdr_tonemap {
            let filter_threads = hw.cpu_threads.clamp(2, 16);
            args.extend(["-filter_threads".into(), filter_threads.to_string()]);
        }

        match decision.hw_backend {
            HwBackend::Nvenc => {
                args.extend(["-hwaccel".into(), "cuda".into()]);
            }
            HwBackend::Vaapi => {
                if let Some(ref dev) = hw.active_device {
                    args.extend(["-vaapi_device".into(), dev.clone()]);
                    if !vaapi_sw_tonemap {
                        args.extend([
                            "-hwaccel".into(),
                            "vaapi".into(),
                            "-hwaccel_output_format".into(),
                            "vaapi".into(),
                        ]);
                    }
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
        let eff_out_h = decision
            .effective_output_height
            .or(decision.target_height)
            .unwrap_or(1080);
        // `None` means "原画" (Original / uncapped): run pure unconstrained CRF/CQ without any
        // VBV bitrate cap. `Some(bps)` enforces the selected quality tier's max bitrate ceiling.
        let cap_bitrate_k = decision
            .target_bitrate_bps
            .map(|bps| (bps / 1000).clamp(800, 100_000));

        match decision.hw_backend {
            HwBackend::Nvenc => {
                if let Some(vf) = build_sw_video_filter(decision, eff_out_h) {
                    args.extend(["-vf".into(), vf]);
                }
                let enc = if decision.target_video_codec == "hevc" {
                    "hevc_nvenc"
                } else {
                    "h264_nvenc"
                };
                let cq = if cap_bitrate_k.is_some() { "19" } else { "16" };
                args.extend([
                    "-c:v".into(),
                    enc.into(),
                    "-preset".into(),
                    "p5".into(),
                    "-tune".into(),
                    "hq".into(),
                    "-rc".into(),
                    "vbr".into(),
                    "-cq".into(),
                    cq.into(),
                    "-b:v".into(),
                    "0".into(),
                ]);
                if let Some(maxrate_k) = cap_bitrate_k {
                    let bufsize_k = maxrate_k * 2;
                    args.extend([
                        "-maxrate".into(),
                        format!("{maxrate_k}k"),
                        "-bufsize".into(),
                        format!("{bufsize_k}k"),
                    ]);
                }
                args.extend([
                    "-spatial-aq".into(),
                    "1".into(),
                    "-temporal-aq".into(),
                    "1".into(),
                    "-forced-idr".into(),
                    "1".into(),
                    "-g".into(),
                    "120".into(),
                ]);
                if enc == "hevc_nvenc" {
                    args.extend(["-tag:v".into(), "hvc1".into()]);
                }
            }
            HwBackend::Vaapi => {
                let vf = if decision.hdr_tonemap {
                    if vaapi_has_hw_tonemap {
                        if let Some(h) = decision.target_height {
                            format!(
                                "scale_vaapi=w=-2:h={h},tonemap_vaapi=format=nv12:m=bt709:p=bt709:t=bt709"
                            )
                        } else {
                            "tonemap_vaapi=format=nv12:m=bt709:p=bt709:t=bt709".into()
                        }
                    } else {
                        // Fallback to software Mobius tone-mapping then upload to VA-API surface
                        let sw = build_sw_video_filter(decision, eff_out_h)
                            .unwrap_or_else(|| "format=nv12".into());
                        format!("{sw},format=nv12,hwupload")
                    }
                } else if let Some(h) = decision.target_height {
                    format!("scale_vaapi=w=-2:h={h}:format=nv12")
                } else {
                    "scale_vaapi=format=nv12".into()
                };
                args.extend(["-vf".into(), vf]);
                let enc = if decision.target_video_codec == "hevc" {
                    "hevc_vaapi"
                } else {
                    "h264_vaapi"
                };
                args.extend(["-c:v".into(), enc.into()]);
                if let Some(bitrate_k) = cap_bitrate_k {
                    let bufsize_k = bitrate_k * 2;
                    args.extend([
                        "-rc_mode".into(),
                        "VBR".into(),
                        "-b:v".into(),
                        format!("{bitrate_k}k"),
                        "-maxrate".into(),
                        format!("{bitrate_k}k"),
                        "-bufsize".into(),
                        format!("{bufsize_k}k"),
                    ]);
                } else {
                    // Uncapped constant-quality mode supported by both Intel and AMD Mesa VA-API
                    args.extend(["-rc_mode".into(), "CQP".into(), "-qp".into(), "18".into()]);
                }
                args.extend(["-g".into(), "120".into()]);
                if enc == "hevc_vaapi" {
                    args.extend(["-tag:v".into(), "hvc1".into()]);
                }
            }
            HwBackend::VideoToolbox => {
                if let Some(vf) = build_sw_video_filter(decision, eff_out_h) {
                    args.extend(["-vf".into(), vf]);
                }
                let enc = if decision.target_video_codec == "hevc" {
                    "hevc_videotoolbox"
                } else {
                    "h264_videotoolbox"
                };
                args.extend(["-c:v".into(), enc.into()]);
                if let Some(bitrate_k) = cap_bitrate_k {
                    let bufsize_k = bitrate_k * 2;
                    args.extend([
                        "-b:v".into(),
                        format!("{bitrate_k}k"),
                        "-maxrate".into(),
                        format!("{bitrate_k}k"),
                        "-bufsize".into(),
                        format!("{bufsize_k}k"),
                    ]);
                } else {
                    args.extend(["-q:v".into(), "75".into()]);
                }
                args.extend(["-g".into(), "120".into()]);
                if enc == "hevc_videotoolbox" {
                    args.extend(["-tag:v".into(), "hvc1".into()]);
                }
            }
            HwBackend::Cpu | HwBackend::Qsv => {
                if let Some(vf) = build_sw_video_filter(decision, eff_out_h) {
                    args.extend(["-vf".into(), vf]);
                }
                let threads = hw.cpu_threads.clamp(2, 16);
                let preset = if eff_out_h > 1200 {
                    if decision.hdr_tonemap {
                        "veryfast"
                    } else if hw.cpu_threads >= 16 {
                        "faster"
                    } else {
                        "veryfast"
                    }
                } else if hw.cpu_threads >= 12 {
                    "fast"
                } else if hw.cpu_threads >= 6 {
                    "faster"
                } else {
                    "veryfast"
                };
                let crf = if cap_bitrate_k.is_some() { "18" } else { "16" };
                args.extend([
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    preset.into(),
                    "-crf".into(),
                    crf.into(),
                    "-profile:v".into(),
                    "high".into(),
                    "-threads".into(),
                    threads.to_string(),
                ]);
                if let Some(maxrate_k) = cap_bitrate_k {
                    let bufsize_k = maxrate_k * 2;
                    args.extend([
                        "-maxrate".into(),
                        format!("{maxrate_k}k"),
                        "-bufsize".into(),
                        format!("{bufsize_k}k"),
                    ]);
                }
                args.extend([
                    // Allow scene-cut IDR keyframes while capping max GOP; exact 4s segment
                    // boundaries are enforced below via `-force_key_frames`.
                    "-g".into(),
                    "240".into(),
                    "-keyint_min".into(),
                    "24".into(),
                ]);
            }
        }

        // Explicitly tag BT.709 VUI color metadata for HDR->SDR and HD SDR outputs so browsers
        // never misinterpret untagged H.264 streams as BT.601.
        let is_hdr_passthrough = !decision.hdr_tonemap
            && matches!(
                decision.source_color_transfer.as_deref(),
                Some("smpte2084" | "arib-std-b67")
            );
        if decision.hdr_tonemap || (!is_hdr_passthrough && eff_out_h >= 700) {
            args.extend([
                "-colorspace".into(),
                "bt709".into(),
                "-color_primaries".into(),
                "bt709".into(),
                "-color_trc".into(),
                "bt709".into(),
                "-color_range".into(),
                "tv".into(),
            ]);
        }

        // Align HLS 4s segment boundaries for any source framerate (23.976/24/25/30/60fps)
        // WITHOUT disabling scene-cut keyframes (`-sc_threshold 0` degrades cuts severely).
        args.extend([
            "-force_key_frames".into(),
            "expr:gte(t,n_forced*4)".into(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::PlayMethod;

    fn sample_hw(threads: usize, backend: HwBackend) -> HardwareProfile {
        HardwareProfile {
            ffmpeg_version: "test".into(),
            cpu_threads: threads,
            requested_mode: "auto".into(),
            active_backend: backend,
            active_device: (backend == HwBackend::Vaapi).then(|| "/dev/dri/renderD128".into()),
            backends: vec![],
        }
    }

    fn sample_transcode_decision() -> PlaybackDecision {
        PlaybackDecision {
            play_method: PlayMethod::Transcode,
            video_copy: false,
            audio_copy: false,
            target_video_codec: "h264".into(),
            target_audio_codec: "aac".into(),
            target_height: None,
            target_bitrate_bps: None,
            hdr_tonemap: false,
            hw_backend: HwBackend::Cpu,
            selected_audio_stream: Some(1),
            user_quality_capped: false,
            effective_output_height: Some(1080),
            source_color_transfer: None,
            reasons: vec![],
        }
    }

    #[test]
    fn cpu_original_transcode_is_pure_uncapped_crf16() {
        let dec = sample_transcode_decision();
        let hw = sample_hw(32, HwBackend::Cpu);
        let args = build_ffmpeg_hls_args(
            Path::new("/media/ep1.mkv"),
            0.0,
            &dec,
            &hw,
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );

        assert!(args.windows(2).any(|w| w == ["-preset", "fast"]));
        assert!(args.windows(2).any(|w| w == ["-crf", "16"]));
        assert!(!args.iter().any(|a| a == "-maxrate"));
        assert!(!args.iter().any(|a| a == "-bufsize"));
        assert!(!args.iter().any(|a| a == "-b:v"));
        assert!(args.windows(2).any(|w| w == ["-colorspace", "bt709"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-force_key_frames", "expr:gte(t,n_forced*4)"]));
        assert!(!args.iter().any(|a| a == "-sc_threshold"));

        let vf_idx = args.iter().position(|a| a == "-vf").unwrap();
        let vf = &args[vf_idx + 1];
        assert!(vf.contains("sws_dither=ed"));
        assert!(vf.ends_with(",format=yuv420p"));
    }

    #[test]
    fn cpu_capped_tier_applies_exact_maxrate_and_crf18() {
        let mut dec = sample_transcode_decision();
        dec.user_quality_capped = true;
        dec.target_bitrate_bps = Some(12_000_000);
        let hw = sample_hw(32, HwBackend::Cpu);
        let args = build_ffmpeg_hls_args(
            Path::new("/media/ep1.mkv"),
            0.0,
            &dec,
            &hw,
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );

        assert!(args.windows(2).any(|w| w == ["-crf", "18"]));
        assert!(args.windows(2).any(|w| w == ["-maxrate", "12000k"]));
        assert!(args.windows(2).any(|w| w == ["-bufsize", "24000k"]));
    }

    #[test]
    fn parses_segment_indices_and_ignores_non_segments() {
        assert_eq!(parse_segment_index("seg_00000.m4s"), Some(0));
        assert_eq!(parse_segment_index("seg_00123.m4s"), Some(123));
        assert_eq!(parse_segment_index("seg_00123.m4s.tmp"), None);
        assert_eq!(parse_segment_index("init.mp4"), None);
        assert_eq!(parse_segment_index("index.m3u8"), None);
    }

    #[tokio::test]
    async fn prunes_oldest_segments_while_preserving_back_buffer() {
        let dir = std::env::temp_dir().join(format!("prism-prune-test-{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let mut segs = Vec::new();
        for idx in 0..50u64 {
            let p = dir.join(format!("seg_{idx:05}.m4s"));
            tokio::fs::write(&p, vec![0u8; 1024]).await.unwrap();
            segs.push((idx, 1024u64, p));
        }

        // Playhead is at seg 45 -> keep_from = 45 - 30 = 15; budget 40 KiB triggers pruning down to 32 KiB
        let pruned_before = prune_old_segments(&segs, 45, 40 * 1024).await;
        assert!(pruned_before > 0 && pruned_before <= 15);
        assert!(!dir.join("seg_00000.m4s").exists());
        assert!(dir.join("seg_00015.m4s").exists());
        assert!(dir.join("seg_00049.m4s").exists());

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[test]
    fn hdr_tonemap_uses_mobius_and_preserves_transfer_and_scaling_order() {
        let mut dec = sample_transcode_decision();
        dec.hdr_tonemap = true;
        dec.target_height = Some(1080);
        dec.effective_output_height = Some(1080);
        dec.source_color_transfer = Some("arib-std-b67".into());
        let hw = sample_hw(16, HwBackend::Cpu);
        let args = build_ffmpeg_hls_args(
            Path::new("/media/hdr.mkv"),
            0.0,
            &dec,
            &hw,
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );

        assert!(args.windows(2).any(|w| w == ["-filter_threads", "16"]));
        let vf_idx = args.iter().position(|a| a == "-vf").unwrap();
        let vf = &args[vf_idx + 1];
        assert!(vf.contains("w=-2:h=1080"));
        assert!(vf.contains("tin=arib-std-b67"));
        assert!(vf.contains("tonemap=tonemap=mobius:desat=2"));
        assert!(vf.contains("d=error_diffusion"));
    }

    #[test]
    fn vaapi_hdr_falls_back_to_sw_tonemap_when_hw_tonemap_unavailable() {
        let mut dec = sample_transcode_decision();
        dec.hw_backend = HwBackend::Vaapi;
        dec.hdr_tonemap = true;
        dec.effective_output_height = Some(2160);
        let hw = sample_hw(16, HwBackend::Vaapi);
        let args = build_ffmpeg_hls_args(
            Path::new("/media/hdr4k.mkv"),
            0.0,
            &dec,
            &hw,
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );

        assert!(!args.iter().any(|a| a == "-hwaccel_output_format"));
        let vf_idx = args.iter().position(|a| a == "-vf").unwrap();
        let vf = &args[vf_idx + 1];
        assert!(vf.contains("tonemap=tonemap=mobius:desat=2"));
        assert!(vf.ends_with(",format=nv12,hwupload"));
    }
}
