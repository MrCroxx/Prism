use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use encoding_rs::{BIG5, EUC_JP, EUC_KR, GB18030, SHIFT_JIS, UTF_16BE, UTF_16LE, WINDOWS_1252};
use prism_core::{PrismError, Result};
use tokio::process::Command;
use tokio::sync::Mutex;

#[derive(Debug, Clone)]
pub struct SubtitleExtractJob {
    pub sub_id: String,
    pub stream_index: i32,
    pub codec: String,
}

/// Coordinates embedded subtitle extraction with per-item in-flight deduplication and single-pass
/// multi-track demuxing so switching subtitle tracks never re-reads multi-GB MKV files from disk.
#[derive(Clone, Default)]
pub struct SubtitleExtractor {
    item_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl SubtitleExtractor {
    pub fn new() -> Self {
        Self::default()
    }

    async fn lock_for_item(&self, item_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.item_locks.lock().await;
        map.entry(item_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Extracts all missing embedded subtitle tracks for `item_id` in ONE sequential `ffmpeg` pass
    /// (`-vn -an -dn`), returning the cached path & content-type for `requested_sub_id`.
    pub async fn ensure_extracted_all(
        &self,
        item_id: &str,
        source_path: &Path,
        cache_dir: &Path,
        jobs: &[SubtitleExtractJob],
        requested_sub_id: &str,
        requested_stream_index: i32,
        requested_codec: &str,
    ) -> Result<(PathBuf, &'static str)> {
        let (req_ext, _, _, req_ct) = subtitle_output_spec(requested_codec);
        let req_dest = cache_dir.join(format!("{requested_sub_id}.{req_ext}"));
        if req_dest.exists() {
            return Ok((req_dest, req_ct));
        }

        let item_lock = self.lock_for_item(item_id).await;
        let source_path = source_path.to_path_buf();
        let cache_dir = cache_dir.to_path_buf();
        let jobs = jobs.to_vec();
        let requested_sub_id = requested_sub_id.to_string();
        let requested_codec = requested_codec.to_string();

        // Run extraction on a detached Tokio task so an HTTP client disconnect/timeout never
        // cancels single-pass extraction mid-file or leaves orphaned `.tmp.*` files behind.
        tokio::spawn(async move {
            let _guard = item_lock.lock_owned().await;

            // Re-check after acquiring the per-item lock (another request may have just finished).
            if req_dest.exists() {
                return Ok((req_dest, req_ct));
            }

            tokio::fs::create_dir_all(&cache_dir).await?;

            // Filter to all supported embedded tracks that aren't cached yet
            let mut pending: Vec<(&SubtitleExtractJob, PathBuf, PathBuf, &'static str)> = Vec::new();
            for job in &jobs {
                let (ext, out_codec, _, _) = subtitle_output_spec(&job.codec);
                let dest = cache_dir.join(format!("{}.{ext}", job.sub_id));
                if !dest.exists() {
                    let tmp = cache_dir.join(format!("{}.tmp.{ext}", job.sub_id));
                    pending.push((job, dest, tmp, out_codec));
                }
            }

            if pending.len() > 1 {
                let mut cmd = Command::new("ffmpeg");
                cmd.args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-probesize",
                    "1000000",
                    "-analyzeduration",
                    "500000",
                    "-i",
                ])
                .arg(&source_path);

                for (job, _, tmp, out_codec) in &pending {
                    cmd.args([
                        "-vn",
                        "-an",
                        "-dn",
                        "-map",
                        &format!("0:{}", job.stream_index),
                        "-c:s",
                        out_codec,
                    ])
                    .arg(tmp);
                }

                let status = cmd
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .await;

                if matches!(status, Ok(s) if s.success()) {
                    for (_, dest, tmp, _) in &pending {
                        if tmp.exists() {
                            let _ = tokio::fs::rename(tmp, dest).await;
                        }
                    }
                    if req_dest.exists() {
                        return Ok((req_dest, req_ct));
                    }
                } else {
                    for (_, _, tmp, _) in &pending {
                        let _ = tokio::fs::remove_file(tmp).await;
                    }
                }
            }

            // Single-track extraction (also serves as clean fallback if another track in the MKV failed)
            ensure_extracted_subtitle(
                &source_path,
                &cache_dir,
                &requested_sub_id,
                requested_stream_index,
                &requested_codec,
            )
            .await
        })
        .await
        .map_err(|e| PrismError::Internal(format!("subtitle extraction task failed: {e}")))?
    }
}

pub fn subtitle_output_spec(codec: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match codec.to_lowercase().as_str() {
        "ass" | "ssa" => ("ass", "copy", "ass", "text/plain; charset=utf-8"),
        "hdmv_pgs_subtitle" | "pgssub" | "sup" => {
            ("sup", "copy", "sup", "application/octet-stream")
        }
        _ => ("vtt", "webvtt", "webvtt", "text/vtt; charset=utf-8"),
    }
}

/// Fast-start window extraction (~0.15-1.0s even on cold multi-GB MKVs) so subtitles appear
/// immediately around the user's current playhead while full single-pass caching runs in background.
pub async fn extract_subtitle_window(
    source_path: &Path,
    stream_index: i32,
    codec: &str,
    window_start_secs: f64,
    window_secs: f64,
) -> Result<(Vec<u8>, &'static str)> {
    let (_, out_codec, ffmpeg_fmt, content_type) = subtitle_output_spec(codec);
    let seek_start = (window_start_secs - 5.0).max(0.0);
    let end_secs = window_start_secs + window_secs;

    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-probesize".into(),
        "1000000".into(),
        "-analyzeduration".into(),
        "500000".into(),
    ];
    if seek_start > 0.5 {
        args.extend(["-ss".into(), format!("{seek_start:.3}")]);
    }
    args.extend([
        "-i".into(),
        source_path.to_string_lossy().to_string(),
        "-to".into(),
        format!("{end_secs:.3}"),
        "-vn".into(),
        "-an".into(),
        "-dn".into(),
        "-map".into(),
        format!("0:{stream_index}"),
        "-c:s".into(),
        out_codec.into(),
        "-copyts".into(),
        "-start_at_zero".into(),
        "-f".into(),
        ffmpeg_fmt.into(),
        "pipe:1".into(),
    ]);

    let output = Command::new("ffmpeg")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .map_err(|e| PrismError::Internal(format!("ffmpeg subtitle window extract failed: {e}")))?;

    if !output.status.success() {
        return Err(PrismError::Internal(format!(
            "failed to extract subtitle window for stream #{stream_index} ({codec})"
        )));
    }

    Ok((output.stdout, content_type))
}

/// Slices a cached Blu-ray PGS (`.sup`) binary buffer in pure Rust (~2-5ms for 50MB) to only the
/// Display Sets intersecting `[start_secs - 10, end_secs]`, preserving any preceding Epoch Start
/// palette/object definitions needed at the window boundary.
pub fn slice_pgs_sup_window(data: &[u8], start_secs: f64, end_secs: f64) -> Vec<u8> {
    let window_lo = (start_secs - 10.0).max(0.0);
    let window_hi = end_secs.max(window_lo + 1.0);

    // Collect Display Sets as `(start_offset, end_offset, pts_secs, is_epoch_start)`.
    let mut display_sets: Vec<(usize, usize, f64, bool)> = Vec::new();
    let mut off = 0usize;
    let mut ds_start: Option<usize> = None;
    let mut ds_pts = 0.0_f64;
    let mut ds_epoch_start = false;

    while off + 13 <= data.len() {
        if data[off] != 0x50 || data[off + 1] != 0x47 {
            off += 1;
            continue;
        }
        let pts90k = u32::from_be_bytes([data[off + 2], data[off + 3], data[off + 4], data[off + 5]]);
        let seg_type = data[off + 10];
        let seg_size = u16::from_be_bytes([data[off + 11], data[off + 12]]) as usize;
        let payload_start = off + 13;
        let payload_end = payload_start + seg_size;
        if payload_end > data.len() {
            break;
        }

        if ds_start.is_none() {
            ds_start = Some(off);
            ds_pts = (pts90k as f64) / 90_000.0;
            ds_epoch_start = false;
        }
        if seg_type == 0x16 && seg_size >= 11 {
            ds_pts = (pts90k as f64) / 90_000.0;
            // composition_state == 0x80 marks an Epoch Start (self-contained palettes & objects)
            if data[payload_start + 7] == 0x80 {
                ds_epoch_start = true;
            }
        }
        if seg_type == 0x80 {
            if let Some(s) = ds_start.take() {
                display_sets.push((s, payload_end, ds_pts, ds_epoch_start));
            }
        }

        off = payload_end;
    }

    if display_sets.is_empty() {
        return Vec::new();
    }

    let first_match = display_sets
        .iter()
        .position(|(_, _, pts, _)| *pts >= window_lo && *pts <= window_hi);
    let Some(mut first_idx) = first_match else {
        return Vec::new();
    };

    // Walk back to the nearest Epoch Start if the first matching Display Set depends on earlier state.
    while first_idx > 0 && !display_sets[first_idx].3 {
        first_idx -= 1;
    }

    let mut last_idx = first_idx;
    for (idx, (_, _, pts, _)) in display_sets.iter().enumerate().skip(first_idx) {
        if *pts <= window_hi {
            last_idx = idx;
        } else {
            // Include one trailing clear-screen Display Set right after window_hi so the last cue closes cleanly
            if *pts <= window_hi + 10.0 {
                last_idx = idx;
            }
            break;
        }
    }

    let slice_start = display_sets[first_idx].0;
    let slice_end = display_sets[last_idx].1;
    data[slice_start..slice_end].to_vec()
}

/// Extracts an embedded subtitle track from MKV/M2TS/MP4 strictly into Prism's dedicated
/// `/data/subtitles/` cache (never touches RO media mounts).
/// - ASS / SSA -> `.ass` (for client-side `jassub` libass WASM)
/// - Blu-ray PGS (`hdmv_pgs_subtitle`) -> `.sup` (for client-side PGS Canvas decoder!)
/// - SubRip / WebVTT / mov_text -> `.vtt` (for unified client-side text renderer)
pub async fn ensure_extracted_subtitle(
    source_path: &Path,
    cache_dir: &Path,
    sub_id: &str,
    stream_index: i32,
    codec: &str,
) -> Result<(PathBuf, &'static str)> {
    let (ext, out_codec, _, content_type) = subtitle_output_spec(codec);

    tokio::fs::create_dir_all(cache_dir).await?;
    let dest = cache_dir.join(format!("{sub_id}.{ext}"));
    if dest.exists() {
        return Ok((dest, content_type));
    }

    let tmp_dest = cache_dir.join(format!("{sub_id}.tmp.{ext}"));
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-probesize",
            "1000000",
            "-analyzeduration",
            "500000",
            "-i",
        ])
        .arg(source_path)
        .args([
            "-vn",
            "-an",
            "-dn",
            "-map",
            &format!("0:{stream_index}"),
            "-c:s",
            out_codec,
        ])
        .arg(&tmp_dest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(|e| PrismError::Internal(format!("ffmpeg subtitle extract failed: {e}")))?;

    if !status.success() || !tmp_dest.exists() {
        let _ = tokio::fs::remove_file(&tmp_dest).await;
        return Err(PrismError::Internal(format!(
            "failed to extract subtitle stream #{stream_index} ({codec})"
        )));
    }

    tokio::fs::rename(&tmp_dest, &dest).await?;
    Ok((dest, content_type))
}

