use std::sync::OnceLock;

use regex::Regex;

/// Structured metadata extracted from a media filename or folder name without discarding
/// bilingual titles or version-distinguishing signals (edition, cut, source, release group).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedMediaName {
    pub display_title: String,
    pub secondary_title: Option<String>,
    pub year: Option<i32>,
    pub version_tags: Vec<String>,
}

const VIDEO_EXTS: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "avi", "wmv", "webm", "ts", "m2ts", "mts", "flv", "mpg", "mpeg",
    "rmvb",
];

/// Backwards-compatible helper returning `(display_title, year)`.
pub fn parse_display_title(raw_name: &str) -> (String, Option<i32>) {
    let parsed = parse_media_name(raw_name);
    (parsed.display_title, parsed.year)
}

/// Parses a single filename or folder name into primary/secondary (bilingual) titles,
/// optional release year, and ordered concise version-distinguishing tags.
pub fn parse_media_name(raw_name: &str) -> ParsedMediaName {
    let stem = strip_video_ext(raw_name).trim();
    if stem.is_empty() {
        return ParsedMediaName {
            display_title: raw_name.to_string(),
            ..Default::default()
        };
    }

    let year = extract_year(stem);
    let version_tags = extract_version_tags(stem);
    let (display_title, secondary_title) = extract_bilingual_titles(stem, year);

    ParsedMediaName {
        display_title,
        secondary_title,
        year,
        version_tags,
    }
}

/// Parses a media item's filename together with its parent folder path so generic filenames
/// (like `movie.mkv` or Blu-ray disc directories) still inherit bilingual titles and version cues
/// from the immediate enclosing release folder.
pub fn parse_media_name_with_context(file_name: &str, dir_path: &str) -> ParsedMediaName {
    let mut parsed = parse_media_name(file_name);
    let parent_seg = dir_path
        .rsplit('/')
        .find(|seg| !seg.trim().is_empty());

    let Some(parent) = parent_seg else {
        return parsed;
    };

    let parent_parsed = parse_media_name(parent);

    // If the file itself is generic (e.g. "00001.m2ts", "movie.mkv", "video.mp4"), adopt parent titles
    let is_generic_file = is_generic_stem(strip_video_ext(file_name));
    if is_generic_file && !parent_parsed.display_title.is_empty() {
        parsed.display_title = parent_parsed.display_title.clone();
        if parsed.secondary_title.is_none() {
            parsed.secondary_title = parent_parsed.secondary_title.clone();
        }
    } else if parsed.secondary_title.is_none() {
        // Inherit complementary language title from parent folder if it matches the same work
        if let Some(ref p_sec) = parent_parsed.secondary_title {
            if !eq_normalized(&parsed.display_title, p_sec) {
                parsed.secondary_title = Some(p_sec.clone());
            }
        } else if !parent_parsed.display_title.is_empty()
            && has_cjk(&parsed.display_title) != has_cjk(&parent_parsed.display_title)
            && !is_generic_folder(&parent_parsed.display_title)
        {
            // Parent has the other language (e.g. CJK folder containing English filename or vice versa)
            if has_cjk(&parent_parsed.display_title) && !has_cjk(&parsed.display_title) {
                // Keep episode tag if present on file
                let ep = extract_episode_tag(file_name);
                let orig = parsed.display_title.clone();
                parsed.display_title = match ep {
                    Some(ref e) if !parent_parsed.display_title.to_uppercase().contains(e) => {
                        format!("{} {e}", parent_parsed.display_title)
                    }
                    _ => parent_parsed.display_title.clone(),
                };
                parsed.secondary_title = Some(orig);
            } else {
                parsed.secondary_title = Some(parent_parsed.display_title.clone());
            }
        }
    }

    if parsed.year.is_none() {
        parsed.year = parent_parsed.year;
    }

    // Merge version tags from parent folder when missing on the file itself
    for tag in parent_parsed.version_tags {
        if !parsed
            .version_tags
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&tag))
        {
            parsed.version_tags.push(tag);
        }
    }
    parsed.version_tags.truncate(5);

    parsed
}

