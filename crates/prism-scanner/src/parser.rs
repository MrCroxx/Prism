use std::collections::HashSet;
use std::sync::OnceLock;

pub use prism_core::naming::parse_display_title;
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalSubtitleMatch {
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EpisodeKey {
    /// Explicit season + episode (e.g. `S01E05`, `1x05`)
    SeasonEpisode(u32, u32),
    /// Episode number without explicit season (e.g. `- 01`, `EP01`, `第01话`, `[01]`)
    Episode(u32),
    /// Special / OVA / SP / NCOP / NCED (never cross-matched with regular episodes)
    Special,
}

impl EpisodeKey {
    /// Returns true if two episode keys refer to the same regular episode.
    /// Specials never match via Tier-3 episode fallback (they must match by filename coverage).
    pub fn matches(self, other: Self) -> bool {
        match (self, other) {
            (EpisodeKey::SeasonEpisode(s1, e1), EpisodeKey::SeasonEpisode(s2, e2)) => {
                s1 == s2 && e1 == e2
            }
            (EpisodeKey::SeasonEpisode(_, e1), EpisodeKey::Episode(e2))
            | (EpisodeKey::Episode(e1), EpisodeKey::SeasonEpisode(_, e2))
            | (EpisodeKey::Episode(e1), EpisodeKey::Episode(e2)) => e1 == e2,
            _ => false,
        }
    }
}

fn is_same_ascii_class(a: char, b: char) -> bool {
    (a.is_ascii_digit() && b.is_ascii_digit())
        || (a.is_ascii_alphabetic() && b.is_ascii_alphabetic())
}

fn char_eq_ignore_case(a: char, b: char) -> bool {
    if a == b {
        return true;
    }
    a.to_lowercase().eq(b.to_lowercase())
}

fn is_separator_char(c: char) -> bool {
    matches!(
        c,
        '.' | '-'
            | '_'
            | ' '
            | '\u{3000}'
            | '·'
            | '・'
            | '－'
            | '—'
            | '–'
    )
}

/// Checks whether `sub_stem` covers `video_stem` (case-insensitive, Unicode NFC-normalized)
/// at valid character boundaries so e.g. `Episode 1` never falsely matches `Episode 10`
/// and `Her` never falsely matches `Hero`.
///
/// Returns `(prefix, suffix)` from the original NFC-normalized `sub_stem` around the match.
pub fn find_stem_coverage(video_stem: &str, sub_stem: &str) -> Option<(String, String)> {
    let vid_chars: Vec<char> = video_stem.nfc().collect();
    if vid_chars.is_empty() {
        return None;
    }
    let sub_chars: Vec<char> = sub_stem.nfc().collect();
    if sub_chars.len() < vid_chars.len() {
        return None;
    }

    let vid_len = vid_chars.len();
    let max_start = sub_chars.len() - vid_len;

    for start in 0..=max_start {
        let end = start + vid_len;

        // Check left boundary
        if start > 0 && is_same_ascii_class(sub_chars[start - 1], vid_chars[0]) {
            continue;
        }
        // Check right boundary
        if end < sub_chars.len() && is_same_ascii_class(vid_chars[vid_len - 1], sub_chars[end]) {
            continue;
        }

        let matched = (0..vid_len).all(|i| char_eq_ignore_case(sub_chars[start + i], vid_chars[i]));
        if matched {
            let prefix: String = sub_chars[..start].iter().collect();
            let suffix: String = sub_chars[end..].iter().collect();
            return Some((prefix, suffix));
        }
    }

    None
}

/// Normalizes separator runs (`.`, `_`, `-`, spaces, CJK ideographic space) into a single space,
/// returning `(normalized_chars, source_char_indices)` so matched spans can map back to exact
/// original substrings in `nfc_chars`.
fn normalize_separators_with_map(nfc_chars: &[char]) -> (Vec<char>, Vec<usize>) {
    let mut norm = Vec::with_capacity(nfc_chars.len());
    let mut map = Vec::with_capacity(nfc_chars.len());
    let mut prev_was_sep = true; // trims leading separators

    for (idx, &ch) in nfc_chars.iter().enumerate() {
        if is_separator_char(ch) {
            if !prev_was_sep {
                norm.push(' ');
                map.push(idx);
                prev_was_sep = true;
            }
        } else {
            norm.push(ch);
            map.push(idx);
            prev_was_sep = false;
        }
    }

    if norm.last() == Some(&' ') {
        norm.pop();
        map.pop();
    }

    (norm, map)
}

pub fn normalized_stem_len(stem: &str) -> usize {
    let chars: Vec<char> = stem.nfc().collect();
    normalize_separators_with_map(&chars).0.len()
}

/// Separator-normalized stem coverage check: treats `.`, `_`, `-`, and spaces as equivalent
/// separators (e.g. `My.Movie.2024` matches `My Movie 2024.chs` or `My_Movie-2024 [CHS]`),
/// while preserving character boundary checks.
pub fn find_normalized_stem_coverage(video_stem: &str, sub_stem: &str) -> Option<(String, String)> {
    let vid_nfc: Vec<char> = video_stem.nfc().collect();
    let (vid_norm, _) = normalize_separators_with_map(&vid_nfc);
    if vid_norm.is_empty() {
        return None;
    }

    let sub_nfc: Vec<char> = sub_stem.nfc().collect();
    let (sub_norm, sub_map) = normalize_separators_with_map(&sub_nfc);
    if sub_norm.len() < vid_norm.len() {
        return None;
    }

    let vid_len = vid_norm.len();
    let max_start = sub_norm.len() - vid_len;

    for start in 0..=max_start {
        let end = start + vid_len;

        if start > 0 && is_same_ascii_class(sub_norm[start - 1], vid_norm[0]) {
            continue;
        }
        if end < sub_norm.len() && is_same_ascii_class(vid_norm[vid_len - 1], sub_norm[end]) {
            continue;
        }

        let matched = (0..vid_len).all(|i| char_eq_ignore_case(sub_norm[start + i], vid_norm[i]));
        if matched {
            let orig_start = sub_map[start];
            let orig_end = sub_map[end - 1] + 1;
            let prefix: String = sub_nfc[..orig_start].iter().collect();
            let suffix: String = sub_nfc[orig_end..].iter().collect();
            return Some((prefix, suffix));
        }
    }

    None
}

fn build_match_from_parts(raw_prefix: &str, raw_suffix: &str) -> ExternalSubtitleMatch {
    let trim_chars: &[char] = &['.', '-', '_', ' ', '\u{3000}'];
    let prefix = raw_prefix.trim_matches(trim_chars);
    let suffix = raw_suffix.trim_matches(trim_chars);

    let extra = match (prefix.is_empty(), suffix.is_empty()) {
        (true, true) => String::new(),
        (false, true) => prefix.to_string(),
        (true, false) => suffix.to_string(),
        (false, false) => format!("{prefix} {suffix}"),
    };

    if extra.is_empty() {
        return ExternalSubtitleMatch {
            language: None,
            title: None,
            is_default: false,
            is_forced: false,
        };
    }

    let (language, is_default, is_forced) = parse_subtitle_tags(&extra);
    ExternalSubtitleMatch {
        language,
        title: Some(extra),
        is_default,
        is_forced,
    }
}

/// Tier 1: Direct NFC case-insensitive stem coverage match.
pub fn match_external_subtitle(video_stem: &str, sub_file_name: &str) -> Option<ExternalSubtitleMatch> {
    let sub_stem = sub_file_name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(sub_file_name);

    let (raw_prefix, raw_suffix) = find_stem_coverage(video_stem, sub_stem)?;
    Some(build_match_from_parts(&raw_prefix, &raw_suffix))
}

/// Tier 2: Separator-normalized NFC case-insensitive stem coverage match.
pub fn match_external_subtitle_normalized(
    video_stem: &str,
    sub_file_name: &str,
) -> Option<ExternalSubtitleMatch> {
    let sub_stem = sub_file_name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(sub_file_name);

    let (raw_prefix, raw_suffix) = find_normalized_stem_coverage(video_stem, sub_stem)?;
    Some(build_match_from_parts(&raw_prefix, &raw_suffix))
}

/// Builds subtitle metadata directly from a subtitle filename (used when matched via
/// episode-number fallback, single-video folder fallback, or nested `Subs/<video>/` folder).
pub fn subtitle_meta_from_filename(sub_file_name: &str) -> ExternalSubtitleMatch {
    let sub_stem = sub_file_name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(sub_file_name);
    let (language, is_default, is_forced) = parse_subtitle_tags(sub_stem);
    ExternalSubtitleMatch {
        language,
        title: if sub_stem.is_empty() {
            None
        } else {
            Some(sub_stem.to_string())
        },
        is_default,
        is_forced,
    }
}

/// Extracts an episode identifier from a video or subtitle stem for Tier-3 multi-episode
/// fallback matching (e.g. different anime fansub groups or shorter subtitle names).
pub fn extract_episode_key(stem: &str) -> Option<EpisodeKey> {
    static SPECIAL_RE: OnceLock<Regex> = OnceLock::new();
    static SXXEXX_RE: OnceLock<Regex> = OnceLock::new();
    static NXNN_RE: OnceLock<Regex> = OnceLock::new();
    static CJK_EP_RE: OnceLock<Regex> = OnceLock::new();
    static EP_WORD_RE: OnceLock<Regex> = OnceLock::new();
    static DASH_EP_RE: OnceLock<Regex> = OnceLock::new();
    static BRACKET_EP_RE: OnceLock<Regex> = OnceLock::new();
    static BARE_NUM_RE: OnceLock<Regex> = OnceLock::new();
    static TECH_STRIP_RE: OnceLock<Regex> = OnceLock::new();

    let nfc: String = stem.nfc().collect();

    // 1. Explicit season+episode: S01E05 / S1.E05 / S02_E12
    let sxxexx = SXXEXX_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s._\-\[\(])s(\d{1,2})[\s._\-]?e(\d{1,4})(?:v\d)?(?:$|[\s._\-\]\)])")
            .unwrap()
    });
    if let Some(caps) = sxxexx.captures(&nfc) {
        if let (Ok(s), Ok(e)) = (caps[1].parse::<u32>(), caps[2].parse::<u32>()) {
            if s == 0 {
                return Some(EpisodeKey::Special);
            }
            return Some(EpisodeKey::SeasonEpisode(s, e));
        }
    }

    // 2. Detect Special/OVA/NCOP/NCED/PV/CM/Menu so they never collide with regular episodes
    let special_re = SPECIAL_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:^|[\s._\-\[\(])(?:ova|oad|ncop|nced|pv|cm|menu|bonus|trailer|special|sp\d*|ex\d*)(?:$|[\s._\-\]\)])",
        )
        .unwrap()
    });
    if special_re.is_match(&nfc) {
        return Some(EpisodeKey::Special);
    }

    // 3. Explicit 1x05 / 02x12 (excluding resolutions like 1920x1080)
    let nxnn = NXNN_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s._\-\[\(])(\d{1,2})x(\d{1,3})(?:$|[\s._\-\]\)])").unwrap()
    });
    if let Some(caps) = nxnn.captures(&nfc) {
        if let (Ok(s), Ok(e)) = (caps[1].parse::<u32>(), caps[2].parse::<u32>()) {
            if (1..=30).contains(&s) && e > 0 {
                return Some(EpisodeKey::SeasonEpisode(s, e));
            }
        }
    }

    // 4. Explicit Chinese/Japanese episode marker: 第01话 / 第12集 / 第3回
    let cjk_ep = CJK_EP_RE.get_or_init(|| Regex::new(r"第\s*0*(\d{1,4})\s*[话話集回]").unwrap());
    if let Some(caps) = cjk_ep.captures(&nfc) {
        if let Ok(e) = caps[1].parse::<u32>() {
            return Some(EpisodeKey::Episode(e));
        }
    }

    // 5. Explicit EP01 / Episode 12 / Ep.05
    let ep_word = EP_WORD_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[\s._\-\[\(])(?:ep|episode)[\s._\-]?0*(\d{1,4})(?:v\d)?(?:$|[\s._\-\]\)])")
            .unwrap()
    });
    if let Some(caps) = ep_word.captures(&nfc) {
        if let Ok(e) = caps[1].parse::<u32>() {
            return Some(EpisodeKey::Episode(e));
        }
    }

    // 6. Bare numeric subtitle stems: `01`, `01.chs`, `12 [JPSC]`, `1`
    // Avoid Rarbg track-index patterns like `2_Chinese` / `12_English` (digits + `_` + word).
    let bare_num = BARE_NUM_RE.get_or_init(|| {
        Regex::new(r"^0*(\d{1,3})(?:v\d)?(?:$|([\s.\-\[\(]).*)").unwrap()
    });
    if let Some(caps) = bare_num.captures(nfc.trim()) {
        let digits_str = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let has_trailing = caps.get(2).is_some();
        let raw_prefix = nfc.trim().split(|c: char| !c.is_ascii_digit()).next().unwrap_or("");
        // Accept exact numeric stem (`1`, `01`) or 2-3 digit zero-padded/multi-digit prefix (`01.chs`, `12 [CHS]`)
        if (!has_trailing || raw_prefix.len() >= 2) && !digits_str.is_empty() {
            if let Ok(e) = digits_str.parse::<u32>() {
                if (1..=999).contains(&e) {
                    return Some(EpisodeKey::Episode(e));
                }
            }
        }
    }

    // Strip common tech tokens before checking anime dash/bracket episode numbers
    let tech_strip = TECH_STRIP_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:2160p|1080p|720p|480p|4k|uhd|hdr10\+?|hdr|dv|dovi|10bit|8bit|hi10p|ma10p|x264|x265|h\.?264|h\.?265|hevc|avc|av1|flac|aac|ddp\d\.\d|ac3|dts|truehd|atmos|webrip|web-dl|bdrip|bluray|remux)\b",
        )
        .unwrap()
    });
    let cleaned = tech_strip.replace_all(&nfc, " ");

    // 7. Anime dash episode: `Frieren - 01 [1080p]`, `Title - 12v2 (CHS)`
    let dash_ep = DASH_EP_RE.get_or_init(|| {
        Regex::new(r"(?:^|[\s\-\._])-\s*0*(\d{1,3})(?:v\d)?(?:$|[\s._\-\[\(\)\]】])").unwrap()
    });
    if let Some(caps) = dash_ep.captures(&cleaned) {
        if let Ok(e) = caps[1].parse::<u32>() {
            if (1..=999).contains(&e) {
                return Some(EpisodeKey::Episode(e));
            }
        }
    }

    // 8. Anime bracketed episode: `[Group][Title][01][1080p]` or `【01】`
    let bracket_ep = BRACKET_EP_RE.get_or_init(|| {
        Regex::new(r"[\[\(【]\s*0*(\d{1,3})(?:v\d)?\s*[\]\)】]").unwrap()
    });
    if let Some(caps) = bracket_ep.captures(&cleaned) {
        if let Ok(e) = caps[1].parse::<u32>() {
            if (1..=999).contains(&e) {
                return Some(EpisodeKey::Episode(e));
            }
        }
    }

    None
}