/// Extracts all embedded font attachments (`.ttf`/`.otf`/`.ttc`/`.woff`) from an MKV container
/// into `/data/fonts/<item_id>/` so `jassub` (libass WASM) renders anime ASS typography accurately.
pub async fn ensure_extracted_fonts(
    source_path: &Path,
    fonts_root: &Path,
    item_id: &str,
) -> Result<Vec<String>> {
    let item_fonts_dir = fonts_root.join(item_id);
    let marker = item_fonts_dir.join(".extracted");

    if !marker.exists() {
        tokio::fs::create_dir_all(&item_fonts_dir).await?;
        let _ = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-dump_attachment:t",
                "",
                "-i",
            ])
            .arg(source_path)
            .current_dir(&item_fonts_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        let _ = tokio::fs::write(&marker, b"1").await;
    }

    let mut font_files = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(&item_fonts_dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            if lower.ends_with(".ttf")
                || lower.ends_with(".otf")
                || lower.ends_with(".ttc")
                || lower.ends_with(".woff")
                || lower.ends_with(".woff2")
            {
                font_files.push(name);
            }
        }
    }
    font_files.sort();
    Ok(font_files)
}

/// Locates a bundled system CJK fallback font (e.g. Noto Sans CJK installed in the Docker image)
/// so ASS subtitles with missing embedded fonts still render crisp Chinese/Japanese glyphs.
pub fn find_system_cjk_font() -> Option<PathBuf> {
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    for c in CANDIDATES {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Locates a companion VobSub `.idx` file next to a `.sub` file (case-insensitive extension match).
pub fn find_companion_idx(sub_path: &Path) -> Option<PathBuf> {
    let dir = sub_path.parent()?;
    let stem = sub_path.file_stem()?.to_str()?;

    // Fast path: exact `.idx` or `.IDX`
    let direct = dir.join(format!("{stem}.idx"));
    if direct.is_file() {
        return Some(direct);
    }
    let upper = dir.join(format!("{stem}.IDX"));
    if upper.is_file() {
        return Some(upper);
    }

    // Fallback: case-insensitive scan in the same directory
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let is_idx = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("idx"))
            .unwrap_or(false);
        if !is_idx {
            continue;
        }
        if let Some(cand_stem) = p.file_stem().and_then(|s| s.to_str()) {
            if cand_stem.eq_ignore_ascii_case(stem) {
                return Some(p);
            }
        }
    }
    None
}