fn strip_video_ext(raw_name: &str) -> &str {
    raw_name
        .rsplit_once('.')
        .map(|(s, ext)| {
            if VIDEO_EXTS.contains(&ext.to_lowercase().as_str()) {
                s
            } else {
                raw_name
            }
        })
        .unwrap_or(raw_name)
}

fn is_generic_stem(stem: &str) -> bool {
    let lower = stem.trim().to_lowercase();
    if lower.is_empty() {
        return true;
    }
    if matches!(
        lower.as_str(),
        "movie" | "video" | "film" | "main" | "feature" | "index" | "bdmv" | "disc" | "disk"
    ) {
        return true;
    }
    // Pure digits like "00001" or "00800"
    lower.chars().all(|c| c.is_ascii_digit())
}

fn is_generic_folder(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    matches!(
        lower.as_str(),
        "movies"
            | "movie"
            | "tv"
            | "shows"
            | "series"
            | "anime"
            | "downloads"
            | "media"
            | "videos"
            | "films"
            | "bdmv"
            | "season 1"
            | "season 2"
            | "season 3"
            | "season 01"
            | "season 02"
            | "s01"
            | "s02"
            | "extras"
            | "specials"
    )
}

fn extract_year(stem: &str) -> Option<i32> {
    static YEAR_RE: OnceLock<Regex> = OnceLock::new();
    let re = YEAR_RE
        .get_or_init(|| Regex::new(r"(?:^|[\s._(\[-])((?:19|20)\d{2})(?:[\s._)\]-]|$)").unwrap());
    // Prefer a plausible release year (skip things like "2160" already excluded by 19/20, or "2001" in title if another year follows)
    let mut found = None;
    for cap in re.captures_iter(stem) {
        if let Some(m) = cap.get(1) {
            if let Ok(y) = m.as_str().parse::<i32>() {
                if (1920..=2035).contains(&y) {
                    found = Some(y);
                }
            }
        }
    }
    found
}

