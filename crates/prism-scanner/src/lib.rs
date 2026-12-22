pub mod parser;

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use prism_core::models::{UpsertMediaItem, UpsertSubtitleTrack};
use prism_core::naming::parse_media_name_with_context;
use prism_core::{AppConfig, Database, PrismError, Result};
use prism_media::{extract_thumbnail, parse_bluray_disc, probe_media_file};
use tokio::sync::Semaphore;
use tracing::{info, warn};
use walkdir::WalkDir;
use xxhash_rust::xxh3::Xxh3;

use crate::parser::{
    extract_episode_key, extract_title_tokens, looks_like_binary_sub, match_external_subtitle,
    match_external_subtitle_normalized, normalized_stem_len, parse_vobsub_idx_tracks,
    subtitle_meta_from_filename, EpisodeKey, ExternalSubtitleMatch,
};
use prism_media::{decode_subtitle_text, find_companion_idx};
use unicode_normalization::UnicodeNormalization;

const VIDEO_EXTS: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "avi", "wmv", "webm", "ts", "m2ts", "mts", "flv", "mpg", "mpeg",
    "rmvb",
];

const SUBTITLE_EXTS: &[&str] = &["ass", "ssa", "srt", "vtt", "sup", "sub"];

const SUBTITLE_SUBDIRS: &[&str] = &["subs", "subtitles", "subtitle", "sub", "字幕", "ass", "srt"];

#[derive(Debug, Clone)]
pub struct ScanSummary {
    pub scanned_files: u64,
    pub added_or_updated: u64,
    pub removed: u64,
}

#[derive(Debug)]
struct DiscoveredCandidate {
    rel_path: String,
    dir_path: String,
    file_name: String,
    source_path: PathBuf,
    is_bluray: bool,
    bluray_chapters: Vec<prism_core::models::ChapterInfo>,
    bluray_duration_ms: Option<i64>,
    display_source_name: String,
    external_subs: Vec<UpsertSubtitleTrack>,
}

