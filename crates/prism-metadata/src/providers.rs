use std::path::Path;
use std::time::Duration;

use prism_core::models::{LibraryKind, MetadataCandidate};
use prism_core::{PrismError, Result};
use reqwest::Client;
use serde::Deserialize;

use crate::compute_title_confidence;

#[derive(Debug, Clone, Default)]
pub struct ProviderConfig {
    pub tmdb_api_key: Option<String>,
    pub bangumi_token: Option<String>,
    pub language: String,
}

impl ProviderConfig {
    pub fn from_settings(settings: &std::collections::HashMap<String, String>) -> Self {
        let tmdb_api_key = settings
            .get("tmdb_api_key")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("PRISM_TMDB_API_KEY").ok())
            .filter(|s| !s.trim().is_empty());

        let bangumi_token = settings
            .get("bangumi_token")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("PRISM_BANGUMI_TOKEN").ok())
            .filter(|s| !s.trim().is_empty());

        let language = settings
            .get("metadata_language")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "zh-CN".to_string());

        Self {
            tmdb_api_key,
            bangumi_token,
            language,
        }
    }
}

fn http_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("PrismMediaServer/0.1 (https://github.com/mrcroxx/prism)")
        .build()
        .map_err(|e| PrismError::Internal(format!("http client init failed: {e}")))
}

#[derive(Deserialize)]
struct TmdbSearchResponse {
    #[serde(default)]
    results: Vec<TmdbResult>,
}

#[derive(Deserialize)]
struct TmdbResult {
    id: i64,
    media_type: Option<String>,
    title: Option<String>,
    name: Option<String>,
    original_title: Option<String>,
    original_name: Option<String>,
    release_date: Option<String>,
    first_air_date: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
}

pub async fn search_tmdb(
    cfg: &ProviderConfig,
    query: &str,
    year: Option<i32>,
    kind: LibraryKind,
) -> Result<Vec<MetadataCandidate>> {
    let Some(ref api_key) = cfg.tmdb_api_key else {
        return Ok(vec![]);
    };
    let client = http_client()?;
    let endpoint = match kind {
        LibraryKind::Movie => "https://api.themoviedb.org/3/search/movie",
        LibraryKind::Tv | LibraryKind::Anime => "https://api.themoviedb.org/3/search/tv",
        LibraryKind::Mixed => "https://api.themoviedb.org/3/search/multi",
    };

    let mut params = vec![
        ("api_key", api_key.as_str()),
        ("query", query),
        ("language", cfg.language.as_str()),
    ];
    let year_str = year.map(|y| y.to_string());
    if let Some(ref ys) = year_str {
        if kind == LibraryKind::Movie {
            params.push(("year", ys.as_str()));
        }
    }

    let resp: TmdbSearchResponse = client
        .get(endpoint)
        .query(&params)
        .send()
        .await
        .map_err(|e| PrismError::Internal(format!("TMDB request failed: {e}")))?
        .json()
        .await
        .map_err(|e| PrismError::Internal(format!("TMDB decode failed: {e}")))?;

    let mut out = Vec::new();
    for r in resp.results {
        if r.media_type.as_deref() == Some("person") {
            continue;
        }
        let title = match r.title.or(r.name) {
            Some(t) if !t.is_empty() => t,
            _ => continue,
        };
        let orig = r.original_title.or(r.original_name);
        let cand_year = r
            .release_date
            .or(r.first_air_date)
            .and_then(|d| d.get(0..4).and_then(|y| y.parse::<i32>().ok()));

        let confidence =
            compute_title_confidence(query, year, &title, orig.as_deref(), cand_year);

        out.push(MetadataCandidate {
            provider: "tmdb".to_string(),
            external_id: r.id.to_string(),
            title,
            original_title: orig,
            year: cand_year,
            overview: r.overview.filter(|s| !s.trim().is_empty()),
            poster_url: r
                .poster_path
                .map(|p| format!("https://image.tmdb.org/t/p/w500{p}")),
            backdrop_url: r
                .backdrop_path
                .map(|p| format!("https://image.tmdb.org/t/p/w1280{p}")),
            confidence,
        });
    }

    Ok(out)
}