fn extract_bilingual_titles(stem: &str, year: Option<i32>) -> (String, Option<String>) {
    static BRACKET_RE: OnceLock<Regex> = OnceLock::new();
    static TECH_TAGS_RE: OnceLock<Regex> = OnceLock::new();
    static EDITION_CUT_RE: OnceLock<Regex> = OnceLock::new();
    static TRAILING_GROUP_RE: OnceLock<Regex> = OnceLock::new();
    static SPACE_RE: OnceLock<Regex> = OnceLock::new();

    let bracket_re = BRACKET_RE.get_or_init(|| Regex::new(r"\[[^\]]*\]|【[^】]*】").unwrap());
    let tech_re = TECH_TAGS_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s._(\[-])(2160p|1080p|720p|480p|576p|4k|uhd|bluray|blu-ray|bdrip|bdremux|remux|web-dl|webdl|webrip|hdtv|dvdrip|dvd|x264|x265|h264|h265|h\.?264|h\.?265|hevc|avc|av1|10bit|hdr10\+?|hdr|dv|dovi|dolby|atmos|truehd|dts-hd|dts|ma|flac|aac|ac3|eac3|ddp5\.1|dd5\.1|ma10p|hi10p|complete|repack|proper|internal)\b.*$").unwrap()
    });
    let edition_cut_re = EDITION_CUT_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s._(\[-])(director'?s?[\s._-]*cut|extended(?:[\s._-]*(?:cut|edition))?|theatrical(?:[\s._-]*(?:cut|edition))?|final[\s._-]*cut|ultimate(?:[\s._-]*(?:cut|edition))?|unrated|uncut|imax(?:[\s._-]*enhanced)?|remastered|open[\s._-]*matte|special[\s._-]*edition|collector'?s?[\s._-]*edition|criterion(?:[\s._-]*collection)?|3d|hsbs|sbs)\b.*$").unwrap()
    });
    let trailing_group_re =
        TRAILING_GROUP_RE.get_or_init(|| Regex::new(r"[￡@].*$").unwrap());
    let space_re = SPACE_RE.get_or_init(|| Regex::new(r"\s+").unwrap());

    let leading_cjk = extract_leading_cjk_bracket(stem);
    let ep_tag = extract_episode_tag(stem);

    let without_group = trailing_group_re.replace(stem, " ");
    let without_brackets = bracket_re.replace_all(&without_group, " ");
    let replaced_seps = without_brackets.replace(['.', '_'], " ");
    let without_tech = tech_re.replace(&replaced_seps, " ");
    let without_edition = edition_cut_re.replace(&without_tech, " ");

    let mut cleaned = without_edition.to_string();
    if let Some(y) = year {
        // Only strip year when it looks like a trailing/parenthesized release year, not the entire title (e.g. "1917" or "2012")
        let candidate = cleaned
            .replace(&format!("({y})"), " ")
            .replace(&format!(" {y}"), " ");
        if !candidate.trim().is_empty() {
            cleaned = candidate;
        }
    }
    cleaned = cleaned.replace("()", " ");
    let cleaned = space_re
        .replace_all(&cleaned, " ")
        .trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '_' || c == '/' || c == '|')
        .to_string();

    // Case 1: Leading CJK bracket `[中文名]` + cleaned English/alternate remainder
    if let Some(cjk) = leading_cjk {
        let primary = match ep_tag {
            Some(ref ep) if !cjk.to_uppercase().contains(ep) => format!("{cjk} {ep}"),
            _ => cjk.clone(),
        };
        if cleaned.is_empty() || eq_normalized(&cjk, &cleaned) {
            return (primary, None);
        }
        // Remove duplicated leading CJK from cleaned if present
        let rest = cleaned.replace(&cjk, " ");
        let mut rest = space_re
            .replace_all(&rest, " ")
            .trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '_' || c == '/' || c == '|')
            .to_string();
        if let Some(ref ep) = ep_tag {
            if !rest.is_empty() && !rest.to_uppercase().contains(ep) {
                rest = format!("{rest} {ep}");
            }
        }
        let secondary = if rest.is_empty()
            || eq_normalized(&primary, &rest)
            || is_only_episode_marker(&rest)
        {
            None
        } else {
            Some(rest)
        };
        return (primary, secondary);
    }

    if cleaned.is_empty() {
        return (stem.to_string(), None);
    }

    // Case 2: Explicit separator between bilingual titles, e.g. "千与千寻 / Spirited Away" or "Frieren | 葬送的芙莉莲"
    if let Some((a, b)) = split_explicit_bilingual(&cleaned) {
        return order_bilingual_pair(a, b, ep_tag.as_deref());
    }

    // Case 3: Inline CJK + Latin bilingual title, e.g. "流浪地球 The Wandering Earth" or "Interstellar 星际穿越"
    if let Some((cjk_part, latin_part)) = split_cjk_and_latin(&cleaned) {
        return order_bilingual_pair(cjk_part, latin_part, ep_tag.as_deref());
    }

    let primary = match ep_tag {
        Some(ref ep) if !cleaned.to_uppercase().contains(ep) => format!("{cleaned} {ep}"),
        _ => cleaned,
    };
    (primary, None)
}

fn split_explicit_bilingual(s: &str) -> Option<(String, String)> {
    for sep in [" / ", " | ", " ｜ ", " ／ "] {
        if let Some((left, right)) = s.split_once(sep) {
            let l = left.trim();
            let r = right.trim();
            if !l.is_empty() && !r.is_empty() && has_cjk(l) != has_cjk(r) {
                return Some((l.to_string(), r.to_string()));
            }
        }
    }
    None
}