/// Fast, strictly read-only incremental library scanner with bounded-parallel `ffprobe`
/// and real-time `(current, total, detail)` progress reporting.
/// Thumbnails are generated separately in a background job so libraries become playable fast.
pub async fn scan_library_with_progress<F>(
    db: Database,
    library_id: String,
    on_progress: F,
) -> Result<ScanSummary>
where
    F: Fn(u64, u64, String) + Send + Sync + 'static,
{
    let library = db
        .get_library_by_id(&library_id)
        .await?
        .ok_or_else(|| PrismError::NotFound("library not found".to_string()))?;

    let root = PathBuf::from(&library.root_path);
    if !root.exists() {
        return Err(PrismError::BadRequest(format!(
            "library root path does not exist: {}",
            root.display()
        )));
    }

    info!(library = %library.name, root = %root.display(), "starting read-only library scan");
    on_progress(0, 0, "Walking directories...".to_string());

    let root_clone = root.clone();
    let candidates = tokio::task::spawn_blocking(move || discover_media(&root_clone))
        .await
        .map_err(|e| PrismError::Internal(format!("scanner task failed: {e}")))?;

    let total = candidates.len() as u64;
    on_progress(0, total, format!("Found {total} files"));

    let mut seen_rel_paths = HashSet::with_capacity(candidates.len());
    for c in &candidates {
        seen_rel_paths.insert(c.rel_path.clone());
    }

    let progress_cb = Arc::new(on_progress);
    let done_count = Arc::new(AtomicU64::new(0));
    let updated_count = Arc::new(AtomicU64::new(0));
    let sem = Arc::new(Semaphore::new(6));

    let mut handles = Vec::with_capacity(candidates.len());
    for cand in candidates {
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| PrismError::Internal(format!("semaphore closed: {e}")))?;
        let db = db.clone();
        let lib_id = library_id.clone();
        let done_count = done_count.clone();
        let updated_count = updated_count.clone();
        let progress_cb = progress_cb.clone();

        handles.push(tokio::spawn(async move {
            let _permit = permit;
            let meta = match tokio::fs::metadata(&cand.source_path).await {
                Ok(m) => m,
                Err(e) => {
                    warn!(path = %cand.source_path.display(), error = %e, "skipping unreadable file");
                    let d = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                    if d % 10 == 0 || d == total {
                        progress_cb(d, total, cand.file_name);
                    }
                    return;
                }
            };

            let file_size = meta.len() as i64;
            let mtime_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            // Fast incremental skip if file size & mtime unchanged, but still sync external subtitles
            // so newly added/removed sidecar subtitle files are always picked up on rescan.
            if let Ok(Some((existing_id, old_size, old_mtime))) = db
                .get_existing_item_fingerprint(&lib_id, &cand.rel_path)
                .await
            {
                if old_size == file_size && old_mtime == mtime_secs {
                    if let Ok(true) = db
                        .sync_external_subtitles(&existing_id, &cand.external_subs)
                        .await
                    {
                        updated_count.fetch_add(1, Ordering::Relaxed);
                    }
                    let d = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                    if d % 25 == 0 || d == total {
                        progress_cb(d, total, cand.file_name);
                    }
                    return;
                }
            }

            let source_for_hash = cand.source_path.clone();
            let quick_hash =
                tokio::task::spawn_blocking(move || compute_quick_hash(&source_for_hash))
                    .await
                    .unwrap_or_else(|_| Ok(format!("size:{file_size}")))
                    .unwrap_or_else(|_| format!("size:{file_size}"));

            let probe = match probe_media_file(&cand.source_path).await {
                Ok(p) => Some(p),
                Err(e) => {
                    warn!(path = %cand.source_path.display(), error = %e, "ffprobe failed; indexing basic entry");
                    None
                }
            };

            let parsed_name =
                parse_media_name_with_context(&cand.display_source_name, &cand.dir_path);
            let display_title = parsed_name.display_title;
            let original_title = parsed_name.secondary_title;
            let year = parsed_name.year;
            let mut all_subs = cand.external_subs;
            if let Some(ref p) = probe {
                all_subs.extend(p.embedded_subtitles.clone());
            }

            let chapters = if !cand.bluray_chapters.is_empty() {
                cand.bluray_chapters
            } else {
                probe
                    .as_ref()
                    .map(|p| p.chapters.clone())
                    .unwrap_or_default()
            };
            let duration_ms = cand
                .bluray_duration_ms
                .or_else(|| probe.as_ref().and_then(|p| p.duration_ms));

            let upsert = UpsertMediaItem {
                library_id: lib_id,
                rel_path: cand.rel_path.clone(),
                dir_path: cand.dir_path.clone(),
                file_name: cand.file_name.clone(),
                source_path: cand.source_path.to_string_lossy().to_string(),
                is_bluray: cand.is_bluray,
                file_size,
                quick_hash,
                mtime_secs,
                duration_ms,
                width: probe.as_ref().and_then(|p| p.width),
                height: probe.as_ref().and_then(|p| p.height),
                video_codec: probe.as_ref().and_then(|p| p.video_codec.clone()),
                audio_codec: probe.as_ref().and_then(|p| p.audio_codec.clone()),
                hdr_format: probe.as_ref().and_then(|p| p.hdr_format.clone()),
                container: probe.as_ref().and_then(|p| p.container.clone()),
                bitrate: probe.as_ref().and_then(|p| p.bitrate),
                streams: probe.as_ref().map(|p| p.streams.clone()).unwrap_or_default(),
                chapters,
                display_title: display_title.clone(),
                original_title,
                year,
                thumb_key: None,
            };

            match db.upsert_media_item(&upsert, &all_subs).await {
                Ok(_) => {
                    updated_count.fetch_add(1, Ordering::Relaxed);
                }
                Err(e) => {
                    warn!(rel_path = %cand.rel_path, error = %e, "failed to upsert media item");
                }
            }

            let d = done_count.fetch_add(1, Ordering::Relaxed) + 1;
            if d % 5 == 0 || d == total {
                progress_cb(d, total, display_title);
            }
        }));
    }

    for h in handles {
        let _ = h.await;
    }

    let removed = db.prune_missing_items(&library_id, &seen_rel_paths).await?;
    db.mark_library_scanned(&library_id).await?;

    let added_or_updated = updated_count.load(Ordering::Relaxed);
    info!(
        library = %library.name,
        scanned_files = total,
        added_or_updated,
        removed,
        "library scan finished"
    );

    Ok(ScanSummary {
        scanned_files: total,
        added_or_updated,
        removed,
    })
}

/// Generates missing thumbnails into `/data/metadata/thumbs/` in parallel without blocking initial library browsing.
pub async fn generate_thumbnails_with_progress<F>(
    db: Database,
    config: AppConfig,
    library_id: String,
    on_progress: F,
) -> Result<u64>
where
    F: Fn(u64, u64, String) + Send + Sync + 'static,
{
    let missing = db.list_items_missing_thumbs(&library_id).await?;
    let total = missing.len() as u64;
    if total == 0 {
        return Ok(0);
    }

    let progress_cb = Arc::new(on_progress);
    let done = Arc::new(AtomicU64::new(0));
    let generated = Arc::new(AtomicU64::new(0));
    let sem = Arc::new(Semaphore::new(4));

    let mut handles = Vec::with_capacity(missing.len());
    for (item_id, source_path, duration_ms) in missing {
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| PrismError::Internal(format!("semaphore closed: {e}")))?;
        let db = db.clone();
        let thumbs_dir = config.thumbs_dir();
        let done = done.clone();
        let generated = generated.clone();
        let progress_cb = progress_cb.clone();

        handles.push(tokio::spawn(async move {
            let _permit = permit;
            let key = format!("{item_id}.jpg");
            let dest = thumbs_dir.join(&key);
            let ok = if dest.exists() {
                true
            } else {
                extract_thumbnail(Path::new(&source_path), &dest, duration_ms)
                    .await
                    .unwrap_or(false)
            };
            if ok {
                if db.update_item_thumb_key(&item_id, &key).await.is_ok() {
                    generated.fetch_add(1, Ordering::Relaxed);
                }
            }
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            if d % 5 == 0 || d == total {
                progress_cb(d, total, format!("{d} / {total} thumbnails"));
            }
        }));
    }

    for h in handles {
        let _ = h.await;
    }

    Ok(generated.load(Ordering::Relaxed))
}

