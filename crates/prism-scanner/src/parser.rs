pub use prism_core::naming::parse_display_title;

pub fn parse_subtitle_lang_from_name(video_stem: &str, sub_file_name: &str) -> (Option<String>, Option<String>) {
    let sub_stem = sub_file_name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(sub_file_name);

    let suffix = sub_stem
        .strip_prefix(video_stem)
        .unwrap_or(sub_stem)
        .trim_start_matches(['.', '-', '_', ' ']);

    if suffix.is_empty() {
        return (None, None);
    }

    let lower = suffix.to_lowercase();
    let lang = if lower.contains("zh-hans") || lower.contains("chs") || lower.contains(".sc") || lower == "sc" || lower.contains("简体") {
        Some("zh-Hans".to_string())
    } else if lower.contains("zh-hant") || lower.contains("cht") || lower.contains(".tc") || lower == "tc" || lower.contains("繁体") {
        Some("zh-Hant".to_string())
    } else if lower.contains("zh") || lower.contains("chi") || lower.contains("中") {
        Some("zh".to_string())
    } else if lower.contains("jpn") || lower.contains("jap") || lower.contains("ja") || lower.contains("日") {
        Some("ja".to_string())
    } else if lower.contains("eng") || lower == "en" || lower.contains("英") {
        Some("en".to_string())
    } else {
        None
    };

    (lang, Some(suffix.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pt_and_anime_names_cleanly() {
        let (title, year) = parse_display_title("Interstellar.2014.2160p.UHD.BluRay.REMUX.HEVC.TrueHD.mkv");
        assert_eq!(title, "Interstellar");
        assert_eq!(year, Some(2014));

        let (title2, year2) = parse_display_title("[VCB-Studio] Frieren - 01 [Ma10p_1080p][x265_flac].mkv");
        assert_eq!(title2, "Frieren - 01");
        assert_eq!(year2, None);
    }
}