/// Splits a cleaned title containing both a CJK segment and a Latin segment into `(cjk, latin)`
/// only when both sides look like real titles (avoiding false splits on single words like "S01" or "E02").
fn split_cjk_and_latin(s: &str) -> Option<(String, String)> {
    if !has_cjk(s) || !has_latin(s) {
        return None;
    }

    let tokens: Vec<&str> = s.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }

    // Check CJK prefix followed by Latin suffix: e.g. "流浪地球 The Wandering Earth"
    let mut split_idx = None;
    let first_is_cjk = has_cjk(tokens[0]);

    if first_is_cjk {
        for (i, tok) in tokens.iter().enumerate().skip(1) {
            if !has_cjk(tok) && has_latin(tok) && !is_episode_or_season_token(tok) {
                // Verify the remaining tokens are predominantly non-CJK
                let rest = &tokens[i..];
                if !rest.iter().any(|t| has_cjk(t)) {
                    split_idx = Some((i, true));
                    break;
                }
            }
        }
    } else if has_latin(tokens[0]) {
        // Check Latin prefix followed by CJK suffix: e.g. "Interstellar 星际穿越"
        for (i, tok) in tokens.iter().enumerate().skip(1) {
            if has_cjk(tok) {
                let left = &tokens[..i];
                if left.iter().any(|t| has_latin(t)) && !left.iter().any(|t| has_cjk(t)) {
                    split_idx = Some((i, false));
                    break;
                }
            }
        }
    }

    let (idx, cjk_first) = split_idx?;
    let left = tokens[..idx].join(" ");
    let right = tokens[idx..].join(" ");
    let (cjk, latin) = if cjk_first { (left, right) } else { (right, left) };

    let latin_alpha_count = latin.chars().filter(|c| c.is_ascii_alphabetic()).count();
    // Require at least 3 Latin letters and not purely an episode/season marker like "S01E01" or "OVA"
    if latin_alpha_count < 3 || is_only_episode_marker(&latin) {
        return None;
    }

    Some((cjk, latin))
}

fn order_bilingual_pair(a: String, b: String, ep_tag: Option<&str>) -> (String, Option<String>) {
    let (mut primary, mut secondary) = if has_cjk(&a) && !has_cjk(&b) {
        (a, b)
    } else if has_cjk(&b) && !has_cjk(&a) {
        (b, a)
    } else {
        (a, b)
    };

    // Ensure episode/season marker is preserved cleanly on both titles when present
    if let Some(ep) = ep_tag {
        let ep_u = ep.to_uppercase();
        if !primary.to_uppercase().contains(&ep_u) {
            primary = format!("{primary} {ep_u}");
        }
        if !secondary.is_empty() && !secondary.to_uppercase().contains(&ep_u) {
            secondary = format!("{secondary} {ep_u}");
        }
    }

    primary = primary.trim().to_string();
    secondary = secondary.trim().to_string();

    if secondary.is_empty() || eq_normalized(&primary, &secondary) {
        (primary, None)
    } else {
        (primary, Some(secondary))
    }
}