/// Packages a VobSub `.idx` + `.sub` pair and selected `track_index` into a single binary payload
/// for client-side Canvas decoding:
/// `[4B magic "VOBS"][4B u32 BE track_index][4B u32 BE idx_utf8_len][idx_utf8_bytes][sub_bytes]`
pub fn build_vobsub_bundle(track_index: u32, idx_bytes: &[u8], sub_bytes: &[u8]) -> Vec<u8> {
    let idx_utf8 = decode_subtitle_text(idx_bytes, None);
    let idx_raw = idx_utf8.as_bytes();
    let mut out = Vec::with_capacity(12 + idx_raw.len() + sub_bytes.len());
    out.extend_from_slice(b"VOBS");
    out.extend_from_slice(&track_index.to_be_bytes());
    out.extend_from_slice(&(idx_raw.len() as u32).to_be_bytes());
    out.extend_from_slice(idx_raw);
    out.extend_from_slice(sub_bytes);
    out
}

/// Decodes raw text subtitle bytes (`.srt`, `.ass`, `.ssa`, `.vtt`, text `.sub`) into clean UTF-8.
/// Handles UTF-8 (with or without BOM), UTF-16LE/BE (with or without BOM), GB18030/GBK,
/// Big5, Shift_JIS, EUC-JP, EUC-KR, and Windows-1252 so legacy external subtitles never
/// render as mojibake or fail to parse in the browser.
pub fn decode_subtitle_text(bytes: &[u8], language_hint: Option<&str>) -> String {
    if bytes.is_empty() {
        return String::new();
    }

    // 1. Explicit BOM detection (UTF-8, UTF-16LE, UTF-16BE)
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (decoded, _, _) = enc.decode(&bytes[bom_len..]);
        return decoded.into_owned();
    }

    // 2. Heuristic BOM-less UTF-16 detection (NUL bytes are valid UTF-8, so check before from_utf8)
    let sample_len = bytes.len().min(512);
    let sample = &bytes[..sample_len];
    if sample_len >= 4 && sample.contains(&0) {
        let pairs = sample_len / 2;
        let mut even_nuls = 0usize;
        let mut odd_nuls = 0usize;
        for i in 0..pairs {
            if sample[i * 2] == 0 {
                even_nuls += 1;
            }
            if sample[i * 2 + 1] == 0 {
                odd_nuls += 1;
            }
        }
        if odd_nuls * 4 > pairs && even_nuls * 20 < pairs {
            let (decoded, _, _) = UTF_16LE.decode(bytes);
            return decoded.into_owned();
        }
        if even_nuls * 4 > pairs && odd_nuls * 20 < pairs {
            let (decoded, _, _) = UTF_16BE.decode(bytes);
            return decoded.into_owned();
        }
    }

    // 3. Fast path: valid UTF-8
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }

    // 4. Legacy non-UTF-8 subtitle encodings prioritized by language hint
    let hint = language_hint.unwrap_or("").to_lowercase();
    let candidates: &[&'static encoding_rs::Encoding] = if hint.contains("hant")
        || hint.contains("tw")
        || hint.contains("hk")
        || hint.contains("big5")
    {
        &[BIG5, GB18030, SHIFT_JIS, WINDOWS_1252]
    } else if hint == "ja" || hint.contains("jp") {
        &[SHIFT_JIS, EUC_JP, GB18030, WINDOWS_1252]
    } else if hint == "ko" || hint.contains("kr") {
        &[EUC_KR, GB18030, WINDOWS_1252]
    } else {
        &[GB18030, BIG5, SHIFT_JIS, WINDOWS_1252]
    };

    for enc in candidates {
        let (decoded, had_errors) = enc.decode_without_bom_handling(bytes);
        if !had_errors {
            return decoded.into_owned();
        }
    }

    // Fallback: best-effort GB18030 (or first candidate)
    let (decoded, _) = candidates[0].decode_without_bom_handling(bytes);
    decoded.into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VttCue {
    start_ms: i64,
    end_ms: i64,
    text: String,
}

/// Converts ASS/SSA, SRT, or WebVTT subtitle text into clean standards-compliant WebVTT,
/// shifting all cue timestamps by `offset_ms` (e.g. for HLS `start_offset_secs` or user delay).
/// Used so iOS native fullscreen (`video.webkitEnterFullscreen()`) renders `<track>` subtitles natively.
pub fn convert_subtitle_to_webvtt(raw: &str, codec: &str, offset_ms: i64) -> String {
    let cues = parse_any_text_cues(raw, codec, offset_ms);
    format_cues_as_webvtt(cues)
}

/// Merges primary and secondary text subtitles into a single WebVTT stream so native system
/// fullscreen (`<track>`) can render dual subtitles simultaneously.
pub fn merge_subtitles_to_webvtt(
    primary_raw: &str,
    primary_codec: &str,
    secondary_raw: &str,
    secondary_codec: &str,
    offset_ms: i64,
) -> String {
    let mut cues = parse_any_text_cues(primary_raw, primary_codec, offset_ms);
    cues.extend(parse_any_text_cues(secondary_raw, secondary_codec, offset_ms));
    cues.sort_by_key(|c| (c.start_ms, c.end_ms));
    format_cues_as_webvtt(cues)
}

fn parse_any_text_cues(raw: &str, codec: &str, offset_ms: i64) -> Vec<VttCue> {
    let cleaned = raw.trim_start_matches('\u{feff}');
    let codec_lower = codec.to_lowercase();
    let is_ass = matches!(codec_lower.as_str(), "ass" | "ssa")
        || cleaned.contains("[Events]")
        || cleaned.lines().any(|l| l.starts_with("Dialogue:"));

    let mut cues = if is_ass {
        parse_ass_cues(cleaned)
    } else if codec_lower == "sub" || looks_like_microdvd_or_subviewer(cleaned) {
        let sub_cues = parse_text_sub_cues(cleaned);
        if sub_cues.is_empty() {
            parse_srt_or_vtt_cues(cleaned)
        } else {
            sub_cues
        }
    } else {
        parse_srt_or_vtt_cues(cleaned)
    };

    cues.retain_mut(|cue| {
        cue.start_ms += offset_ms;
        cue.end_ms += offset_ms;
        if cue.end_ms <= 0 {
            return false;
        }
        if cue.start_ms < 0 {
            cue.start_ms = 0;
        }
        cue.end_ms > cue.start_ms
    });

    cues.sort_by_key(|c| (c.start_ms, c.end_ms));
    cues
}

fn format_cues_as_webvtt(cues: Vec<VttCue>) -> String {
    let mut out = String::with_capacity(cues.len().saturating_mul(48) + 64);
    out.push_str("WEBVTT\n\n");
    for cue in cues {
        out.push_str(&format_vtt_ts(cue.start_ms));
        out.push_str(" --> ");
        out.push_str(&format_vtt_ts(cue.end_ms));
        out.push('\n');
        out.push_str(&cue.text);
        out.push_str("\n\n");
    }
    out
}

fn parse_ass_cues(raw: &str) -> Vec<VttCue> {
    let mut cues = Vec::new();
    let mut start_idx: usize = 1;
    let mut end_idx: usize = 2;
    let mut text_idx: usize = 9;
    let mut in_events = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_events = trimmed.eq_ignore_ascii_case("[Events]");
            continue;
        }
        if in_events && trimmed.starts_with("Format:") {
            let cols: Vec<String> = trimmed["Format:".len()..]
                .split(',')
                .map(|c| c.trim().to_ascii_lowercase())
                .collect();
            if let Some(i) = cols.iter().position(|c| c == "start") {
                start_idx = i;
            }
            if let Some(i) = cols.iter().position(|c| c == "end") {
                end_idx = i;
            }
            if let Some(i) = cols.iter().position(|c| c == "text") {
                text_idx = i;
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Dialogue:") {
            let parts: Vec<&str> = rest.splitn(text_idx + 1, ',').collect();
            if parts.len() <= text_idx {
                continue;
            }
            let Some(start_ms) = parse_ass_time_ms(parts[start_idx].trim()) else {
                continue;
            };
            let Some(end_ms) = parse_ass_time_ms(parts[end_idx].trim()) else {
                continue;
            };
            if end_ms <= start_ms {
                continue;
            }
            let text = clean_ass_text(parts[text_idx]);
            if !text.is_empty() {
                cues.push(VttCue {
                    start_ms,
                    end_ms,
                    text,
                });
            }
        }
    }
    cues
}