/// Extracts normalized title/content tokens (excluding common tech/language noise)
/// to disambiguate when multiple distinct shows share the same episode number in one folder.
pub fn extract_title_tokens(stem: &str) -> HashSet<String> {
    const STOP_WORDS: &[&str] = &[
        "1080p", "2160p", "720p", "480p", "4k", "uhd", "hdr", "hdr10", "dv", "dovi", "sdr",
        "10bit", "8bit", "ma10p", "hi10p", "x264", "x265", "h264", "h265", "hevc", "avc", "av1",
        "flac", "aac", "ac3", "dts", "ddp", "truehd", "atmos", "opus", "bdrip", "webrip", "web",
        "dl", "bluray", "remux", "mkv", "mp4", "ass", "ssa", "srt", "vtt", "sup", "chs", "cht",
        "sc", "tc", "zh", "chi", "hans", "hant", "cn", "tw", "hk", "jp", "jpn", "ja", "en", "eng",
        "ko", "kor", "jpsc", "scjp", "jptc", "tcjp", "chsjp", "chtjp", "default", "forced", "sdh",
        "v2", "v3", "the", "and", "of", "in", "to", "a",
    ];

    let nfc: String = stem.nfc().collect();
    let lower = nfc.to_lowercase();
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .filter(|t| {
            // Skip pure numbers and SxxExx tokens
            if t.chars().all(|c| c.is_ascii_digit()) {
                return false;
            }
            if STOP_WORDS.contains(t) {
                return false;
            }
            // Keep CJK tokens of len >= 1 char and Latin tokens of len >= 2 chars
            !t.is_ascii() || t.len() >= 2
        })
        .map(str::to_string)
        .collect()
}