/// Extracts concise, ordered version-distinguishing tags from a raw filename or folder name:
/// Edition/Cut -> Language/Dub/Special -> Source/Rip -> Release Group -> Custom CJK notes.
pub fn extract_version_tags(stem: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let lower = stem.to_lowercase();

    let mut push_unique = |tag: &str| {
        let t = tag.trim();
        if !t.is_empty() && !tags.iter().any(|existing| existing.eq_ignore_ascii_case(t)) {
            tags.push(t.to_string());
        }
    };

    // 1. Edition / Cut / Content version (most important distinction!)
    static EDITIONS: &[(&str, &str)] = &[
        (r"(?i)\bdirector'?s?[\s._-]*cut\b|导演剪辑版?|导剪版?", "Director's Cut"),
        (r"(?i)\bextended(?:[\s._-]*(?:cut|edition))?\b|加长版?", "Extended"),
        (r"(?i)\bfinal[\s._-]*cut\b|终极剪辑版?", "Final Cut"),
        (r"(?i)\bultimate(?:[\s._-]*(?:cut|edition))?\b|终极版", "Ultimate"),
        (r"(?i)\btheatrical(?:[\s._-]*(?:cut|edition))?\b|剧场版|公映版", "Theatrical"),
        (r"(?i)\bunrated\b|未分级版?", "Unrated"),
        (r"(?i)\buncut\b|未删减版?|无删减版?", "Uncut"),
        (r"(?i)\bimax(?:[\s._-]*enhanced)?\b", "IMAX"),
        (r"(?i)\bopen[\s._-]*matte\b|满屏版", "Open Matte"),
        (r"(?i)\bremastered\b|修复版|重制版", "Remastered"),
        (r"(?i)\bcriterion(?:[\s._-]*collection)?\b", "Criterion"),
        (r"(?i)\bspecial[\s._-]*edition\b|特别版", "Special Ed."),
        (r"(?i)\bcomplete\b|完整版|全集", "Complete"),
        (r"(?i)\b(?:3d|hsbs|half[\s._-]*sbs)\b", "3D"),
        (r"(?i)\b120\s*fps\b", "120fps"),
        (r"(?i)\b60\s*fps\b", "60fps"),
        (r"(?i)\bhfr\b", "HFR"),
        (r"(?i)\bdiy\b", "DIY"),
    ];

    static EDITION_REGEXES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let edition_res = EDITION_REGEXES.get_or_init(|| {
        EDITIONS
            .iter()
            .map(|(pat, label)| (Regex::new(pat).unwrap(), *label))
            .collect()
    });
    for (re, label) in edition_res {
        if re.is_match(stem) {
            push_unique(label);
        }
    }

    // 2. Dub / Multi-audio language notes commonly written in CJK release names
    if stem.contains("国粤英") {
        push_unique("国粤英");
    } else if stem.contains("国粤双语") || stem.contains("国粤") {
        push_unique("国粤双语");
    } else if stem.contains("国英双语") || stem.contains("国英") {
        push_unique("国英双语");
    } else if stem.contains("双语") {
        push_unique("双语");
    } else if stem.contains("国语") || stem.contains("国配") {
        push_unique("国语");
    } else if stem.contains("粤语") || stem.contains("粤配") {
        push_unique("粤语");
    } else if stem.contains("台配") {
        push_unique("台配");
    }

    // 3. Source / Packaging type
    if lower.contains("bdremux") || has_word(&lower, "remux") {
        push_unique("REMUX");
    } else if lower.contains("web-dl") || lower.contains("webdl") {
        push_unique("WEB-DL");
    } else if lower.contains("webrip") || lower.contains("web-rip") {
        push_unique("WEBRip");
    } else if lower.contains("bdrip") || lower.contains("bd-rip") {
        push_unique("BDRip");
    } else if lower.contains("uhd") && (lower.contains("bluray") || lower.contains("blu-ray")) {
        push_unique("UHD BluRay");
    } else if lower.contains("bluray") || lower.contains("blu-ray") {
        push_unique("BluRay");
    } else if has_word(&lower, "hdtv") {
        push_unique("HDTV");
    } else if lower.contains("dvdrip") || has_word(&lower, "dvd") {
        push_unique("DVD");
    }

    // 4. Release / Sub group (anime leading bracket or PT trailing `-Group` / `@Group`)
    if let Some(group) = extract_release_group(stem) {
        push_unique(&group);
    }

    // 5. Preserve concise custom CJK bracket notes (e.g. `[无台标]`, `[特效字幕]`) if not already covered
    drop(push_unique);
    for note in extract_custom_cjk_brackets(stem) {
        if tags.len() >= 5 {
            break;
        }
        let t = note.trim();
        if !t.is_empty() && !tags.iter().any(|existing| existing.eq_ignore_ascii_case(t)) {
            tags.push(t.to_string());
        }
    }

    tags.truncate(5);
    tags
}