fn discover_media(root: &Path) -> Vec<DiscoveredCandidate> {
    let mut results = Vec::new();
    let mut bluray_roots: Vec<PathBuf> = Vec::new();

    let mut it = WalkDir::new(root).follow_links(true).into_iter();
    while let Some(entry_res) = it.next() {
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();

        if path != root {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with('.') || name == "@eaDir" || name == "CERTIFICATE" {
                    if entry.file_type().is_dir() {
                        it.skip_current_dir();
                    }
                    continue;
                }
            }
        }

        if entry.file_type().is_dir() {
            let bdmv_index = path.join("BDMV").join("index.bdmv");
            if bdmv_index.is_file() {
                let parsed_bd = parse_bluray_disc(path);
                let main_m2ts = parsed_bd
                    .as_ref()
                    .and_then(|bd| bd.clip_paths.first().cloned())
                    .or_else(|| find_largest_bdmv_stream(&path.join("BDMV").join("STREAM")));

                if let Some(main_m2ts) = main_m2ts {
                    if let Ok(rel) = path.strip_prefix(root) {
                        let rel_posix = to_posix(rel);
                        let dir_posix = rel.parent().map(to_posix).unwrap_or_default();
                        let disc_name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("Blu-ray Disc")
                            .to_string();
                        results.push(DiscoveredCandidate {
                            rel_path: if rel_posix.is_empty() {
                                disc_name.clone()
                            } else {
                                rel_posix
                            },
                            dir_path: dir_posix,
                            file_name: disc_name.clone(),
                            source_path: main_m2ts,
                            is_bluray: true,
                            bluray_chapters: parsed_bd
                                .as_ref()
                                .map(|bd| bd.chapters.clone())
                                .unwrap_or_default(),
                            bluray_duration_ms: parsed_bd.as_ref().map(|bd| bd.total_duration_ms),
                            display_source_name: disc_name,
                            external_subs: discover_external_subtitles_for_bluray(path),
                        });
                        bluray_roots.push(path.to_path_buf());
                    }
                }
                it.skip_current_dir();
                continue;
            }

            if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case("BDMV"))
                .unwrap_or(false)
            {
                it.skip_current_dir();
                continue;
            }
            continue;
        }

        if !entry.file_type().is_file() {
            continue;
        }

        if bluray_roots.iter().any(|br| path.starts_with(br)) {
            continue;
        }

        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_lower = ext.to_lowercase();
        if !VIDEO_EXTS.contains(&ext_lower.as_str()) {
            continue;
        }

        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_posix = to_posix(rel);
        let dir_posix = rel.parent().map(to_posix).unwrap_or_default();
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video")
            .to_string();

        let external_subs = discover_external_subtitles_for_video(path);

        results.push(DiscoveredCandidate {
            rel_path: rel_posix,
            dir_path: dir_posix,
            file_name: file_name.clone(),
            source_path: path.to_path_buf(),
            is_bluray: false,
            bluray_chapters: Vec::new(),
            bluray_duration_ms: None,
            display_source_name: file_name,
            external_subs,
        });
    }

    results
}

fn find_largest_bdmv_stream(stream_dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(stream_dir).ok()?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        let is_m2ts = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("m2ts"))
            .unwrap_or(false);
        if !is_m2ts {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if best.as_ref().map(|(s, _)| size > *s).unwrap_or(true) {
            best = Some((size, p));
        }
    }
    best.map(|(_, p)| p)
}

/// Discovers external sidecar subtitles for a media item directly from disk.
/// Used both during library scans and live on playback open so sidecar subtitles work immediately.
pub fn discover_external_subtitles_for_item(
    source_path: &Path,
    is_bluray: bool,
) -> Vec<UpsertSubtitleTrack> {
    if is_bluray {
        // Blu-ray source_path points to `<disc_root>/BDMV/STREAM/<clip>.m2ts`
        if let Some(disc_root) = source_path
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
        {
            return discover_external_subtitles_for_bluray(disc_root);
        }
    }
    discover_external_subtitles_for_video(source_path)
}

/// Discovers sidecar subtitles in the same directory as `video_path` whose filename (without extension)
/// covers the video's filename (without extension), with boundary checks and longest-stem sibling
/// video disambiguation.
pub fn discover_external_subtitles_for_video(video_path: &Path) -> Vec<UpsertSubtitleTrack> {
    let Some(dir) = video_path.parent() else {
        return Vec::new();
    };
    let Some(video_stem) = video_path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    find_external_subtitles(dir, Some(video_stem), true)
}