pub fn parse_subtitle_lang_from_name(
    video_stem: &str,
    sub_file_name: &str,
) -> (Option<String>, Option<String>) {
    match match_external_subtitle(video_stem, sub_file_name) {
        Some(m) => (m.language, m.title),
        None => {
            let sub_stem = sub_file_name
                .rsplit_once('.')
                .map(|(s, _)| s)
                .unwrap_or(sub_file_name);
            let (lang, _, _) = parse_subtitle_tags(sub_stem);
            (lang, Some(sub_stem.to_string()))
        }
    }
}

pub fn parse_subtitle_tags(descriptor: &str) -> (Option<String>, bool, bool) {
    let lower = descriptor.to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| {
            matches!(
                c,
                '.' | '-'
                    | '_'
                    | ' '
                    | '['
                    | ']'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '&'
                    | '+'
                    | '/'
                    | '【'
                    | '】'
                    | '（'
                    | '）'
                    | '、'
                    | ','
            )
        })
        .filter(|t| !t.is_empty())
        .collect();

    let has_token = |candidates: &[&str]| tokens.iter().any(|t| candidates.contains(t));

    let is_default = has_token(&["default", "def"]) || descriptor.contains("默认");
    let is_forced = has_token(&["forced", "force"]) || descriptor.contains("强制");

    let is_zh_hans = lower.contains("zh-hans")
        || lower.contains("zh_hans")
        || lower.contains("zh-cn")
        || lower.contains("zh_cn")
        || lower.contains("zh-sg")
        || lower.contains("zh_sg")
        || has_token(&[
            "chs", "sc", "gb", "hans", "jpsc", "scjp", "chsjp", "chsjpn", "chseng", "engchs",
            "scchs", "gbk",
        ])
        || descriptor.contains("简体")
        || descriptor.contains("简中")
        || descriptor.contains("简日")
        || descriptor.contains("简英")
        || descriptor.contains("简繁")
        || descriptor.contains("簡體");

    let is_zh_hant = lower.contains("zh-hant")
        || lower.contains("zh_hant")
        || lower.contains("zh-tw")
        || lower.contains("zh_tw")
        || lower.contains("zh-hk")
        || lower.contains("zh_hk")
        || has_token(&[
            "cht", "tc", "big5", "hant", "jptc", "tcjp", "chtjp", "chtjpn", "chteng", "engcht",
            "tccht",
        ])
        || descriptor.contains("繁体")
        || descriptor.contains("繁體")
        || descriptor.contains("繁中")
        || descriptor.contains("繁日")
        || descriptor.contains("繁英")
        || descriptor.contains("正体")
        || descriptor.contains("正體");

    let is_zh = has_token(&["zh", "chi", "zho", "cmn", "cn", "zhcn", "chinese"])
        || descriptor.contains('中')
        || descriptor.contains("双语")
        || descriptor.contains("雙語");

    let is_ja = has_token(&["jp", "jpn", "jap", "ja", "japanese"])
        || descriptor.contains("日语")
        || descriptor.contains("日語")
        || descriptor.contains("日文")
        || descriptor.contains("日字");

    let is_en = has_token(&["en", "eng", "english"])
        || descriptor.contains("英语")
        || descriptor.contains("英語")
        || descriptor.contains("英文")
        || descriptor.contains("英字");

    let is_ko = has_token(&["ko", "kor", "kr", "korean"])
        || descriptor.contains("韩语")
        || descriptor.contains("韓語")
        || descriptor.contains("韩文")
        || descriptor.contains("韓文");

    let language = if is_zh_hans {
        Some("zh-Hans".to_string())
    } else if is_zh_hant {
        Some("zh-Hant".to_string())
    } else if is_zh {
        Some("zh".to_string())
    } else if is_ja {
        Some("ja".to_string())
    } else if is_en {
        Some("en".to_string())
    } else if is_ko {
        Some("ko".to_string())
    } else {
        None
    };

    (language, is_default, is_forced)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VobSubIdxTrack {
    pub index: i32,
    pub language: Option<String>,
    pub title: Option<String>,
}