fn extract_release_group(stem: &str) -> Option<String> {
    static AT_GROUP_RE: OnceLock<Regex> = OnceLock::new();
    static DASH_GROUP_RE: OnceLock<Regex> = OnceLock::new();

    // Leading `[SubGroup]` or `【SubGroup】` (e.g. `[VCB-Studio]`, `[LoliHouse]`, `【字幕组】`)
    let trimmed = stem.trim();
    let leading_inner = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split_once(']').map(|(inner, _)| inner.trim())
    } else if let Some(rest) = trimmed.strip_prefix('【') {
        rest.split_once('】').map(|(inner, _)| inner.trim())
    } else {
        None
    };

    if let Some(inner) = leading_inner {
        if !inner.is_empty() && inner.chars().count() <= 24 {
            let is_cjk = has_cjk(inner);
            let is_sub_label = inner.contains("字幕")
                || inner.contains("压制")
                || inner.contains("搬运")
                || inner.contains("工作室")
                || inner.to_lowercase().contains("studio")
                || inner.to_lowercase().contains("raws")
                || inner.to_lowercase().contains("sub");
            // Leading ASCII bracket before the title is almost always an anime/fansub release group
            if (!is_cjk && has_latin(inner) && !is_tech_token(inner)) || is_sub_label {
                return Some(inner.to_string());
            }
        }
    }

    // Trailing `@Group` or `￡Group`
    let at_re = AT_GROUP_RE
        .get_or_init(|| Regex::new(r"[@￡]([A-Za-z0-9][A-Za-z0-9._-]{1,20})$").unwrap());
    if let Some(cap) = at_re.captures(trimmed) {
        if let Some(m) = cap.get(1) {
            let g = m.as_str().trim_end_matches(['.', '-', '_']);
            if !g.is_empty() && !is_tech_token(g) {
                return Some(g.to_string());
            }
        }
    }

    // Trailing `-Group` after tech tags (standard scene/PT convention)
    let dash_re = DASH_GROUP_RE
        .get_or_init(|| Regex::new(r"-([A-Za-z][A-Za-z0-9]{1,18})$").unwrap());
    if let Some(cap) = dash_re.captures(trimmed) {
        if let Some(m) = cap.get(1) {
            let g = m.as_str();
            // Only treat `-Group` as a release group if the filename looks like a tagged release
            if !is_tech_token(g) && looks_like_release_name(trimmed) {
                return Some(g.to_string());
            }
        }
    }

    None
}

fn extract_custom_cjk_brackets(stem: &str) -> Vec<String> {
    static BRACKET_RE: OnceLock<Regex> = OnceLock::new();
    let re = BRACKET_RE.get_or_init(|| Regex::new(r"\[([^\]]{2,16})\]|【([^】]{2,16})】").unwrap());
    let mut out = Vec::new();
    for (idx, cap) in re.captures_iter(stem).enumerate() {
        let Some(m) = cap.get(1).or_else(|| cap.get(2)) else {
            continue;
        };
        let text = m.as_str().trim();
        // Skip leading bracket (that's either the movie title or the release group)
        if idx == 0 && (stem.starts_with('[') || stem.starts_with('【')) {
            continue;
        }
        if has_cjk(text)
            && !text.contains("字幕")
            && !text.contains("压制")
            && !text.contains("国粤")
            && !text.contains("国语")
            && !text.contains("粤语")
            && !text.contains("双语")
            && !text.contains("未删减")
            && !text.contains("完整版")
            && !text.contains("加长")
            && !text.contains("导剪")
            && !text.contains("修复")
        {
            out.push(text.to_string());
        }
    }
    out
}

fn looks_like_release_name(s: &str) -> bool {
    let lower = s.to_lowercase();
    lower.contains("2160p")
        || lower.contains("1080p")
        || lower.contains("720p")
        || lower.contains("bluray")
        || lower.contains("blu-ray")
        || lower.contains("remux")
        || lower.contains("web-dl")
        || lower.contains("webdl")
        || lower.contains("webrip")
        || lower.contains("x264")
        || lower.contains("x265")
        || lower.contains("hevc")
        || lower.contains("h264")
        || lower.contains("h265")
        || lower.contains("hdtv")
}

fn is_tech_token(s: &str) -> bool {
    let lower = s.to_lowercase();
    matches!(
        lower.as_str(),
        "dl" | "ray"
            | "hd"
            | "ma"
            | "rip"
            | "x264"
            | "x265"
            | "h264"
            | "h265"
            | "hevc"
            | "avc"
            | "av1"
            | "hdr"
            | "hdr10"
            | "dv"
            | "dovi"
            | "sdr"
            | "aac"
            | "ac3"
            | "eac3"
            | "flac"
            | "dts"
            | "truehd"
            | "atmos"
            | "remux"
            | "bluray"
            | "10bit"
            | "8bit"
            | "1080p"
            | "2160p"
            | "720p"
            | "4k"
            | "uhd"
            | "cut"
            | "edition"
            | "complete"
            | "repack"
            | "proper"
    )
}