/// Discovers sidecar subtitles for a Blu-ray BDMV folder:
/// - All subtitle files directly inside `<disc_root>/` and `<disc_root>/Subs/`
/// - Subtitle files in `<disc_root>/..` whose filename covers `<disc_name>` (strict, no single-video fallback)
pub fn discover_external_subtitles_for_bluray(disc_root: &Path) -> Vec<UpsertSubtitleTrack> {
    let mut subs = find_external_subtitles(disc_root, None, true);
    if let (Some(parent), Some(disc_name)) = (
        disc_root.parent(),
        disc_root.file_name().and_then(|n| n.to_str()),
    ) {
        let mut seen: HashSet<String> = subs
            .iter()
            .filter_map(|s| s.file_path.clone())
            .collect();
        for track in find_external_subtitles(parent, Some(disc_name), false) {
            if let Some(ref fp) = track.file_path {
                if seen.insert(fp.clone()) {
                    subs.push(track);
                }
            }
        }
    }
    subs
}

struct SiblingVideoMeta {
    stem: String,
    nfc_len: usize,
    norm_len: usize,
    ep_key: Option<EpisodeKey>,
    title_tokens: HashSet<String>,
}

impl SiblingVideoMeta {
    fn from_stem(stem: &str) -> Self {
        Self {
            stem: stem.to_string(),
            nfc_len: stem.nfc().count(),
            norm_len: normalized_stem_len(stem),
            ep_key: extract_episode_key(stem),
            title_tokens: extract_title_tokens(stem),
        }
    }
}

struct SubtitleCandidateFile {
    path: PathBuf,
    file_name: String,
    ext_lower: String,
    /// Set when the file lives inside `<dir>/<Subs>/<nested_folder>/<file>` (e.g. Rarbg multi-episode packs)
    nested_owner_dir: Option<String>,
}

fn is_subtitle_subdir_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    SUBTITLE_SUBDIRS.contains(&lower.as_str())
}

fn collect_subtitle_files_in_dir(
    dir: &Path,
    nested_owner_dir: Option<String>,
    out: &mut Vec<SubtitleCandidateFile>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.starts_with('.') {
            continue;
        }
        let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_lower = ext.to_lowercase();
        if SUBTITLE_EXTS.contains(&ext_lower.as_str()) {
            let file_name = fname.to_string();
            out.push(SubtitleCandidateFile {
                path: p,
                file_name,
                ext_lower,
                nested_owner_dir: nested_owner_dir.clone(),
            });
        }
    }
}

/// Evaluates whether a name (`candidate_name`, either a subtitle filename or a nested `Subs/<folder>` name)
/// belongs to `target` among `all_videos`, returning `(tier, match_meta)` in priority order:
/// - Tier 1: Direct NFC case-insensitive stem coverage (with longest-stem sibling disambiguation)
/// - Tier 2: Separator-normalized stem coverage (`.`/`_`/`-`/space unified)
/// - Tier 3: Multi-video episode key match (`S01E01`, `- 01`, `第01话`, `EP01`, etc.)
/// - Tier 4: Single-video directory fallback (unambiguous when only 1 video exists in the directory)
fn match_candidate_for_video(
    candidate_name: &str,
    sub_file_name: &str,
    is_nested_folder: bool,
    target: &SiblingVideoMeta,
    all_videos: &[SiblingVideoMeta],
    allow_single_video_fallback: bool,
) -> Option<(u8, ExternalSubtitleMatch)> {
    // Tier 1: Direct coverage match
    let t1_max_len = all_videos
        .iter()
        .filter(|v| match_external_subtitle(&v.stem, candidate_name).is_some())
        .map(|v| v.nfc_len)
        .max();
    if let Some(max_len) = t1_max_len {
        if target.nfc_len == max_len {
            if let Some(m) = match_external_subtitle(&target.stem, candidate_name) {
                let meta = if is_nested_folder {
                    subtitle_meta_from_filename(sub_file_name)
                } else {
                    m
                };
                return Some((1, meta));
            }
        }
        return None;
    }

    // Tier 2: Separator-normalized coverage match
    let t2_max_len = all_videos
        .iter()
        .filter(|v| match_external_subtitle_normalized(&v.stem, candidate_name).is_some())
        .map(|v| v.norm_len)
        .max();
    if let Some(max_len) = t2_max_len {
        if target.norm_len == max_len {
            if let Some(m) = match_external_subtitle_normalized(&target.stem, candidate_name) {
                let meta = if is_nested_folder {
                    subtitle_meta_from_filename(sub_file_name)
                } else {
                    m
                };
                return Some((2, meta));
            }
        }
        return None;
    }

    // Tier 3: Season/Episode fallback for multi-video directories (e.g. different anime fansub groups)
    if all_videos.len() > 1 {
        let candidate_stem = candidate_name
            .rsplit_once('.')
            .filter(|_| !is_nested_folder)
            .map(|(s, _)| s)
            .unwrap_or(candidate_name);

        if let (Some(target_ep), Some(cand_ep)) = (target.ep_key, extract_episode_key(candidate_stem))
        {
            if target_ep.matches(cand_ep) {
                let same_ep_videos: Vec<&SiblingVideoMeta> = all_videos
                    .iter()
                    .filter(|v| v.ep_key.is_some_and(|ep| ep.matches(cand_ep)))
                    .collect();

                if same_ep_videos.len() == 1 {
                    return Some((3, subtitle_meta_from_filename(sub_file_name)));
                }

                // Multiple videos share the same episode key (e.g. mixed folder or dual versions):
                // disambiguate using non-noise title token overlap.
                let cand_tokens = extract_title_tokens(candidate_stem);
                let target_overlap = target.title_tokens.intersection(&cand_tokens).count();
                let max_overlap = same_ep_videos
                    .iter()
                    .map(|v| v.title_tokens.intersection(&cand_tokens).count())
                    .max()
                    .unwrap_or(0);

                if max_overlap > 0 && target_overlap == max_overlap {
                    return Some((3, subtitle_meta_from_filename(sub_file_name)));
                }
            }
        }
        return None;
    }

    // Tier 4: Single-video directory fallback (only 1 video exists in this directory)
    if allow_single_video_fallback && all_videos.len() == 1 {
        return Some((4, subtitle_meta_from_filename(sub_file_name)));
    }

    None
}