/// Parses track headers (`id: <lang>, index: <N>` and optional `alt: <label>`) from a VobSub `.idx` file.
pub fn parse_vobsub_idx_tracks(idx_content: &str) -> Vec<VobSubIdxTrack> {
    let mut tracks: Vec<VobSubIdxTrack> = Vec::new();
    let mut seen_indices = HashSet::new();

    for raw_line in idx_content.lines() {
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }

        // Track title comment/directive: `alt: Chinese Simplified` or `# alt: ...`
        let alt_rest = line
            .strip_prefix("alt:")
            .or_else(|| line.strip_prefix("# alt:"))
            .or_else(|| line.strip_prefix("ALT:"));
        if let Some(alt_val) = alt_rest {
            let trimmed = alt_val.trim();
            if !trimmed.is_empty() {
                if let Some(last) = tracks.last_mut() {
                    if last.title.is_none() {
                        last.title = Some(trimmed.to_string());
                    }
                }
            }
            continue;
        }

        // Track declaration: `id: zh, index: 1`
        let Some(rest) = line
            .strip_prefix("id:")
            .or_else(|| line.strip_prefix("ID:"))
        else {
            continue;
        };

        let mut lang_raw: Option<&str> = None;
        let mut idx_val: Option<i32> = None;
        for part in rest.split(',') {
            let p = part.trim();
            if let Some(idx_str) = p
                .strip_prefix("index:")
                .or_else(|| p.strip_prefix("INDEX:"))
            {
                idx_val = idx_str.trim().parse::<i32>().ok();
            } else if lang_raw.is_none() && !p.is_empty() {
                lang_raw = Some(p);
            }
        }

        let index = idx_val.unwrap_or(tracks.len() as i32);
        if !seen_indices.insert(index) {
            continue;
        }

        let language = lang_raw
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "--" && !s.eq_ignore_ascii_case("und"))
            .map(|code| {
                let (normalized, _, _) = parse_subtitle_tags(code);
                normalized.unwrap_or_else(|| code.to_lowercase())
            });

        tracks.push(VobSubIdxTrack {
            index,
            language,
            title: None,
        });
    }

    if tracks.is_empty() {
        tracks.push(VobSubIdxTrack {
            index: 0,
            language: None,
            title: None,
        });
    }

    tracks
}