fn has_word(lower: &str, word: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == word)
}

fn extract_leading_cjk_bracket(s: &str) -> Option<String> {
    let trimmed = s.trim();
    let inner = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split_once(']')?.0
    } else if let Some(rest) = trimmed.strip_prefix('【') {
        rest.split_once('】')?.0
    } else {
        return None;
    };
    if has_cjk(inner)
        && inner.chars().count() <= 30
        && !inner.contains("字幕")
        && !inner.contains("压制")
        && !inner.contains("搬运")
        && !inner.contains("工作室")
    {
        Some(inner.trim().to_string())
    } else {
        None
    }
}

fn extract_episode_tag(s: &str) -> Option<String> {
    static EP_RE: OnceLock<Regex> = OnceLock::new();
    let re = EP_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s._(\[-])(S\d{1,2}E\d{1,3}|S\d{1,2}-S\d{1,2}|S\d{1,2}|E\d{1,3}|EP\d{1,3})(?:[\s._)\]-]|$)")
            .unwrap()
    });
    re.captures(s)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_uppercase())
}

/// Detects HDR / Dolby Vision cues directly from a release name (especially helpful when
/// distinguishing DV+HDR hybrid vs DV-only releases on folder cards).
pub fn extract_hdr_hint(name: &str) -> Option<String> {
    let has_dv = has_word_ci(name, "dv") || has_word_ci(name, "dovi") || name.to_lowercase().contains("dolby.vision") || name.to_lowercase().contains("dolby vision");
    let has_hdr10p = name.to_lowercase().contains("hdr10+");
    let has_hdr = has_hdr10p || has_word_ci(name, "hdr10") || has_word_ci(name, "hdr");
    let has_hlg = has_word_ci(name, "hlg");
    match (has_dv, has_hdr10p, has_hdr, has_hlg) {
        (true, true, _, _) => Some("DV + HDR10+".to_string()),
        (true, false, true, _) => Some("DV + HDR".to_string()),
        (true, false, false, _) => Some("Dolby Vision".to_string()),
        (false, true, _, _) => Some("HDR10+".to_string()),
        (false, false, true, _) => Some("HDR10".to_string()),
        (false, false, false, true) => Some("HLG".to_string()),
        _ => None,
    }
}

fn has_word_ci(s: &str, word: &str) -> bool {
    let lower = s.to_lowercase();
    has_word(&lower, word)
}

fn is_episode_or_season_token(tok: &str) -> bool {
    static TOK_RE: OnceLock<Regex> = OnceLock::new();
    let re = TOK_RE
        .get_or_init(|| Regex::new(r"(?i)^(?:S\d{1,2}(?:E\d{1,3}|-S\d{1,2})?|E\d{1,3}|EP\d{1,3}|OVA\d*|SP\d*)$").unwrap());
    re.is_match(tok)
}

fn is_only_episode_marker(s: &str) -> bool {
    s.split_whitespace().all(is_episode_or_season_token)
}

pub fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        ('\u{4E00}'..='\u{9FFF}').contains(&c)
            || ('\u{3400}'..='\u{4DBF}').contains(&c)
            || ('\u{3040}'..='\u{30FF}').contains(&c)
            || ('\u{AC00}'..='\u{D7AF}').contains(&c)
    })
}

pub fn has_latin(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_alphabetic())
}