fn clean_ass_text(raw: &str) -> String {
    // Strip ASS override tags `{...}` and skip vector drawing blocks (`\p1`..`\p0`)
    let mut stripped = String::with_capacity(raw.len());
    let mut in_tag = false;
    let mut tag_buf = String::new();
    let mut drawing_mode = false;

    for ch in raw.chars() {
        if ch == '{' {
            in_tag = true;
            tag_buf.clear();
        } else if ch == '}' && in_tag {
            in_tag = false;
            if tag_buf.contains("\\p0") {
                drawing_mode = false;
            } else if tag_buf.contains("\\p1")
                || tag_buf.contains("\\p2")
                || tag_buf.contains("\\p3")
                || tag_buf.contains("\\p4")
            {
                drawing_mode = true;
            }
        } else if in_tag {
            tag_buf.push(ch);
        } else if !drawing_mode {
            stripped.push(ch);
        }
    }

    let replaced = stripped
        .replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ");
    replaced
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn looks_like_microdvd_or_subviewer(raw: &str) -> bool {
    let mut non_empty = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    for line in non_empty.by_ref().take(12) {
        if line.starts_with('{') && line.contains("}{") {
            return true;
        }
        if line.eq_ignore_ascii_case("[SUBTITLE]") || line.eq_ignore_ascii_case("[INFORMATION]") {
            return true;
        }
        if let Some((a, b)) = line.split_once(',') {
            if parse_srt_vtt_time_ms(a).is_some() && parse_srt_vtt_time_ms(b).is_some() {
                return true;
            }
        }
    }
    false
}

fn parse_text_sub_cues(raw: &str) -> Vec<VttCue> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");

    // Try MicroDVD: `{start_frame}{end_frame}Line 1|Line 2`
    let mut fps = 23.976_f64;
    let mut microdvd_cues = Vec::new();
    for line in normalized.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Some(first_end) = trimmed.find('}') else {
            continue;
        };
        let rest = &trimmed[first_end + 1..];
        if !rest.starts_with('{') {
            continue;
        }
        let Some(second_end) = rest.find('}') else {
            continue;
        };
        let Ok(start_frame) = trimmed[1..first_end].trim().parse::<u64>() else {
            continue;
        };
        let Ok(end_frame) = rest[1..second_end].trim().parse::<u64>() else {
            continue;
        };
        let text_raw = rest[second_end + 1..].trim();
        if microdvd_cues.is_empty() && start_frame <= 1 && end_frame <= 1 {
            if let Ok(parsed_fps) = text_raw.parse::<f64>() {
                if (10.0..=120.0).contains(&parsed_fps) {
                    fps = parsed_fps;
                    continue;
                }
            }
        }
        if end_frame <= start_frame {
            continue;
        }
        let cleaned = strip_braces_tags(text_raw)
            .replace('|', "\n")
            .trim()
            .to_string();
        if !cleaned.is_empty() {
            microdvd_cues.push(VttCue {
                start_ms: ((start_frame as f64 / fps) * 1000.0).round() as i64,
                end_ms: ((end_frame as f64 / fps) * 1000.0).round() as i64,
                text: cleaned,
            });
        }
    }
    if !microdvd_cues.is_empty() {
        return microdvd_cues;
    }

    // Try SubViewer: `00:01:02.50,00:01:05.00\nLine 1[br]Line 2`
    let mut subviewer_cues = Vec::new();
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.len() < 2 {
            continue;
        }
        let Some((ts_idx, start_ms, end_ms)) = lines.iter().enumerate().find_map(|(i, l)| {
            let (a, b) = l.split_once(',')?;
            let s = parse_srt_vtt_time_ms(a.trim())?;
            let e = parse_srt_vtt_time_ms(b.trim())?;
            (e > s).then_some((i, s, e))
        }) else {
            continue;
        };
        let text = lines[ts_idx + 1..]
            .join("\n")
            .replace("[br]", "\n")
            .replace("[BR]", "\n")
            .trim()
            .to_string();
        if !text.is_empty() {
            subviewer_cues.push(VttCue {
                start_ms,
                end_ms,
                text,
            });
        }
    }
    subviewer_cues
}

