pub mod nfo;
pub mod providers;

use std::path::Path;
use std::sync::OnceLock;

use prism_core::models::{LibraryKind, MetadataCandidate};
use prism_core::naming::{eq_normalized, has_cjk, has_latin};
use prism_core::{AppConfig, Database, Result};
use regex::Regex;
use tracing::{info, warn};

use crate::nfo::read_local_nfo;
use crate::providers::{
    download_artwork, search_bangumi, search_tmdb, tmdb_fetch_alternate_title, tmdb_fetch_by_id,
    ProviderConfig,
};

#[derive(Debug, Clone)]
pub struct ScrapeSummary {
    pub total_checked: u64,
    pub auto_matched: u64,
    pub pending_review: u64,
    pub left_unmatched: u64,
}

/// Restraint-first scraping pipeline:
/// 1. Local `.nfo` (read-only!) -> deterministic confidence 1.0 -> auto-match.
/// 2. Explicit `{tmdb-123}` or `{bgm-123}` tag in path -> deterministic confidence 1.0 -> auto-match.
/// 3. Online search (TMDB / Bangumi):
///    - High confidence (>= 0.90, e.g., exact normalized title + exact year) -> auto-match.
///    - Ambiguous (0.55..0.90) -> save top candidates as `pending_review` (NEVER pollute title/poster!).
///    - Low confidence (< 0.55) -> leave `unmatched` cleanly.
pub async fn scrape_library(
    db: &Database,
    config: &AppConfig,
    library_id: &str,
    provider_cfg: &ProviderConfig,
) -> Result<ScrapeSummary> {
    scrape_library_with_progress(db, config, library_id, provider_cfg, |_, _, _| {}).await
}