/// Expands a matched subtitle file into one or more `UpsertSubtitleTrack` entries.
/// - For `.sub` paired with a companion `.idx`, parses all VobSub tracks from `.idx` (`codec = "vobsub"`).
/// - For text `.sub` (MicroDVD / SubViewer) without `.idx`, emits a text `sub` track.
/// - For orphan binary `.sub` without `.idx`, returns empty (unplayable without timestamps/palette).
fn expand_external_subtitle_tracks(
    path: &Path,
    fp: String,
    ext_lower: String,
    matched: ExternalSubtitleMatch,
) -> Vec<UpsertSubtitleTrack> {
    if ext_lower != "sub" {
        return vec![UpsertSubtitleTrack {
            source: "external".to_string(),
            stream_index: None,
            file_path: Some(fp),
            codec: ext_lower,
            language: matched.language,
            title: matched.title,
            is_default: matched.is_default,
            is_forced: matched.is_forced,
        }];
    }

    if let Some(idx_path) = find_companion_idx(path) {
        if let Ok(idx_bytes) = std::fs::read(&idx_path) {
            let idx_text = decode_subtitle_text(&idx_bytes, matched.language.as_deref());
            let idx_tracks = parse_vobsub_idx_tracks(&idx_text);
            let multi_track = idx_tracks.len() > 1;
            return idx_tracks
                .into_iter()
                .map(|t| {
                    let language = t.language.or_else(|| matched.language.clone());
                    let title = match (t.title, matched.title.as_ref()) {
                        (Some(tt), Some(mt)) if !mt.eq_ignore_ascii_case(&tt) => {
                            Some(format!("{mt} · {tt}"))
                        }
                        (Some(tt), _) => Some(tt),
                        (None, Some(mt)) if multi_track => {
                            let label = language
                                .as_deref()
                                .map(|l| format!("{mt} ({l})"))
                                .unwrap_or_else(|| format!("{mt} #{}", t.index + 1));
                            Some(label)
                        }
                        (None, Some(mt)) => Some(mt.clone()),
                        (None, None) => None,
                    };
                    UpsertSubtitleTrack {
                        source: "external".to_string(),
                        stream_index: Some(t.index),
                        file_path: Some(fp.clone()),
                        codec: "vobsub".to_string(),
                        language,
                        title,
                        is_default: matched.is_default,
                        is_forced: matched.is_forced,
                    }
                })
                .collect();
        }
    }

    // No companion `.idx`: peek header bytes to distinguish text `.sub` (MicroDVD/SubViewer)
    // from an orphan binary VobSub `.sub` (which cannot be decoded without `.idx`).
    let mut header = [0u8; 256];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut header))
        .unwrap_or(0);
    if n == 0 || looks_like_binary_sub(&header[..n]) {
        return Vec::new();
    }

    vec![UpsertSubtitleTrack {
        source: "external".to_string(),
        stream_index: None,
        file_path: Some(fp),
        codec: "sub".to_string(),
        language: matched.language,
        title: matched.title,
        is_default: matched.is_default,
        is_forced: matched.is_forced,
    }]
}

