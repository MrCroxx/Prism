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

/// Server-side subtitle burn-in specification used when entering OS System Fullscreen
/// (`video.webkitEnterFullscreen()`) on tracks that native AVPlayer cannot render natively
/// (Blu-ray PGS, DVD VobSub, styled ASS/SSA).
#[derive(Debug, Clone)]
pub enum BurnSubtitleSpec {
    /// Embedded Blu-ray PGS or DVD VobSub stream inside the source container (`0:<stream_index>`).
    BitmapEmbedded { stream_index: i32, offset_ms: i64 },
    /// External `.sup` or VobSub `.idx` file passed as second input (`1:s:0`).
    BitmapExternal { path: PathBuf, offset_ms: i64 },
    /// ASS/SSA subtitle file rendered via libass (`ass=` filter + optional fonts directory).
    TextAss {
        path: PathBuf,
        fonts_dir: Option<PathBuf>,
        offset_ms: i64,
    },
    /// Plain text subtitle file (`.srt`/`.vtt`) rendered via `subtitles=` filter.
    TextSrtVtt { path: PathBuf, offset_ms: i64 },
}

/// Result of starting an on-demand HLS transcode / remux session.
pub struct StartedSession {
    pub session_id: String,
    /// Actual media timeline offset (seconds) corresponding to `t = 0` of the generated HLS stream.
    /// For `-c:v copy` remux sessions this reflects the true keyframe seek landing point rather
    /// than the requested seek time so subtitles and progress stay frame-aligned.
    pub start_offset_secs: f64,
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
        burn_sub: Option<BurnSubtitleSpec>,
    ) -> Result<StartedSession> {
        let session_id = Uuid::new_v4().to_string();
        let work_dir = self.cache_root.join(&session_id);
        tokio::fs::create_dir_all(&work_dir).await?;

        let playlist_path = work_dir.join("index.m3u8");
        let segment_pattern = work_dir.join("seg_%05d.m4s");

        // Normalize tiny sub-0.5s start offsets to 0.0 so ffmpeg and the client agree on t=0.
        let effective_seek_secs = if start_offset_secs > 0.5 {
            start_offset_secs
        } else {
            0.0
        };

        // For `-c:v copy` remuxes, probe the exact first video packet timestamp that
        // `ffmpeg -noaccurate_seek -ss <T>` lands on (~25ms, zero decoding). This anchors both
        // transcoded audio (`aresample` first_pts) and the reported `start_offset_secs` so video,
        // audio, and client-side subtitles stay locked within <25ms even on 10s-GOP x265 Blu-rays.
        let copy_start_anchor_secs = if decision.video_copy {
            probe_video_copy_start_anchor(source_path, effective_seek_secs).await
        } else {
            None
        };

        let actual_start_offset_secs = if decision.video_copy {
            copy_start_anchor_secs
                .map(|a| a.max(0.0))
                .unwrap_or(effective_seek_secs)
        } else {
            effective_seek_secs
        };

        let args = build_ffmpeg_hls_args(
            source_path,
            effective_seek_secs,
            copy_start_anchor_secs,
            &decision,
            hw,
            burn_sub.as_ref(),
            &playlist_path,
            &segment_pattern,
        );

        info!(
            session_id = %session_id,
            method = ?decision.play_method,
            backend = ?decision.hw_backend,
            video_copy = decision.video_copy,
            burn_sub = burn_sub.is_some(),
            requested_start_secs = start_offset_secs,
            actual_start_secs = actual_start_offset_secs,
            copy_anchor_secs = ?copy_start_anchor_secs,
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
                    start_offset_secs: actual_start_offset_secs,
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
                        return Ok(StartedSession {
                            session_id,
                            start_offset_secs: actual_start_offset_secs,
                        });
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
            Ok(StartedSession {
                session_id,
                start_offset_secs: actual_start_offset_secs,
            })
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

/// Probes the exact timestamp (in seconds, relative to container start via `-start_at_zero`)
/// of the first video packet that `ffmpeg -noaccurate_seek -ss <seek_secs>` demuxes.
/// Uses the identical seek code path as the HLS remuxer with zero decoding (~20-35ms).
async fn probe_video_copy_start_anchor(source_path: &Path, seek_secs: f64) -> Option<f64> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
    ];
    if seek_secs > 0.0 {
        args.extend([
            "-noaccurate_seek".into(),
            "-ss".into(),
            format!("{seek_secs:.3}"),
        ]);
    }
    args.extend([
        "-i".into(),
        source_path.to_string_lossy().to_string(),
        "-map".into(),
        "0:v:0".into(),
        "-c:v".into(),
        "copy".into(),
        "-copyts".into(),
        "-start_at_zero".into(),
        "-frames:v".into(),
        "1".into(),
        "-f".into(),
        "framecrc".into(),
        "-".into(),
    ]);

    let output = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new("ffmpeg")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;

    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_framecrc_first_timestamp(&stdout)
}