pub async fn scrape_library_with_progress<F>(
    db: &Database,
    config: &AppConfig,
    library_id: &str,
    provider_cfg: &ProviderConfig,
    on_progress: F,
) -> Result<ScrapeSummary>
where
    F: Fn(u64, u64, String) + Send + Sync,
{
    let library = db
        .get_library_by_id(library_id)
        .await?
        .ok_or_else(|| prism_core::PrismError::NotFound("library not found".to_string()))?;

    let items = db.list_items_for_scraping(library_id).await?;
    let total = items.len() as u64;
    let mut summary = ScrapeSummary {
        total_checked: 0,
        auto_matched: 0,
        pending_review: 0,
        left_unmatched: 0,
    };

    for (item_id, rel_path, source_path, display_title, year, _status) in items {
        summary.total_checked += 1;
        if summary.total_checked % 3 == 1 || summary.total_checked == total {
            on_progress(summary.total_checked, total, display_title.clone());
        }
        let src = Path::new(&source_path);

        // 1. Check read-only local `.nfo`
        if let Some(nfo) = read_local_nfo(src) {
            let mut ext_ids = serde_json::Map::new();
            if let Some(tmdb) = nfo.tmdb_id {
                ext_ids.insert("tmdb".into(), serde_json::Value::String(tmdb));
            }
            if let Some(imdb) = nfo.imdb_id {
                ext_ids.insert("imdb".into(), serde_json::Value::String(imdb));
            }
            db.apply_metadata_match(
                &item_id,
                &nfo.title,
                nfo.original_title.as_deref(),
                nfo.year.or(year),
                nfo.overview.as_deref(),
                None,
                None,
                &serde_json::Value::Object(ext_ids),
            )
            .await?;
            summary.auto_matched += 1;
            continue;
        }

        // 2. Check explicit `{tmdb-12345}` tag in path
        if let Some(tmdb_id) = extract_explicit_id(&rel_path, "tmdb") {
            if let Ok(Some(cand)) = tmdb_fetch_by_id(provider_cfg, &tmdb_id, library.kind).await {
                apply_candidate_with_config(db, config, &item_id, &cand, Some(provider_cfg)).await?;
                summary.auto_matched += 1;
                continue;
            }
        }

        // 3. Query provider(s) based on library kind
        let mut candidates = Vec::new();
        if matches!(library.kind, LibraryKind::Anime) {
            if let Ok(bgm) = search_bangumi(provider_cfg, &display_title, year).await {
                candidates.extend(bgm);
            }
            if candidates.is_empty() && provider_cfg.tmdb_api_key.is_some() {
                if let Ok(tmdb) = search_tmdb(provider_cfg, &display_title, year, library.kind).await
                {
                    candidates.extend(tmdb);
                }
            }
        } else {
            if provider_cfg.tmdb_api_key.is_some() {
                if let Ok(tmdb) = search_tmdb(provider_cfg, &display_title, year, library.kind).await
                {
                    candidates.extend(tmdb);
                }
            }
            // Fallback to Bangumi for CJK/anime items even inside Mixed libraries when no TMDB key
            if candidates.is_empty() && matches!(library.kind, LibraryKind::Mixed) {
                if let Ok(bgm) = search_bangumi(provider_cfg, &display_title, year).await {
                    candidates.extend(bgm);
                }
            }
        }

        candidates.sort_by(|a, b| {
            b.confidence
                .partial_cmp(&a.confidence)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        candidates.truncate(5);

        if let Some(top) = candidates.first() {
            // Strict restraint threshold: only auto-apply when confidence >= 0.90
            // and clearly ahead of #2 (or #2 doesn't tie it).
            let second_score = candidates.get(1).map(|c| c.confidence).unwrap_or(0.0);
            if top.confidence >= 0.90 && (top.confidence - second_score) >= 0.08 {
                if let Err(e) =
                    apply_candidate_with_config(db, config, &item_id, top, Some(provider_cfg)).await
                {
                    warn!(item_id = %item_id, error = %e, "failed to apply high-confidence match");
                } else {
                    summary.auto_matched += 1;
                    continue;
                }
            }

            let plausible: Vec<MetadataCandidate> = candidates
                .into_iter()
                .filter(|c| c.confidence >= 0.55)
                .collect();
            if !plausible.is_empty() {
                db.save_metadata_candidates(&item_id, &plausible).await?;
                summary.pending_review += 1;
                continue;
            }
        }

        summary.left_unmatched += 1;
    }

    info!(
        library = %library.name,
        checked = summary.total_checked,
        matched = summary.auto_matched,
        pending = summary.pending_review,
        unmatched = summary.left_unmatched,
        "restraint-first metadata scrape finished"
    );

    Ok(summary)
}

pub async fn apply_candidate(
    db: &Database,
    config: &AppConfig,
    item_id: &str,
    cand: &MetadataCandidate,
) -> Result<()> {
    apply_candidate_with_config(db, config, item_id, cand, None).await
}

pub async fn apply_candidate_with_config(
    db: &Database,
    config: &AppConfig,
    item_id: &str,
    cand: &MetadataCandidate,
    provider_cfg: Option<&ProviderConfig>,
) -> Result<()> {
    let mut poster_key = None;
    let mut backdrop_key = None;

    if let Some(ref url) = cand.poster_url {
        let key = format!("{item_id}_poster.jpg");
        let dest = config.posters_dir().join(&key);
        if download_artwork(url, &dest).await.is_ok() {
            poster_key = Some(key);
        }
    }

    if let Some(ref url) = cand.backdrop_url {
        let key = format!("{item_id}_backdrop.jpg");
        let dest = config.posters_dir().join(&key);
        if download_artwork(url, &dest).await.is_ok() {
            backdrop_key = Some(key);
        }
    }

    // Ensure bilingual (Chinese + English/original) pair whenever TMDB config is available
    let mut primary_title = cand.title.clone();
    let mut secondary_title = cand
        .original_title
        .clone()
        .filter(|s| !s.trim().is_empty() && !eq_normalized(&primary_title, s));

    if cand.provider == "tmdb" {
        if let Some(cfg) = provider_cfg {
            let needs_english = has_cjk(&primary_title)
                && secondary_title
                    .as_deref()
                    .map(|s| !has_latin(s))
                    .unwrap_or(true);
            let needs_chinese = !has_cjk(&primary_title)
                && secondary_title
                    .as_deref()
                    .map(|s| !has_cjk(s))
                    .unwrap_or(true);

            if needs_english {
                if let Some(en_title) =
                    tmdb_fetch_alternate_title(cfg, &cand.external_id, "en-US").await
                {
                    if !eq_normalized(&primary_title, &en_title) {
                        // Keep English title (and preserve non-Latin original if distinct, e.g. Japanese)
                        secondary_title = match secondary_title {
                            Some(orig) if !eq_normalized(&orig, &en_title) && !has_latin(&orig) => {
                                Some(format!("{en_title} / {orig}"))
                            }
                            _ => Some(en_title),
                        };
                    }
                }
            } else if needs_chinese {
                if let Some(zh_title) =
                    tmdb_fetch_alternate_title(cfg, &cand.external_id, "zh-CN").await
                {
                    if !eq_normalized(&primary_title, &zh_title) && has_cjk(&zh_title) {
                        secondary_title = Some(primary_title);
                        primary_title = zh_title;
                    }
                }
            }
        }
    }

    let mut ext = serde_json::Map::new();
    ext.insert(
        cand.provider.clone(),
        serde_json::Value::String(cand.external_id.clone()),
    );

    db.apply_metadata_match(
        item_id,
        &primary_title,
        secondary_title.as_deref(),
        cand.year,
        cand.overview.as_deref(),
        poster_key.as_deref(),
        backdrop_key.as_deref(),
        &serde_json::Value::Object(ext),
    )
    .await
}

fn extract_explicit_id(path: &str, tag: &str) -> Option<String> {
    static TMDB_RE: OnceLock<Regex> = OnceLock::new();
    static BGM_RE: OnceLock<Regex> = OnceLock::new();
    let re = match tag {
        "tmdb" => TMDB_RE.get_or_init(|| Regex::new(r"(?i)\{tmdb-(\d+)\}").unwrap()),
        _ => BGM_RE.get_or_init(|| Regex::new(r"(?i)\{bgm-(\d+)\}").unwrap()),
    };
    re.captures(path)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

pub fn compute_title_confidence(
    query_title: &str,
    query_year: Option<i32>,
    cand_title: &str,
    cand_orig: Option<&str>,
    cand_year: Option<i32>,
) -> f32 {
    let q = normalize_for_match(query_title);
    if q.is_empty() {
        return 0.0;
    }
    let best_sim = [Some(cand_title), cand_orig]
        .into_iter()
        .flatten()
        .map(|t| token_similarity(&q, &normalize_for_match(t)))
        .fold(0.0f32, f32::max);

    let year_bonus = match (query_year, cand_year) {
        (Some(qy), Some(cy)) if qy == cy => 0.12,
        (Some(qy), Some(cy)) if (qy - cy).abs() == 1 => 0.04,
        (Some(_), Some(_)) => -0.25,
        _ => 0.0,
    };

    (best_sim + year_bonus).clamp(0.0, 1.0)
}

fn normalize_for_match(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn token_similarity(a: &str, b: &str) -> f32 {
    if a == b {
        return 0.88;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let set_a: std::collections::HashSet<&str> = a.split_whitespace().collect();
    let set_b: std::collections::HashSet<&str> = b.split_whitespace().collect();
    let inter = set_a.intersection(&set_b).count() as f32;
    let union = set_a.union(&set_b).count() as f32;
    if union == 0.0 {
        0.0
    } else {
        (inter / union) * 0.84
    }
}