fn find_external_subtitles(
    dir: &Path,
    video_stem: Option<&str>,
    allow_single_video_fallback: bool,
) -> Vec<UpsertSubtitleTrack> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut subtitle_files: Vec<SubtitleCandidateFile> = Vec::new();
    let mut sibling_videos: Vec<SiblingVideoMeta> = Vec::new();
    let mut sub_dirs: Vec<PathBuf> = Vec::new();

    for entry in entries.flatten() {
        let p = entry.path();
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // Ignore hidden files/folders and macOS AppleDouble resource forks (`._Movie.srt`)
        if fname.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            if allow_single_video_fallback && is_subtitle_subdir_name(fname) {
                sub_dirs.push(p);
            } else if video_stem.is_some() && p.join("BDMV").join("index.bdmv").is_file() {
                sibling_videos.push(SiblingVideoMeta::from_stem(fname));
            }
            continue;
        }
        if !p.is_file() {
            continue;
        }
        let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_lower = ext.to_lowercase();
        if SUBTITLE_EXTS.contains(&ext_lower.as_str()) {
            let file_name = fname.to_string();
            subtitle_files.push(SubtitleCandidateFile {
                path: p,
                file_name,
                ext_lower,
                nested_owner_dir: None,
            });
        } else if video_stem.is_some() && VIDEO_EXTS.contains(&ext_lower.as_str()) {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                sibling_videos.push(SiblingVideoMeta::from_stem(stem));
            }
        }
    }

    // Also scan common subtitle subdirectories (`Subs/`, `Subtitles/`, `字幕/`, etc.)
    // including Rarbg-style nested folders (`Subs/<VideoOrEpisodeName>/2_Chinese.srt`).
    for sd in sub_dirs {
        collect_subtitle_files_in_dir(&sd, None, &mut subtitle_files);
        if let Ok(sub_entries) = std::fs::read_dir(&sd) {
            for sub_entry in sub_entries.flatten() {
                let nested = sub_entry.path();
                if !nested.is_dir() {
                    continue;
                }
                let Some(nested_name) = nested.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if nested_name.starts_with('.') {
                    continue;
                }
                collect_subtitle_files_in_dir(
                    &nested,
                    Some(nested_name.to_string()),
                    &mut subtitle_files,
                );
            }
        }
    }

    let mut matched_tracks: Vec<(u8, String, UpsertSubtitleTrack)> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    if let Some(stem) = video_stem {
        let target = SiblingVideoMeta::from_stem(stem);
        // Ensure target is present in `sibling_videos` even if e.g. `stem` came from a Blu-ray folder name
        if !sibling_videos
            .iter()
            .any(|v| v.stem.eq_ignore_ascii_case(stem))
        {
            sibling_videos.push(SiblingVideoMeta::from_stem(stem));
        }

        for cand in subtitle_files {
            let fp = cand.path.to_string_lossy().to_string();
            if !seen_paths.insert(fp.clone()) {
                continue;
            }
            let (candidate_name, is_nested) = match cand.nested_owner_dir.as_deref() {
                Some(owner_dir) => (owner_dir, true),
                None => (cand.file_name.as_str(), false),
            };
            let Some((tier, matched)) = match_candidate_for_video(
                candidate_name,
                &cand.file_name,
                is_nested,
                &target,
                &sibling_videos,
                allow_single_video_fallback,
            ) else {
                continue;
            };

            let sort_key = cand.file_name.to_lowercase();
            for track in expand_external_subtitle_tracks(&cand.path, fp, cand.ext_lower, matched) {
                matched_tracks.push((tier, sort_key.clone(), track));
            }
        }
    } else {
        // Blu-ray disc root: include all subtitles in disc root and its `Subs/` subdirectories
        for cand in subtitle_files {
            let fp = cand.path.to_string_lossy().to_string();
            if !seen_paths.insert(fp.clone()) {
                continue;
            }
            let matched = subtitle_meta_from_filename(&cand.file_name);
            let sort_key = cand.file_name.to_lowercase();
            for track in expand_external_subtitle_tracks(&cand.path, fp, cand.ext_lower, matched) {
                matched_tracks.push((1, sort_key.clone(), track));
            }
        }
    }

    matched_tracks.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.file_path.cmp(&b.2.file_path))
            .then_with(|| a.2.stream_index.cmp(&b.2.stream_index))
    });
    matched_tracks.into_iter().map(|(_, _, t)| t).collect()
}

fn compute_quick_hash(path: &Path) -> std::io::Result<String> {
    const CHUNK: usize = 64 * 1024;
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut hasher = Xxh3::new();
    hasher.update(&len.to_le_bytes());

    let mut buf = vec![0u8; CHUNK];
    let n = file.read(&mut buf)?;
    hasher.update(&buf[..n]);

    if len > CHUNK as u64 {
        let tail_offset = len.saturating_sub(CHUNK as u64);
        file.seek(SeekFrom::Start(tail_offset))?;
        let n2 = file.read(&mut buf)?;
        hasher.update(&buf[..n2]);
    }

    Ok(format!("{:016x}", hasher.digest()))
}