pub async fn tmdb_fetch_by_id(
    cfg: &ProviderConfig,
    tmdb_id: &str,
    kind: LibraryKind,
) -> Result<Option<MetadataCandidate>> {
    let Some(ref api_key) = cfg.tmdb_api_key else {
        return Ok(None);
    };
    let client = http_client()?;
    let media_kind = match kind {
        LibraryKind::Tv | LibraryKind::Anime => "tv",
        _ => "movie",
    };
    let url = format!("https://api.themoviedb.org/3/{media_kind}/{tmdb_id}");
    let resp = client
        .get(&url)
        .query(&[
            ("api_key", api_key.as_str()),
            ("language", cfg.language.as_str()),
        ])
        .send()
        .await
        .map_err(|e| PrismError::Internal(format!("TMDB fetch failed: {e}")))?;

    if !resp.status().is_success() {
        return Ok(None);
    }

    let r: TmdbResult = resp
        .json()
        .await
        .map_err(|e| PrismError::Internal(format!("TMDB decode failed: {e}")))?;
    let title = r.title.or(r.name).unwrap_or_else(|| tmdb_id.to_string());
    let orig = r.original_title.or(r.original_name);
    let cand_year = r
        .release_date
        .or(r.first_air_date)
        .and_then(|d| d.get(0..4).and_then(|y| y.parse::<i32>().ok()));

    Ok(Some(MetadataCandidate {
        provider: "tmdb".to_string(),
        external_id: r.id.to_string(),
        title,
        original_title: orig,
        year: cand_year,
        overview: r.overview.filter(|s| !s.trim().is_empty()),
        poster_url: r
            .poster_path
            .map(|p| format!("https://image.tmdb.org/t/p/w500{p}")),
        backdrop_url: r
            .backdrop_path
            .map(|p| format!("https://image.tmdb.org/t/p/w1280{p}")),
        confidence: 1.0,
    }))
}

/// Fetches the localized title in a complementary language (e.g., `en-US` when primary is `zh-CN`,
/// or `zh-CN` when primary is `en-US`) so matched items always have bilingual Chinese + English names.
pub async fn tmdb_fetch_alternate_title(
    cfg: &ProviderConfig,
    tmdb_id: &str,
    alt_language: &str,
) -> Option<String> {
    let api_key = cfg.tmdb_api_key.as_deref()?;
    let client = http_client().ok()?;

    for media_kind in ["movie", "tv"] {
        let url = format!("https://api.themoviedb.org/3/{media_kind}/{tmdb_id}");
        let Ok(resp) = client
            .get(&url)
            .query(&[("api_key", api_key), ("language", alt_language)])
            .send()
            .await
        else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        if let Ok(r) = resp.json::<TmdbResult>().await {
            if let Some(t) = r.title.or(r.name).filter(|s| !s.trim().is_empty()) {
                return Some(t);
            }
        }
    }
    None
}

#[derive(Deserialize)]
struct BgmSearchResponse {
    #[serde(default)]
    data: Vec<BgmSubject>,
}

#[derive(Deserialize)]
struct BgmSubject {
    id: i64,
    name: String,
    name_cn: Option<String>,
    date: Option<String>,
    summary: Option<String>,
    image: Option<String>,
}

pub async fn search_bangumi(
    cfg: &ProviderConfig,
    query: &str,
    year: Option<i32>,
) -> Result<Vec<MetadataCandidate>> {
    let client = http_client()?;
    let mut req = client
        .post("https://api.bgm.tv/v0/search/subjects?limit=6")
        .json(&serde_json::json!({
            "keyword": query,
            "filter": { "type": [2] }
        }));

    if let Some(ref token) = cfg.bangumi_token {
        req = req.bearer_auth(token);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| PrismError::Internal(format!("Bangumi request failed: {e}")))?;
    if !resp.status().is_success() {
        return Ok(vec![]);
    }

    let parsed: BgmSearchResponse = resp
        .json()
        .await
        .map_err(|e| PrismError::Internal(format!("Bangumi decode failed: {e}")))?;

    let mut out = Vec::new();
    for s in parsed.data {
        let title = s
            .name_cn
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(&s.name)
            .to_string();
        let cand_year = s
            .date
            .as_deref()
            .and_then(|d| d.get(0..4).and_then(|y| y.parse::<i32>().ok()));
        let confidence =
            compute_title_confidence(query, year, &title, Some(&s.name), cand_year);

        out.push(MetadataCandidate {
            provider: "bangumi".to_string(),
            external_id: s.id.to_string(),
            title,
            original_title: Some(s.name),
            year: cand_year,
            overview: s.summary.filter(|x| !x.trim().is_empty()),
            poster_url: s.image,
            backdrop_url: None,
            confidence,
        });
    }

    Ok(out)
}

pub async fn download_artwork(url: &str, dest: &Path) -> Result<()> {
    let client = http_client()?;
    let bytes = client
        .get(url)
        .send()
        .await
        .map_err(|e| PrismError::Internal(format!("artwork download failed: {e}")))?
        .bytes()
        .await
        .map_err(|e| PrismError::Internal(format!("artwork read failed: {e}")))?;

    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(dest, &bytes).await?;
    Ok(())
}