pub fn eq_normalized(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_chinese_and_english_pt_titles_with_bilingual_and_version_tags() {
        let p1 = parse_media_name(
            "Interstellar.2014.IMAX.2160p.UHD.BluRay.REMUX.HEVC.TrueHD-WiKi.mkv",
        );
        assert_eq!(p1.display_title, "Interstellar");
        assert_eq!(p1.secondary_title, None);
        assert_eq!(p1.year, Some(2014));
        assert!(p1.version_tags.contains(&"IMAX".to_string()));
        assert!(p1.version_tags.contains(&"REMUX".to_string()));
        assert!(p1.version_tags.contains(&"WiKi".to_string()));

        let p2 = parse_media_name("[VCB-Studio] Frieren - 01 [Ma10p_1080p][x265_flac].mkv");
        assert_eq!(p2.display_title, "Frieren - 01");
        assert!(p2.version_tags.contains(&"VCB-Studio".to_string()));

        let p3 = parse_media_name(
            "[大明王朝1566].Da.Ming.Wang.Chao.2007.E28.1080p.WEB-DL.mp4",
        );
        assert_eq!(p3.display_title, "大明王朝1566 E28");
        assert_eq!(p3.secondary_title.as_deref(), Some("Da Ming Wang Chao E28"));
        assert_eq!(p3.year, Some(2007));
        assert!(p3.version_tags.contains(&"WEB-DL".to_string()));

        let p4 = parse_media_name("Friends.S01-S10.COMPLETE.2160p.UHD.BluRay.REMUX.HEVC");
        assert_eq!(p4.display_title, "Friends S01-S10");
        assert!(p4.version_tags.contains(&"Complete".to_string()));
        assert!(p4.version_tags.contains(&"REMUX".to_string()));
    }

    #[test]
    fn extracts_inline_bilingual_and_edition_variants() {
        let p1 = parse_media_name(
            "指环王1：护戒使者.The.Lord.of.the.Rings.2001.Extended.2160p.BluRay.REMUX-FRDS.mkv",
        );
        assert_eq!(p1.display_title, "指环王1：护戒使者");
        assert_eq!(p1.secondary_title.as_deref(), Some("The Lord of the Rings"));
        assert_eq!(p1.year, Some(2001));
        assert!(p1.version_tags.contains(&"Extended".to_string()));
        assert!(p1.version_tags.contains(&"REMUX".to_string()));
        assert!(p1.version_tags.contains(&"FRDS".to_string()));

        let p2 = parse_media_name(
            "流浪地球.The.Wandering.Earth.2019.Directors.Cut.国粤双语.2160p.WEB-DL.mkv",
        );
        assert_eq!(p2.display_title, "流浪地球");
        assert_eq!(p2.secondary_title.as_deref(), Some("The Wandering Earth"));
        assert!(p2.version_tags.contains(&"Director's Cut".to_string()));
        assert!(p2.version_tags.contains(&"国粤双语".to_string()));
        assert!(p2.version_tags.contains(&"WEB-DL".to_string()));
    }

    #[test]
    fn inherits_parent_folder_version_and_bilingual_context() {
        let p = parse_media_name_with_context(
            "00001.m2ts",
            "Movies/[星际穿越].Interstellar.2014.IMAX.UHD.BluRay.DIY@CHDBits",
        );
        assert_eq!(p.display_title, "星际穿越");
        assert_eq!(p.secondary_title.as_deref(), Some("Interstellar"));
        assert_eq!(p.year, Some(2014));
        assert!(p.version_tags.contains(&"IMAX".to_string()));
        assert!(p.version_tags.contains(&"DIY".to_string()));
        assert!(p.version_tags.contains(&"CHDBits".to_string()));
    }

    #[test]
    fn preserves_standalone_season_numbers_and_hdr_hybrid_hints() {
        let s1 = parse_media_name("示例剧集.ExampleShow.2009.S01.1080p.WEB-DL.H264.AAC-GroupA");
        let s2 = parse_media_name("示例剧集.ExampleShow.2010.S02.1080p.WEB-DL.H264.AAC-GroupA");
        assert_eq!(s1.display_title, "示例剧集 S01");
        assert_eq!(s1.secondary_title.as_deref(), Some("ExampleShow S01"));
        assert_eq!(s1.year, Some(2009));
        assert_eq!(s2.display_title, "示例剧集 S02");
        assert_eq!(s2.secondary_title.as_deref(), Some("ExampleShow S02"));
        assert_eq!(s2.year, Some(2010));

        assert_eq!(
            extract_hdr_hint("Show.S01.2160p.WEB-DL.DV.HDR.H265-Group").as_deref(),
            Some("DV + HDR")
        );
        assert_eq!(
            extract_hdr_hint("Show.S01.2160p.WEB-DL.DV.H265-Group").as_deref(),
            Some("Dolby Vision")
        );
    }
}