fn to_posix(p: &Path) -> String {
    p.components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("prism_scanner_test_{name}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_external_subs_with_coverage_and_sibling_disambiguation() {
        let dir = make_temp_dir("subs");
        let files = [
            "Dune.mkv",
            "Dune.srt",
            "Dune.zh-Hans.ass",
            "[SubGroup] Dune [CHT].ass",
            "._Dune.srt",
            "Dune Part Two.mkv",
            "Dune Part Two.zh.srt",
            "Episode 1.mkv",
            "Episode 1.chs.ass",
            "Episode 10.mkv",
            "Episode 10.chs.ass",
            "unrelated.srt",
        ];
        for f in files {
            fs::write(dir.join(f), b"dummy").unwrap();
        }

        let dune_subs = discover_external_subtitles_for_video(&dir.join("Dune.mkv"));
        let dune_names: Vec<String> = dune_subs
            .iter()
            .map(|s| {
                Path::new(s.file_path.as_deref().unwrap())
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        assert_eq!(
            dune_names,
            vec![
                "[SubGroup] Dune [CHT].ass",
                "Dune.srt",
                "Dune.zh-Hans.ass",
            ]
        );

        let dune2_subs = discover_external_subtitles_for_video(&dir.join("Dune Part Two.mkv"));
        assert_eq!(dune2_subs.len(), 1);
        assert!(dune2_subs[0]
            .file_path
            .as_deref()
            .unwrap()
            .ends_with("Dune Part Two.zh.srt"));

        let ep1_subs = discover_external_subtitles_for_video(&dir.join("Episode 1.mkv"));
        assert_eq!(ep1_subs.len(), 1);
        assert!(ep1_subs[0]
            .file_path
            .as_deref()
            .unwrap()
            .ends_with("Episode 1.chs.ass"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_bluray_external_subs_inside_and_adjacent() {
        let root = make_temp_dir("bdmv");
        let disc = root.join("Interstellar_BDMV");
        let stream_dir = disc.join("BDMV").join("STREAM");
        fs::create_dir_all(&stream_dir).unwrap();
        let m2ts = stream_dir.join("00001.m2ts");
        fs::write(&m2ts, b"dummy").unwrap();
        fs::write(disc.join("inside.chs.ass"), b"dummy").unwrap();
        fs::write(root.join("Interstellar_BDMV.zh.srt"), b"dummy").unwrap();
        fs::write(root.join("OtherMovie.srt"), b"dummy").unwrap();

        let subs = discover_external_subtitles_for_item(&m2ts, true);
        let names: Vec<String> = subs
            .iter()
            .map(|s| {
                Path::new(s.file_path.as_deref().unwrap())
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        assert_eq!(names, vec!["inside.chs.ass", "Interstellar_BDMV.zh.srt"]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovers_single_video_folder_and_subs_subdir_fallback() {
        let dir = make_temp_dir("single_movie");
        fs::create_dir_all(dir.join("Subs")).unwrap();
        fs::write(
            dir.join("Interstellar.2014.2160p.UHD.BluRay.REMUX.mkv"),
            b"dummy",
        )
        .unwrap();
        fs::write(dir.join("Interstellar.2014.chs.srt"), b"dummy").unwrap();
        fs::write(dir.join("中英双语.ass"), b"dummy").unwrap();
        fs::write(dir.join("Subs").join("2_Chinese.srt"), b"dummy").unwrap();
        fs::write(dir.join("Subs").join("._2_Chinese.srt"), b"dummy").unwrap();

        let subs = discover_external_subtitles_for_video(
            &dir.join("Interstellar.2014.2160p.UHD.BluRay.REMUX.mkv"),
        );
        let names: Vec<String> = subs
            .iter()
            .map(|s| {
                Path::new(s.file_path.as_deref().unwrap())
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        assert_eq!(
            names,
            vec!["2_Chinese.srt", "Interstellar.2014.chs.srt", "中英双语.ass"]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_anime_and_tv_episodes_across_groups_and_nested_subs() {
        let dir = make_temp_dir("anime_season");
        fs::create_dir_all(dir.join("Subs").join("Show.S01E01.1080p")).unwrap();
        fs::create_dir_all(dir.join("Subs").join("Show.S01E02.1080p")).unwrap();

        // Anime season with different subgroup subtitle pack + numbered subtitle in Subs/
        fs::write(
            dir.join("[VCB-Studio] Frieren - 01 [Ma10p_1080p][x265_flac].mkv"),
            b"dummy",
        )
        .unwrap();
        fs::write(
            dir.join("[VCB-Studio] Frieren - 02 [Ma10p_1080p][x265_flac].mkv"),
            b"dummy",
        )
        .unwrap();
        fs::write(
            dir.join("[VCB-Studio] Frieren [NCOP 01][1080p].mkv"),
            b"dummy",
        )
        .unwrap();
        fs::write(
            dir.join("[Nekomoe kissaten] Frieren - 01 [1080p][JPSC].ass"),
            b"dummy",
        )
        .unwrap();
        fs::write(dir.join("Subs").join("02.chs.ass"), b"dummy").unwrap();

        let ep1 = discover_external_subtitles_for_video(
            &dir.join("[VCB-Studio] Frieren - 01 [Ma10p_1080p][x265_flac].mkv"),
        );
        assert_eq!(ep1.len(), 1);
        assert!(ep1[0]
            .file_path
            .as_deref()
            .unwrap()
            .ends_with("[Nekomoe kissaten] Frieren - 01 [1080p][JPSC].ass"));

        let ep2 = discover_external_subtitles_for_video(
            &dir.join("[VCB-Studio] Frieren - 02 [Ma10p_1080p][x265_flac].mkv"),
        );
        assert_eq!(ep2.len(), 1);
        assert!(ep2[0].file_path.as_deref().unwrap().ends_with("02.chs.ass"));

        // Special NCOP must NOT steal Episode 1's subtitle
        let ncop = discover_external_subtitles_for_video(
            &dir.join("[VCB-Studio] Frieren [NCOP 01][1080p].mkv"),
        );
        assert!(ncop.is_empty());

        // Rarbg nested Subs/<episode>/2_Chinese.srt layout
        let tv_dir = make_temp_dir("tv_nested");
        fs::create_dir_all(tv_dir.join("Subs").join("Show.S01E01.1080p")).unwrap();
        fs::create_dir_all(tv_dir.join("Subs").join("Show.S01E02.1080p")).unwrap();
        fs::write(tv_dir.join("Show.S01E01.1080p.BluRay.mkv"), b"dummy").unwrap();
        fs::write(tv_dir.join("Show.S01E02.1080p.BluRay.mkv"), b"dummy").unwrap();
        fs::write(
            tv_dir
                .join("Subs")
                .join("Show.S01E01.1080p")
                .join("2_Chinese.srt"),
            b"dummy",
        )
        .unwrap();
        fs::write(
            tv_dir
                .join("Subs")
                .join("Show.S01E02.1080p")
                .join("2_Chinese.srt"),
            b"dummy",
        )
        .unwrap();

        let tv_ep1 = discover_external_subtitles_for_video(
            &tv_dir.join("Show.S01E01.1080p.BluRay.mkv"),
        );
        assert_eq!(tv_ep1.len(), 1);
        assert!(tv_ep1[0]
            .file_path
            .as_deref()
            .unwrap()
            .contains("Show.S01E01.1080p"));

        // Mixed folder with two different shows on S01E01 disambiguated by title token
        let mix_dir = make_temp_dir("mixed_shows");
        fs::write(mix_dir.join("Frieren.S01E01.1080p.mkv"), b"dummy").unwrap();
        fs::write(mix_dir.join("Dandadan.S01E01.1080p.mkv"), b"dummy").unwrap();
        fs::write(mix_dir.join("Frieren.S01E01.chs.srt"), b"dummy").unwrap();
        fs::write(mix_dir.join("01.srt"), b"dummy").unwrap(); // ambiguous between 2 shows

        let mix_frieren =
            discover_external_subtitles_for_video(&mix_dir.join("Frieren.S01E01.1080p.mkv"));
        assert_eq!(mix_frieren.len(), 1);
        assert!(mix_frieren[0]
            .file_path
            .as_deref()
            .unwrap()
            .ends_with("Frieren.S01E01.chs.srt"));

        let mix_dandadan =
            discover_external_subtitles_for_video(&mix_dir.join("Dandadan.S01E01.1080p.mkv"));
        assert!(mix_dandadan.is_empty());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&tv_dir);
        let _ = fs::remove_dir_all(&mix_dir);
    }

    #[test]
    fn discovers_vobsub_idx_sub_tracks_and_text_sub_files() {
        let dir = make_temp_dir("sub_formats");
        fs::write(dir.join("Movie.mkv"), b"dummy").unwrap();

        // 1. Multi-track VobSub `.idx` + `.sub`
        let idx = "\
# VobSub index file, v7
size: 720x480
palette: 000000, ffffff, 808080, 404040, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000, 000000
id: en, index: 0
timestamp: 00:00:01:000, filepos: 000000000
id: zh, index: 1
# alt: Simplified Chinese
timestamp: 00:00:01:000, filepos: 000000800
";
        fs::write(dir.join("Movie.idx"), idx).unwrap();
        fs::write(dir.join("Movie.sub"), [0x00, 0x00, 0x01, 0xBA, 0x44, 0x00]).unwrap();

        // 2. Text MicroDVD `.sub` without `.idx`
        fs::write(
            dir.join("Movie.chs.sub"),
            "{1}{1}23.976\n{24}{72}你好世界\n",
        )
        .unwrap();

        // 3. Orphan binary VobSub `.sub` without `.idx` -> must be ignored
        fs::write(
            dir.join("Movie.orphan.sub"),
            [0x00, 0x00, 0x01, 0xBA, 0x44, 0x00],
        )
        .unwrap();

        let subs = discover_external_subtitles_for_video(&dir.join("Movie.mkv"));
        assert_eq!(subs.len(), 3);

        // Movie.chs.sub (text) + Movie.sub track 0 (en) + Movie.sub track 1 (zh)
        let text_sub = subs.iter().find(|s| s.codec == "sub").unwrap();
        assert_eq!(text_sub.language.as_deref(), Some("zh-Hans"));
        assert_eq!(text_sub.stream_index, None);

        let vobsubs: Vec<&UpsertSubtitleTrack> =
            subs.iter().filter(|s| s.codec == "vobsub").collect();
        assert_eq!(vobsubs.len(), 2);
        assert_eq!(vobsubs[0].stream_index, Some(0));
        assert_eq!(vobsubs[0].language.as_deref(), Some("en"));
        assert_eq!(vobsubs[1].stream_index, Some(1));
        assert_eq!(vobsubs[1].language.as_deref(), Some("zh"));
        assert_eq!(vobsubs[1].title.as_deref(), Some("Simplified Chinese"));

        let _ = fs::remove_dir_all(&dir);
    }
}
