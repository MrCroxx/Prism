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

use crate::parser::parse_subtitle_lang_from_name;

const VIDEO_EXTS: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "avi", "wmv", "webm", "ts", "m2ts", "mts", "flv", "mpg", "mpeg",
    "rmvb",
];

const SUBTITLE_EXTS: &[&str] = &["ass", "ssa", "srt", "vtt", "sup", "sub"];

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

            // Fast incremental skip if file size & mtime unchanged
            if let Ok(Some((_existing_id, old_size, old_mtime))) = db
                .get_existing_item_fingerprint(&lib_id, &cand.rel_path)
                .await
            {
                if old_size == file_size && old_mtime == mtime_secs {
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
                            external_subs: find_external_subtitles(path, None),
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
        let video_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file_name);

        let external_subs = path
            .parent()
            .map(|dir| find_external_subtitles(dir, Some(video_stem)))
            .unwrap_or_default();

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

fn find_external_subtitles(dir: &Path, video_stem: Option<&str>) -> Vec<UpsertSubtitleTrack> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut subs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_lower = ext.to_lowercase();
        if !SUBTITLE_EXTS.contains(&ext_lower.as_str()) {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(stem) = video_stem {
            if !fname.starts_with(stem) {
                continue;
            }
            let (language, title) = parse_subtitle_lang_from_name(stem, fname);
            subs.push(UpsertSubtitleTrack {
                source: "external".to_string(),
                stream_index: None,
                file_path: Some(p.to_string_lossy().to_string()),
                codec: ext_lower,
                language,
                title,
                is_default: false,
                is_forced: false,
            });
        } else {
            subs.push(UpsertSubtitleTrack {
                source: "external".to_string(),
                stream_index: None,
                file_path: Some(p.to_string_lossy().to_string()),
                codec: ext_lower,
                language: None,
                title: Some(fname.to_string()),
                is_default: false,
                is_forced: false,
            });
        }
    }
    subs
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