fn strip_braces_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth = 0usize;
    for ch in raw.chars() {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' && depth > 0 {
            depth -= 1;
        } else if depth == 0 {
            out.push(ch);
        }
    }
    out
}

fn parse_srt_or_vtt_cues(raw: &str) -> Vec<VttCue> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(|l| l.trim_end())
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let first = lines[0].trim();
        if first.starts_with("WEBVTT")
            || first.starts_with("NOTE")
            || first.starts_with("STYLE")
            || first.starts_with("REGION")
        {
            continue;
        }
        let Some(ts_idx) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let ts_line = lines[ts_idx];
        let mut parts = ts_line.split("-->");
        let Some(start_raw) = parts.next() else {
            continue;
        };
        let Some(end_raw) = parts.next() else {
            continue;
        };
        // Strip optional VTT cue settings after the end timestamp (e.g. `align:middle`)
        let end_token = end_raw.trim().split_whitespace().next().unwrap_or("");
        let Some(start_ms) = parse_srt_vtt_time_ms(start_raw.trim()) else {
            continue;
        };
        let Some(end_ms) = parse_srt_vtt_time_ms(end_token) else {
            continue;
        };
        if end_ms <= start_ms {
            continue;
        }
        let text = lines[ts_idx + 1..]
            .join("\n")
            .trim()
            .to_string();
        if !text.is_empty() {
            cues.push(VttCue {
                start_ms,
                end_ms,
                text,
            });
        }
    }
    cues
}