/// Parses `#tb 0: <num>/<den>` and the first packet line `0, <dts>, <pts>, ...` from `framecrc`
/// output, returning `min(dts, pts)` in seconds (falling back to whichever is present).
fn parse_framecrc_first_timestamp(stdout: &str) -> Option<f64> {
    let mut tb_num: f64 = 1.0;
    let mut tb_den: f64 = 1000.0;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("#tb 0:") {
            if let Some((n_str, d_str)) = rest.trim().split_once('/') {
                if let (Ok(n), Ok(d)) = (n_str.trim().parse::<f64>(), d_str.trim().parse::<f64>()) {
                    if n > 0.0 && d > 0.0 {
                        tb_num = n;
                        tb_den = d;
                    }
                }
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("0,") {
            let mut fields = rest.split(',');
            let dts_opt = fields
                .next()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .map(|v| (v as f64) * tb_num / tb_den);
            let pts_opt = fields
                .next()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .map(|v| (v as f64) * tb_num / tb_den);
            let chosen = match (dts_opt, pts_opt) {
                (Some(d), Some(p)) => Some(d.min(p)),
                (Some(d), None) => Some(d),
                (None, Some(p)) => Some(p),
                (None, None) => None,
            };
            return chosen.filter(|v| v.is_finite());
        }
    }
    None
}

fn escape_ffmpeg_filter_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '\\' | ':' | '\'' | '[' | ']' | ',' | ';' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn build_text_burn_filter(burn_sub: &BurnSubtitleSpec, effective_seek_secs: f64) -> Option<String> {
    match burn_sub {
        BurnSubtitleSpec::TextAss {
            path,
            fonts_dir,
            offset_ms,
        } => {
            let escaped_path = escape_ffmpeg_filter_path(path);
            let mut ass_filter = format!("ass=filename='{escaped_path}'");
            if let Some(fd) = fonts_dir {
                let escaped_fd = escape_ffmpeg_filter_path(fd);
                ass_filter.push_str(&format!(":fontsdir='{escaped_fd}'"));
            }
            let shift_secs = effective_seek_secs + (*offset_ms as f64 / 1000.0);
            if shift_secs.abs() > 0.001 {
                Some(format!(
                    "setpts=PTS+({shift_secs:.3})/TB,{ass_filter},setpts=PTS-STARTPTS"
                ))
            } else {
                Some(ass_filter)
            }
        }
        BurnSubtitleSpec::TextSrtVtt { path, offset_ms } => {
            let escaped_path = escape_ffmpeg_filter_path(path);
            let sub_filter = format!("subtitles=filename='{escaped_path}'");
            let shift_secs = effective_seek_secs + (*offset_ms as f64 / 1000.0);
            if shift_secs.abs() > 0.001 {
                Some(format!(
                    "setpts=PTS+({shift_secs:.3})/TB,{sub_filter},setpts=PTS-STARTPTS"
                ))
            } else {
                Some(sub_filter)
            }
        }
        _ => None,
    }
}

fn build_bitmap_burn_filter_complex(
    base_sw_vf: Option<String>,
    burn_sub: &BurnSubtitleSpec,
    vaapi_upload: bool,
) -> Option<String> {
    let (sub_ref, offset_ms) = match burn_sub {
        BurnSubtitleSpec::BitmapEmbedded {
            stream_index,
            offset_ms,
        } => (format!("[0:{stream_index}]"), *offset_ms),
        BurnSubtitleSpec::BitmapExternal { offset_ms, .. } => ("[1:s:0]".to_string(), *offset_ms),
        _ => return None,
    };

    // Pad cinema-cropped videos (e.g. 1920x784) to 16:9 before overlaying 1920x1080 Blu-ray PGS
    // so bottom-positioned subtitles sit cleanly in their exact native Blu-ray placement.
    let pad_16_9 = "pad=iw:max(ih\\,trunc(iw*9/16/2)*2):(ow-iw)/2:(oh-ih)/2:black";
    let base_chain = match base_sw_vf {
        Some(vf) => format!("[0:v:0]{vf},{pad_16_9}[base]"),
        None => format!("[0:v:0]format=yuv420p,{pad_16_9}[base]"),
    };

    let (sub_ts_chain, sub_in_label) = if offset_ms != 0 {
        let offset_secs = offset_ms as f64 / 1000.0;
        (
            format!("{sub_ref}setpts=PTS-({offset_secs:.3})/TB[sub_ts];"),
            "[sub_ts]",
        )
    } else {
        (String::new(), sub_ref.as_str())
    };

    let suffix = if vaapi_upload {
        ",format=nv12,hwupload"
    } else {
        ""
    };

    Some(format!(
        "{base_chain};{sub_ts_chain}{sub_in_label}[base]scale2ref=w=iw:h=ih:force_original_aspect_ratio=decrease[sub_s][base2];[base2][sub_s]overlay=(W-w)/2:(H-h)/2:eof_action=pass{suffix}[v]"
    ))
}

fn build_ffmpeg_hls_args(
    source_path: &Path,
    effective_seek_secs: f64,
    copy_start_anchor_secs: Option<f64>,
    decision: &PlaybackDecision,
    hw: &HardwareProfile,
    burn_sub: Option<&BurnSubtitleSpec>,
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
    let has_burn_sub = !decision.video_copy && burn_sub.is_some();
    let vaapi_sw_pipeline = decision.hw_backend == HwBackend::Vaapi
        && ((decision.hdr_tonemap && !vaapi_has_hw_tonemap) || has_burn_sub);

    // Hardware input initialization & filter threading when transcoding video
    if !decision.video_copy {
        if decision.hdr_tonemap || has_burn_sub {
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
                    if !vaapi_sw_pipeline {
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

    if effective_seek_secs > 0.0 {
        if decision.video_copy {
            // CRITICAL for DirectStream (`-c:v copy`): disable accurate seek so transcoded audio
            // starts at the same preceding keyframe as the copied video instead of skipping ahead
            // to `effective_seek_secs` (which created multi-second `elst` gaps ignored by MSE!).
            args.push("-noaccurate_seek".into());
        }
        args.extend(["-ss".into(), format!("{effective_seek_secs:.3}")]);
    }

    args.extend(["-i".into(), source_path.to_string_lossy().to_string()]);

    // External bitmap subtitle (.sup / .idx) is passed as second input with matching `-ss`
    if !decision.video_copy {
        if let Some(BurnSubtitleSpec::BitmapExternal { path, .. }) = burn_sub {
            if effective_seek_secs > 0.0 {
                args.extend(["-ss".into(), format!("{effective_seek_secs:.3}")]);
            }
            args.extend(["-i".into(), path.to_string_lossy().to_string()]);
        }
    }

    let is_bitmap_burn = !decision.video_copy
        && matches!(
            burn_sub,
            Some(BurnSubtitleSpec::BitmapEmbedded { .. } | BurnSubtitleSpec::BitmapExternal { .. })
        );

    let eff_out_h = decision
        .effective_output_height
        .or(decision.target_height)
        .unwrap_or(1080);

    // Build bitmap burn-in filter_complex upfront so `-map [v]` can reference it cleanly
    if is_bitmap_burn {
        if let Some(fc) = build_bitmap_burn_filter_complex(
            build_sw_video_filter(decision, eff_out_h),
            burn_sub.unwrap(),
            vaapi_sw_pipeline,
        ) {
            args.extend(["-filter_complex".into(), fc]);
            args.extend(["-map".into(), "[v]".into()]);
        } else {
            args.extend(["-map".into(), "0:v:0".into()]);
        }
    } else {
        args.extend(["-map".into(), "0:v:0".into()]);
    }

    if let Some(audio_idx) = decision.selected_audio_stream {
        args.extend(["-map".into(), format!("0:{audio_idx}")]);
    } else {
        args.extend(["-map".into(), "0:a:0?".into()]);
    }
    args.push("-sn".into());

    // Helper: combine SW video filter with optional text subtitle burn-in filter (`ass=`/`subtitles=`)
    let sw_vf_with_text_burn = || -> Option<String> {
        let base = build_sw_video_filter(decision, eff_out_h);
        let text_burn = burn_sub.and_then(|b| build_text_burn_filter(b, effective_seek_secs));
        match (base, text_burn) {
            (Some(b), Some(t)) => Some(format!("{b},{t}")),
            (Some(b), None) => Some(b),
            (None, Some(t)) => Some(t),
            (None, None) => None,
        }
    };

    // Video encoding / copy
    if decision.video_copy {
        args.extend(["-c:v".into(), "copy".into()]);
        if decision.target_video_codec == "hevc" || decision.target_video_codec == "h265" {
            // CRITICAL FOR SAFARI: Apple AVFoundation / MMS requires `hvc1` box tag in fMP4!
            args.extend(["-tag:v".into(), "hvc1".into()]);
        }
    } else {
        // `None` means "原画" (Original / uncapped): run pure unconstrained CRF/CQ without any
        // VBV bitrate cap. `Some(bps)` enforces the selected quality tier's max bitrate ceiling.
        let cap_bitrate_k = decision
            .target_bitrate_bps
            .map(|bps| (bps / 1000).clamp(800, 100_000));

        match decision.hw_backend {
            HwBackend::Nvenc => {
                if !is_bitmap_burn {
                    if let Some(vf) = sw_vf_with_text_burn() {
                        args.extend(["-vf".into(), vf]);
                    }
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
                if !is_bitmap_burn {
                    let vf = if vaapi_sw_pipeline {
                        let sw = sw_vf_with_text_burn().unwrap_or_else(|| "format=nv12".into());
                        format!("{sw},format=nv12,hwupload")
                    } else if decision.hdr_tonemap {
                        if let Some(h) = decision.target_height {
                            format!(
                                "scale_vaapi=w=-2:h={h},tonemap_vaapi=format=nv12:m=bt709:p=bt709:t=bt709"
                            )
                        } else {
                            "tonemap_vaapi=format=nv12:m=bt709:p=bt709:t=bt709".into()
                        }
                    } else if let Some(h) = decision.target_height {
                        format!("scale_vaapi=w=-2:h={h}:format=nv12")
                    } else {
                        "scale_vaapi=format=nv12".into()
                    };
                    args.extend(["-vf".into(), vf]);
                }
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
                if !is_bitmap_burn {
                    if let Some(vf) = sw_vf_with_text_burn() {
                        args.extend(["-vf".into(), vf]);
                    }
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
                if !is_bitmap_burn {
                    if let Some(vf) = sw_vf_with_text_burn() {
                        args.extend(["-vf".into(), vf]);
                    }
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

    // Audio encoding / copy (TrueHD / DTS-HD MA / FLAC -> clean stereo AAC-LC 256k for universal mobile/Safari)
    if decision.audio_copy {
        args.extend(["-c:a".into(), "copy".into()]);
    } else {
        // Resample to 48 kHz first so the downstream `aresample` timebase is guaranteed to be
        // 1/48000 regardless of source sample rate (22.05/44.1/48/96 kHz), then anchor audio
        // `first_pts` to the exact video start DTS (or 0 for accurate-seek transcode). This
        // eliminates empty `elst` edit lists on the audio track so MSE & AVFoundation stay locked.
        let audio_filter = if decision.video_copy {
            copy_start_anchor_secs.map(|anchor| {
                let first_pts_samples = (anchor * 48_000.0).round() as i64;
                format!("aresample=48000,aresample=async=1:first_pts={first_pts_samples}")
            })
        } else {
            Some("aresample=48000,aresample=async=1:first_pts=0".to_string())
        };
        if let Some(af) = audio_filter {
            args.extend(["-af".into(), af]);
        }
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

    // When `-c:v copy` has a probed keyframe anchor, preserve source timestamps through the audio
    // filtergraph (`-copyts -start_at_zero`) and rebase both video and audio uniformly to t=0 via
    // `-output_ts_offset -anchor` before `avoid_negative_ts make_zero`.
    if decision.video_copy {
        if let Some(anchor) = copy_start_anchor_secs {
            args.extend([
                "-copyts".into(),
                "-start_at_zero".into(),
                "-output_ts_offset".into(),
                format!("{:.6}", -anchor),
            ]);
        }
    }

    // CMAF fMP4 HLS output (native to both Safari ManagedMediaSource and Chrome/Firefox hls.js)
    // `temp_file` writes segments/playlists atomically so clients never read half-written files.
    // `avoid_negative_ts make_zero` keeps PTS/DTS monotonic after seeks.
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
            None,
            &dec,
            &hw,
            None,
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
            None,
            &dec,
            &hw,
            None,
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
            None,
            &dec,
            &hw,
            None,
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
            None,
            &dec,
            &hw,
            None,
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );

        assert!(!args.iter().any(|a| a == "-hwaccel_output_format"));
        let vf_idx = args.iter().position(|a| a == "-vf").unwrap();
        let vf = &args[vf_idx + 1];
        assert!(vf.contains("tonemap=tonemap=mobius:desat=2"));
        assert!(vf.ends_with(",format=nv12,hwupload"));
    }

    #[test]
    fn parses_framecrc_first_timestamp_across_timebases_and_negative_dts() {
        let mkv = "#tb 0: 1/1000\n#media_type 0: video\n0,    2233190,    2233273,       41,   105353, 0xd5667192\n";
        assert!((parse_framecrc_first_timestamp(mkv).unwrap() - 2233.190).abs() < 1e-6);

        let mkv_start = "#tb 0: 1/1000\n0,        -83,          0,       41,   1000, 0x1\n";
        assert!((parse_framecrc_first_timestamp(mkv_start).unwrap() - (-0.083)).abs() < 1e-6);

        let m2ts = "#tb 0: 1/90000\n0,    1647900,    1655370,     3753,    65188, 0xa6d57726\n";
        assert!((parse_framecrc_first_timestamp(m2ts).unwrap() - 18.310).abs() < 1e-6);

        let missing_dts = "#tb 0: 1/1000\n0,        N/A,      15000,       41,   1000, 0x1\n";
        assert!((parse_framecrc_first_timestamp(missing_dts).unwrap() - 15.0).abs() < 1e-6);
    }

    #[test]
    fn direct_stream_seek_uses_noaccurate_seek_and_anchors_audio_to_keyframe() {
        let mut dec = sample_transcode_decision();
        dec.play_method = PlayMethod::DirectStream;
        dec.video_copy = true;
        dec.audio_copy = false;
        dec.target_video_codec = "hevc".into();
        let hw = sample_hw(16, HwBackend::Cpu);

        let args = build_ffmpeg_hls_args(
            Path::new("/media/movie.mkv"),
            2238.053,
            Some(2233.190),
            &dec,
            &hw,
            None,
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );

        assert!(args
            .windows(3)
            .any(|w| w == ["-noaccurate_seek", "-ss", "2238.053"]));
        assert!(args.windows(2).any(|w| w == [
            "-af",
            "aresample=48000,aresample=async=1:first_pts=107193120"
        ]));
        assert!(args.iter().any(|a| a == "-copyts"));
        assert!(args.iter().any(|a| a == "-start_at_zero"));
        assert!(args
            .windows(2)
            .any(|w| w == ["-output_ts_offset", "-2233.190000"]));
    }

    #[test]
    fn direct_stream_audio_copy_and_transcode_set_expected_sync_flags() {
        let hw = sample_hw(16, HwBackend::Cpu);

        // DirectStream with audio copy: no `-af`, still uses `-noaccurate_seek` + `-output_ts_offset`
        let mut copy_both = sample_transcode_decision();
        copy_both.play_method = PlayMethod::DirectStream;
        copy_both.video_copy = true;
        copy_both.audio_copy = true;
        let args_copy = build_ffmpeg_hls_args(
            Path::new("/media/aac.mkv"),
            15.0,
            Some(10.0),
            &copy_both,
            &hw,
            None,
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );
        assert!(args_copy
            .windows(3)
            .any(|w| w == ["-noaccurate_seek", "-ss", "15.000"]));
        assert!(!args_copy.iter().any(|a| a == "-af"));
        assert!(args_copy
            .windows(2)
            .any(|w| w == ["-output_ts_offset", "-10.000000"]));

        // Full Transcode: accurate seek (no `-noaccurate_seek`), anchors audio at first_pts=0
        let trans = sample_transcode_decision();
        let args_trans = build_ffmpeg_hls_args(
            Path::new("/media/movie.mkv"),
            120.5,
            None,
            &trans,
            &hw,
            None,
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );
        assert!(!args_trans.iter().any(|a| a == "-noaccurate_seek"));
        assert!(args_trans.windows(2).any(|w| w == ["-ss", "120.500"]));
        assert!(args_trans
            .windows(2)
            .any(|w| w == ["-af", "aresample=48000,aresample=async=1:first_pts=0"]));
        assert!(!args_trans.iter().any(|a| a == "-copyts"));
    }

    #[test]
    fn burn_in_pgs_uses_pad_scale2ref_overlay_filter_complex() {
        let dec = sample_transcode_decision();
        let hw = sample_hw(16, HwBackend::Cpu);
        let burn = BurnSubtitleSpec::BitmapEmbedded {
            stream_index: 3,
            offset_ms: 500,
        };
        let args = build_ffmpeg_hls_args(
            Path::new("/media/bluray.mkv"),
            1800.0,
            None,
            &dec,
            &hw,
            Some(&burn),
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );

        let fc_idx = args.iter().position(|a| a == "-filter_complex").unwrap();
        let fc = &args[fc_idx + 1];
        assert!(fc.contains("pad=iw:max(ih\\,trunc(iw*9/16/2)*2):(ow-iw)/2:(oh-ih)/2:black"));
        assert!(fc.contains("[0:3]setpts=PTS-(0.500)/TB[sub_ts];"));
        assert!(fc.contains("scale2ref=w=iw:h=ih:force_original_aspect_ratio=decrease"));
        assert!(fc.contains("overlay=(W-w)/2:(H-h)/2:eof_action=pass[v]"));
        assert!(args.windows(2).any(|w| w == ["-map", "[v]"]));
        assert!(!args.iter().any(|a| a == "-vf"));
    }

    #[test]
    fn burn_in_ass_applies_seek_timestamp_shift_and_fontsdir_and_vaapi_upload() {
        let mut dec = sample_transcode_decision();
        dec.hw_backend = HwBackend::Vaapi;
        let hw = sample_hw(16, HwBackend::Vaapi);
        let burn = BurnSubtitleSpec::TextAss {
            path: PathBuf::from("/cache/subs/ep1.ass"),
            fonts_dir: Some(PathBuf::from("/cache/fonts/item1")),
            offset_ms: -250,
        };
        let args = build_ffmpeg_hls_args(
            Path::new("/media/anime.mkv"),
            1800.0,
            None,
            &dec,
            &hw,
            Some(&burn),
            Path::new("/cache/index.m3u8"),
            Path::new("/cache/seg_%05d.m4s"),
        );

        assert!(!args.iter().any(|a| a == "-hwaccel_output_format"));
        let vf_idx = args.iter().position(|a| a == "-vf").unwrap();
        let vf = &args[vf_idx + 1];
        assert!(vf.contains("setpts=PTS+(1799.750)/TB"));
        assert!(vf.contains("ass=filename='/cache/subs/ep1.ass':fontsdir='/cache/fonts/item1'"));
        assert!(vf.contains("setpts=PTS-STARTPTS"));
        assert!(vf.ends_with(",format=nv12,hwupload"));
    }
}
