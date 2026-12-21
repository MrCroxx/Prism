use std::path::Path;

#[derive(Debug, Clone)]
pub struct LocalNfo {
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub tmdb_id: Option<String>,
    pub imdb_id: Option<String>,
}

/// Reads an existing Kodi/Jellyfin `.nfo` sidecar file from the read-only media mount (NEVER writes).
pub fn read_local_nfo(media_source: &Path) -> Option<LocalNfo> {
    let mut candidates = Vec::new();
    candidates.push(media_source.with_extension("nfo"));
    if let Some(dir) = media_source.parent() {
        candidates.push(dir.join("movie.nfo"));
        candidates.push(dir.join("tvshow.nfo"));
    }

    for path in candidates {
        if path.is_file() {
            if let Ok(content) = std::fs::read_to_string(&path) {
                if let Some(parsed) = parse_simple_nfo(&content) {
                    return Some(parsed);
                }
            }
        }
    }
    None
}

fn parse_simple_nfo(xml: &str) -> Option<LocalNfo> {
    let title = extract_xml_tag(xml, "title")?;
    if title.is_empty() {
        return None;
    }
    let original_title = extract_xml_tag(xml, "originaltitle");
    let year = extract_xml_tag(xml, "year").and_then(|s| s.parse::<i32>().ok());
    let overview = extract_xml_tag(xml, "plot").or_else(|| extract_xml_tag(xml, "outline"));
    let tmdb_id = extract_xml_tag(xml, "tmdbid");
    let imdb_id = extract_xml_tag(xml, "imdbid").or_else(|| extract_xml_tag(xml, "id"));

    Some(LocalNfo {
        title,
        original_title,
        year,
        overview,
        tmdb_id,
        imdb_id,
    })
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let raw = xml[start..end].trim();
    if raw.is_empty() {
        None
    } else {
        Some(
            raw.replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\""),
        )
    }
}