fn parse_ass_time_ms(ts: &str) -> Option<i64> {
    let mut parts = ts.split(':');
    let h: i64 = parts.next()?.trim().parse().ok()?;
    let m: i64 = parts.next()?.trim().parse().ok()?;
    let s_part = parts.next()?.trim();
    let (sec_str, frac_str) = match s_part.split_once('.') {
        Some((s, f)) => (s, f),
        None => (s_part, "0"),
    };
    let s: i64 = sec_str.parse().ok()?;
    let ms = parse_frac_ms(frac_str)?;
    Some(((h * 3600 + m * 60 + s) * 1000) + ms)
}

fn parse_srt_vtt_time_ms(ts: &str) -> Option<i64> {
    let cleaned = ts.trim().replace(',', ".");
    let parts: Vec<&str> = cleaned.split(':').collect();
    let (h, m, s_part) = match parts.as_slice() {
        [h, m, s] => (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?, *s),
        [m, s] => (0, m.parse::<i64>().ok()?, *s),
        _ => return None,
    };
    let (sec_str, frac_str) = match s_part.split_once('.') {
        Some((s, f)) => (s, f),
        None => (s_part, "0"),
    };
    let s: i64 = sec_str.parse().ok()?;
    let ms = parse_frac_ms(frac_str)?;
    Some(((h * 3600 + m * 60 + s) * 1000) + ms)
}