/// Checks if a byte prefix looks like an MPEG-PS binary VobSub `.sub` file (rather than text MicroDVD/SubViewer).
pub fn looks_like_binary_sub(header: &[u8]) -> bool {
    if header.len() >= 4
        && header[0] == 0x00
        && header[1] == 0x00
        && header[2] == 0x01
        && (header[3] == 0xBA || header[3] == 0xBD)
    {
        return true;
    }
    // Check for non-UTF16 control/NUL binary bytes
    if header.len() >= 2 && ((header[0] == 0xFF && header[1] == 0xFE) || (header[0] == 0xFE && header[1] == 0xFF)) {
        return false; // UTF-16 BOM text file
    }
    let sample = &header[..header.len().min(256)];
    let nul_count = sample.iter().filter(|&&b| b == 0).count();
    if nul_count > 0 {
        // Distinguish BOM-less UTF-16 (alternating NULs) from random binary
        let pairs = sample.len() / 2;
        if pairs >= 2 {
            let even_nuls = (0..pairs).filter(|&i| sample[i * 2] == 0).count();
            let odd_nuls = (0..pairs).filter(|&i| sample[i * 2 + 1] == 0).count();
            let looks_utf16 =
                (odd_nuls * 4 > pairs && even_nuls * 20 < pairs)
                || (even_nuls * 4 > pairs && odd_nuls * 20 < pairs);
            if !looks_utf16 {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pt_and_anime_names_cleanly() {
        let (title, year) =
            parse_display_title("Interstellar.2014.2160p.UHD.BluRay.REMUX.HEVC.TrueHD.mkv");
        assert_eq!(title, "Interstellar");
        assert_eq!(year, Some(2014));

        let (title2, year2) =
            parse_display_title("[VCB-Studio] Frieren - 01 [Ma10p_1080p][x265_flac].mkv");
        assert_eq!(title2, "Frieren - 01");
        assert_eq!(year2, None);
    }

    #[test]
    fn matches_exact_suffix_prefix_and_case_insensitive() {
        let m1 = match_external_subtitle("Movie.2024", "Movie.2024.srt").unwrap();
        assert_eq!(m1.language, None);
        assert_eq!(m1.title, None);

        let m2 = match_external_subtitle("Movie.2024", "movie.2024.zh-Hans.default.ass").unwrap();
        assert_eq!(m2.language.as_deref(), Some("zh-Hans"));
        assert_eq!(m2.title.as_deref(), Some("zh-Hans.default"));
        assert!(m2.is_default);
        assert!(!m2.is_forced);

        let m3 = match_external_subtitle("Frieren - 01", "[Nekomoe] Frieren - 01 [JPSC].ass")
            .unwrap();
        assert_eq!(m3.language.as_deref(), Some("zh-Hans"));
        assert_eq!(m3.title.as_deref(), Some("[Nekomoe] [JPSC]"));

        let m4 = match_external_subtitle("Episode 01", "Episode 01简体.ass").unwrap();
        assert_eq!(m4.language.as_deref(), Some("zh-Hans"));

        let m5 = match_external_subtitle("Movie.2024", "Movie.2024.eng.forced.srt").unwrap();
        assert_eq!(m5.language.as_deref(), Some("en"));
        assert!(m5.is_forced);
    }

    #[test]
    fn matches_normalized_separators_with_boundary_safety() {
        let m = match_external_subtitle_normalized(
            "My.Movie.2024",
            "My Movie 2024 [CHS].ass",
        )
        .unwrap();
        assert_eq!(m.language.as_deref(), Some("zh-Hans"));
        assert_eq!(m.title.as_deref(), Some("[CHS]"));

        let m2 = match_external_subtitle_normalized(
            "My_Movie-2024",
            "My.Movie.2024.zh.srt",
        )
        .unwrap();
        assert_eq!(m2.language.as_deref(), Some("zh"));
        assert_eq!(m2.title.as_deref(), Some("zh"));

        assert!(match_external_subtitle_normalized("Episode.1", "Episode 10.srt").is_none());
    }

    #[test]
    fn extracts_episode_keys_accurately() {
        assert_eq!(
            extract_episode_key("Breaking.Bad.S01E05.1080p.BluRay"),
            Some(EpisodeKey::SeasonEpisode(1, 5))
        );
        assert_eq!(
            extract_episode_key("Show.1x05.chs"),
            Some(EpisodeKey::SeasonEpisode(1, 5))
        );
        assert_eq!(
            extract_episode_key("[VCB-Studio] Frieren - 01 [Ma10p_1080p][x265_flac]"),
            Some(EpisodeKey::Episode(1))
        );
        assert_eq!(
            extract_episode_key("[Nekomoe kissaten][Frieren][01][1080p][JPSC]"),
            Some(EpisodeKey::Episode(1))
        );
        assert_eq!(
            extract_episode_key("葬送的芙莉莲 第01话 简日双语"),
            Some(EpisodeKey::Episode(1))
        );
        assert_eq!(extract_episode_key("01.chs"), Some(EpisodeKey::Episode(1)));
        assert_eq!(extract_episode_key("EP12.zh"), Some(EpisodeKey::Episode(12)));
        assert_eq!(
            extract_episode_key("[VCB-Studio] Frieren [NCOP 01][1080p]"),
            Some(EpisodeKey::Special)
        );
        assert_eq!(
            extract_episode_key("Frieren - 01 [SP]"),
            Some(EpisodeKey::Special)
        );
        // Rarbg track index `2_Chinese` must NOT be parsed as Episode 2
        assert_eq!(extract_episode_key("2_Chinese"), None);
        // Plain movie with year must NOT be parsed as an episode
        assert_eq!(extract_episode_key("Interstellar.2014.2160p.REMUX"), None);
    }

    #[test]
    fn blocks_false_positive_boundaries() {
        assert!(match_external_subtitle("Episode 1", "Episode 10.ass").is_none());
        assert!(match_external_subtitle("1", "21.srt").is_none());
        assert!(match_external_subtitle("1", "10.srt").is_none());
        assert!(match_external_subtitle("Her", "Hero.srt").is_none());
        assert!(match_external_subtitle("Up", "SuperUp.srt").is_none());
        assert!(match_external_subtitle("01", "01.chs.ass").is_some());
        assert!(match_external_subtitle("01", "01chs.ass").is_some());
        assert!(match_external_subtitle("1", "[Sub] 1.srt").is_some());
    }

    #[test]
    fn matches_unicode_nfd_and_nfc() {
        // NFC "が" (\u{304C}) vs NFD "か\u{3099}"
        let nfc_video = "映画が大好き - 01";
        let nfd_sub = "映画か\u{3099}大好き - 01.chs.ass";
        let m = match_external_subtitle(nfc_video, nfd_sub).unwrap();
        assert_eq!(m.language.as_deref(), Some("zh-Hans"));
    }
}