fn parse_frac_ms(frac: &str) -> Option<i64> {
    let digits: String = frac.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return Some(0);
    }
    match digits.len() {
        1 => Some(digits.parse::<i64>().ok()? * 100),
        2 => Some(digits.parse::<i64>().ok()? * 10),
        _ => digits[..3].parse::<i64>().ok(),
    }
}

fn format_vtt_ts(ms: i64) -> String {
    let clamped = ms.max(0);
    let hours = clamped / 3_600_000;
    let mins = (clamped % 3_600_000) / 60_000;
    let secs = (clamped % 60_000) / 1000;
    let millis = clamped % 1000;
    format!("{hours:02}:{mins:02}:{secs:02}.{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_srt_to_webvtt_with_offset() {
        let srt = "1\r\n00:00:05,500 --> 00:00:08,000\r\nHello\r\nWorld\r\n\r\n2\r\n00:00:10,000 --> 00:00:12,250\r\nSecond\r\n";
        let vtt = convert_subtitle_to_webvtt(srt, "srt", -6000);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:00.000 --> 00:00:02.000\nHello\nWorld"));
        assert!(vtt.contains("00:00:04.000 --> 00:00:06.250\nSecond"));
    }

    #[test]
    fn converts_ass_to_webvtt_stripping_tags() {
        let ass = "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:01:02.50,0:01:05.00,Default,,0,0,0,,{\\an8\\pos(100,200)}你好\\N世界\nDialogue: 0,0:01:06.00,0:01:07.00,Signs,,0,0,0,,{\\p1}m 0 0 l 100 100{\\p0}\n";
        let vtt = convert_subtitle_to_webvtt(ass, "ass", 500);
        assert!(vtt.contains("00:01:03.000 --> 00:01:05.500\n你好\n世界"));
        assert!(!vtt.contains("m 0 0"));
    }

    #[test]
    fn decodes_gb18030_utf16le_and_utf8_bom_subtitles() {
        // UTF-8 with BOM
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice("1\n00:00:01,000 --> 00:00:02,000\n你好世界\n".as_bytes());
        assert_eq!(
            decode_subtitle_text(&utf8_bom, None),
            "1\n00:00:01,000 --> 00:00:02,000\n你好世界\n"
        );

        // GB18030 / GBK Simplified Chinese
        let (gbk_bytes, _, _) = GB18030.encode("1\n00:00:01,000 --> 00:00:02,000\n外挂中文字幕\n");
        assert_eq!(
            decode_subtitle_text(&gbk_bytes, Some("zh-Hans")),
            "1\n00:00:01,000 --> 00:00:02,000\n外挂中文字幕\n"
        );

        // UTF-16LE with BOM
        let text = "1\n00:00:01,000 --> 00:00:02,000\n字幕测试\n";
        let mut utf16 = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_subtitle_text(&utf16, None), text);
    }

    #[test]
    fn converts_microdvd_and_subviewer_sub_to_webvtt() {
        let microdvd = "{1}{1}25.000\n{25}{75}{y:i}Hello|World\n";
        let vtt1 = convert_subtitle_to_webvtt(microdvd, "sub", 0);
        assert!(vtt1.contains("00:00:01.000 --> 00:00:03.000\nHello\nWorld"));

        let subviewer = "[INFORMATION]\n[TITLE]Test\n[SUBTITLE]\n\n00:00:02.50,00:00:05.00\nLine1[br]Line2\n";
        let vtt2 = convert_subtitle_to_webvtt(subviewer, "sub", 0);
        assert!(vtt2.contains("00:00:02.500 --> 00:00:05.000\nLine1\nLine2"));
    }

    fn make_pgs_ds(pts_secs: f64, epoch_start: bool) -> Vec<u8> {
        let pts90k = (pts_secs * 90_000.0).round() as u32;
        let mut out = Vec::new();
        // PCS (0x16), 11-byte minimal payload
        out.extend_from_slice(b"PG");
        out.extend_from_slice(&pts90k.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.push(0x16);
        out.extend_from_slice(&11u16.to_be_bytes());
        let mut pcs = [0u8; 11];
        pcs[7] = if epoch_start { 0x80 } else { 0x00 };
        out.extend_from_slice(&pcs);
        // END (0x80), 0-byte payload
        out.extend_from_slice(b"PG");
        out.extend_from_slice(&pts90k.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.push(0x80);
        out.extend_from_slice(&0u16.to_be_bytes());
        out
    }

    #[test]
    fn slices_pgs_window_and_walks_back_to_epoch_start() {
        let mut sup = Vec::new();
        let ds10 = make_pgs_ds(10.0, true);
        let ds100 = make_pgs_ds(100.0, true);
        let ds115 = make_pgs_ds(115.0, false); // normal update depending on ds100 epoch start
        let ds250 = make_pgs_ds(250.0, true);
        let ds500 = make_pgs_ds(500.0, true);
        sup.extend_from_slice(&ds10);
        sup.extend_from_slice(&ds100);
        sup.extend_from_slice(&ds115);
        sup.extend_from_slice(&ds250);
        sup.extend_from_slice(&ds500);

        // Request window [120, 260]: window_lo=110 hits ds115 -> walks back to ds100 (epoch start), includes ds250, excludes ds10 and ds500
        let sliced = slice_pgs_sup_window(&sup, 120.0, 260.0);
        assert_eq!(sliced.len(), ds100.len() + ds115.len() + ds250.len());
    }

    #[test]
    fn merges_primary_and_secondary_subtitles_into_single_webvtt() {
        let primary = "1\n00:00:05,000 --> 00:00:08,000\n你好世界\n";
        let secondary = "1\n00:00:05,500 --> 00:00:08,500\nHello World\n";
        let merged = merge_subtitles_to_webvtt(primary, "srt", secondary, "srt", -1000);
        assert!(merged.starts_with("WEBVTT\n\n"));
        assert!(merged.contains("00:00:04.000 --> 00:00:07.000\n你好世界"));
        assert!(merged.contains("00:00:04.500 --> 00:00:07.500\nHello World"));
    }
}
