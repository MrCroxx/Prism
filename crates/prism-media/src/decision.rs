use prism_core::models::MediaItemDetail;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::hw::{HardwareProfile, HwBackend};

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ClientCapabilities {
    #[serde(default)]
    pub is_safari: bool,
    #[serde(default)]
    pub supports_hevc: bool,
    #[serde(default)]
    pub supports_av1: bool,
    #[serde(default)]
    pub supports_hdr10: bool,
    #[serde(default)]
    pub supports_opus: bool,
    #[serde(default)]
    pub max_bitrate_bps: Option<i64>,
    #[serde(default)]
    pub max_height: Option<i32>,
    #[serde(default)]
    pub audio_stream_index: Option<i32>,
    #[serde(default)]
    pub start_time_secs: Option<f64>,
    #[serde(default)]
    pub force_transcode: bool,
    #[serde(default)]
    pub burn_sub_id: Option<String>,
    #[serde(default)]
    pub burn_sub_offset_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlayMethod {
    DirectPlay,
    DirectStream,
    Transcode,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PlaybackDecision {
    pub play_method: PlayMethod,
    pub video_copy: bool,
    pub audio_copy: bool,
    pub target_video_codec: String,
    pub target_audio_codec: String,
    pub target_height: Option<i32>,
    pub target_bitrate_bps: Option<i64>,
    pub hdr_tonemap: bool,
    pub hw_backend: HwBackend,
    pub selected_audio_stream: Option<i32>,
    #[serde(default)]
    pub user_quality_capped: bool,
    #[serde(default)]
    pub effective_output_height: Option<i32>,
    #[serde(default)]
    pub source_color_transfer: Option<String>,
    pub reasons: Vec<String>,
}

/// Three-tier playback decision engine:
/// 1. Direct Play (zero server CPU)
/// 2. Direct Stream / Remux (lossless video copy with `-tag:v hvc1` for Safari + audio-only transcode for TrueHD/DTS-HD MA)
/// 3. Hardware Transcode (NVENC / VA-API / VideoToolbox / auto-tuned CPU + HDR->SDR tone mapping)
pub fn decide_playback(
    detail: &MediaItemDetail,
    caps: &ClientCapabilities,
    hw: &HardwareProfile,
) -> PlaybackDecision {
    let summary = &detail.summary;
    let video_codec = summary
        .video_codec
        .as_deref()
        .unwrap_or("h264")
        .to_lowercase();
    let container = summary
        .container
        .as_deref()
        .unwrap_or("matroska")
        .to_lowercase();

    let audio_streams: Vec<_> = detail
        .streams
        .iter()
        .filter(|s| s.codec_type == "audio")
        .collect();

    let selected_audio = caps
        .audio_stream_index
        .and_then(|idx| audio_streams.iter().find(|s| s.index == idx).copied())
        .or_else(|| audio_streams.iter().find(|s| s.is_default).copied())
        .or_else(|| audio_streams.first().copied());

    let audio_codec = selected_audio
        .map(|a| a.codec_name.to_lowercase())
        .unwrap_or_else(|| "aac".to_string());
    let audio_channels = selected_audio.and_then(|a| a.channels).unwrap_or(2);
    let switching_non_default_audio = caps.audio_stream_index.is_some()
        && audio_streams.len() > 1
        && selected_audio.map(|a| !a.is_default).unwrap_or(false);

    let mut reasons = Vec::new();

    // Check container native Direct Play compatibility
    let container_direct_ok = if caps.is_safari {
        matches!(container.as_str(), "mov" | "mp4" | "m4v")
    } else {
        matches!(container.as_str(), "mov" | "mp4" | "m4v" | "webm")
    };
    if !container_direct_ok {
        reasons.push(format!("Container '{container}' requires fMP4/HLS remux"));
    }

    // Inspect primary video stream pixel format / profile (10-bit H.264 High 10 and 4:2:2/4:4:4
    // chroma subsampling cannot be hardware-decoded by mobile Safari / Chrome browsers).
    let primary_video = detail
        .streams
        .iter()
        .find(|s| s.codec_type == "video" && s.codec_name != "mjpeg" && s.codec_name != "png");
    let video_pix_fmt = primary_video
        .and_then(|s| s.pix_fmt.as_deref())
        .unwrap_or("")
        .to_lowercase();
    let video_profile = primary_video
        .and_then(|s| s.profile.as_deref())
        .unwrap_or("")
        .to_lowercase();

    let is_high_chroma = video_pix_fmt.contains("422")
        || video_pix_fmt.contains("444")
        || video_profile.contains("4:2:2")
        || video_profile.contains("4:4:4");
    let is_h264_high_bitdepth = video_codec == "h264"
        && (video_pix_fmt.contains("10")
            || video_pix_fmt.contains("12")
            || video_profile.contains("high 10")
            || video_profile.contains("10"));

    // Check video codec support
    let video_codec_ok = if is_high_chroma || is_h264_high_bitdepth {
        false
    } else {
        match video_codec.as_str() {
            "h264" => true,
            "hevc" | "h265" => caps.supports_hevc,
            "av1" => caps.supports_av1,
            "vp9" => !caps.is_safari,
            _ => false,
        }
    };
    if !video_codec_ok {
        if is_h264_high_bitdepth {
            reasons.push(format!(
                "H.264 10-bit ({video_pix_fmt}) requires 8-bit transcode for browser compatibility"
            ));
        } else if is_high_chroma {
            reasons.push(format!(
                "Chroma format ({video_pix_fmt}) requires 4:2:0 transcode for hardware decode"
            ));
        } else {
            reasons.push(format!("Client does not natively decode '{video_codec}'"));
        }
    }

    // Check HDR compatibility
    let video_color_transfer = primary_video
        .and_then(|s| s.color_transfer.as_deref())
        .map(|s| s.to_lowercase());
    let is_hdr = summary.hdr_format.is_some();
    let is_dovi = summary
        .hdr_format
        .as_deref()
        .map(|h| h.contains("Dolby"))
        .unwrap_or(false);
    // Dolby Vision Profile 8.1 carries a standard HDR10 (smpte2084) base layer that HDR-capable
    // Chromium/Edge displays can render natively via Direct Stream; only non-HDR10 DoVi (e.g.
    // Profile 5 IPTPQc2) requires Safari or server-side tone mapping.
    let dovi_has_hdr10_base = video_color_transfer.as_deref() == Some("smpte2084");
    let hdr_tonemap =
        is_hdr && (!caps.supports_hdr10 || (is_dovi && !caps.is_safari && !dovi_has_hdr10_base));
    if hdr_tonemap {
        reasons.push(format!(
            "HDR ({}) -> SDR tone-mapping enabled for client display",
            summary.hdr_format.as_deref().unwrap_or("HDR")
        ));
    }

    // Check bitrate / resolution cap.
    // Use equivalent 16:9 height so ultrawide 2.39:1 cinema rips (e.g. 3840x1600 -> 2160,
    // 1920x800 -> 1080) are classified in their true resolution tier rather than downgraded.
    let source_width = summary.width.unwrap_or(1920);
    let source_height = summary.height.unwrap_or(1080);
    let equiv_16_9_height = (source_width * 9 + 8) / 16;
    let effective_source_height = source_height.max(equiv_16_9_height);
    let source_bitrate = detail.bitrate.unwrap_or(0);
    let height_exceeded = caps.max_height.map(|mh| source_height > mh).unwrap_or(false);
    let bitrate_exceeded = caps
        .max_bitrate_bps
        .map(|mb| source_bitrate > 0 && source_bitrate > mb)
        .unwrap_or(false);
    let user_quality_capped = caps.max_height.is_some() || caps.max_bitrate_bps.is_some();

    if height_exceeded || bitrate_exceeded {
        reasons.push("User selected quality cap".to_string());
    }

    // Check audio compatibility (Blu-ray TrueHD / DTS-HD MA / PCM / FLAC need AAC transcode)
    let audio_codec_ok = match audio_codec.as_str() {
        "aac" | "mp3" => audio_channels <= 2 || caps.is_safari,
        "ac3" | "eac3" => caps.is_safari,
        "opus" => caps.supports_opus && !caps.is_safari,
        _ => false,
    };
    if !audio_codec_ok {
        reasons.push(format!(
            "Audio '{audio_codec}' ({audio_channels}ch) transcoded to AAC"
        ));
    }

    if switching_non_default_audio {
        reasons.push("Selected alternate audio track".to_string());
    }

    let has_burn_sub = caps
        .burn_sub_id
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if has_burn_sub {
        reasons.push("Subtitle burn-in enabled for system fullscreen".to_string());
    }

    let video_needs_transcode = caps.force_transcode
        || has_burn_sub
        || !video_codec_ok
        || hdr_tonemap
        || height_exceeded
        || bitrate_exceeded;

    // Tier 1: Direct Play (only when not seeking via HLS session and container+video+audio+track all match)
    if !video_needs_transcode
        && container_direct_ok
        && audio_codec_ok
        && !switching_non_default_audio
        && !summary.is_bluray
    {
        return PlaybackDecision {
            play_method: PlayMethod::DirectPlay,
            video_copy: true,
            audio_copy: true,
            target_video_codec: video_codec,
            target_audio_codec: audio_codec,
            target_height: None,
            target_bitrate_bps: None,
            hdr_tonemap: false,
            hw_backend: hw.active_backend,
            selected_audio_stream: selected_audio.map(|a| a.index),
            user_quality_capped: false,
            effective_output_height: Some(effective_source_height),
            source_color_transfer: video_color_transfer,
            reasons: vec!["Direct Play (original file, zero transcode)".to_string()],
        };
    }

    // Tier 2: Direct Stream / Remux (lossless video copy + optional audio transcode)
    // Crucial for 4K Blu-ray HEVC + TrueHD on Safari -> video copied with `-tag:v hvc1`, zero video encode!
    if !video_needs_transcode {
        return PlaybackDecision {
            play_method: PlayMethod::DirectStream,
            video_copy: true,
            audio_copy: audio_codec_ok && audio_codec == "aac",
            target_video_codec: video_codec,
            target_audio_codec: if audio_codec_ok && audio_codec == "aac" {
                audio_codec
            } else {
                "aac".to_string()
            },
            target_height: None,
            target_bitrate_bps: None,
            hdr_tonemap: false,
            hw_backend: hw.active_backend,
            selected_audio_stream: selected_audio.map(|a| a.index),
            user_quality_capped: false,
            effective_output_height: Some(effective_source_height),
            source_color_transfer: video_color_transfer,
            reasons,
        };
    }

    // Tier 3: Hardware (or auto-tuned CPU) Transcode
    let active_cap = hw
        .backends
        .iter()
        .find(|b| b.backend == hw.active_backend);
    // CPU transcode always uses libx264 for real-time speed; only HW backends encode HEVC live.
    let can_encode_hevc = hw.active_backend != HwBackend::Cpu
        && active_cap.map(|b| b.hevc_encode).unwrap_or(false);

    let target_height = caps
        .max_height
        .filter(|&mh| source_height > mh)
        .map(|mh| mh.min(source_height));
    let effective_output_height = match target_height {
        Some(th) => {
            let scale_ratio = (th as f64 / source_height.max(1) as f64).min(1.0);
            ((effective_source_height as f64) * scale_ratio).round() as i32
        }
        None => effective_source_height,
    };

    // Prefer HEVC for Safari/4K when HW supports it; otherwise H.264 for universal fast decode
    let target_video_codec = if caps.supports_hevc
        && can_encode_hevc
        && !hdr_tonemap
        && effective_output_height >= 1400
    {
        "hevc".to_string()
    } else {
        "h264".to_string()
    };

    // "原画" (Original / auto, i.e. no user height or bitrate cap): leave target_bitrate_bps as
    // `None` so encoders run pure unconstrained CRF/CQ without artificial VBV bitrate caps.
    // Explicit quality tiers carry their own max_bitrate_bps ceiling (or fallback tier cap if only
    // max_height was specified).
    let target_bitrate_bps = if !user_quality_capped {
        None
    } else {
        caps.max_bitrate_bps.or_else(|| {
            Some(if effective_output_height >= 2100 {
                60_000_000
            } else if effective_output_height >= 1400 {
                35_000_000
            } else if effective_output_height >= 1040 {
                20_000_000
            } else if effective_output_height >= 700 {
                8_000_000
            } else {
                3_000_000
            })
        })
    };

    PlaybackDecision {
        play_method: PlayMethod::Transcode,
        video_copy: false,
        audio_copy: false,
        target_video_codec,
        target_audio_codec: "aac".to_string(),
        target_height,
        target_bitrate_bps,
        hdr_tonemap,
        hw_backend: hw.active_backend,
        selected_audio_stream: selected_audio.map(|a| a.index),
        user_quality_capped,
        effective_output_height: Some(effective_output_height),
        source_color_transfer: video_color_transfer,
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prism_core::models::{MediaItemSummary, MediaStreamInfo, MetaStatus};

    fn sample_hw() -> HardwareProfile {
        HardwareProfile {
            ffmpeg_version: "test".to_string(),
            cpu_threads: 4,
            requested_mode: "cpu".to_string(),
            active_backend: HwBackend::Cpu,
            active_device: None,
            backends: vec![],
        }
    }

    fn sample_detail(video_codec: &str, pix_fmt: Option<&str>, profile: Option<&str>) -> MediaItemDetail {
        MediaItemDetail {
            summary: MediaItemSummary {
                id: "item-1".to_string(),
                library_id: "lib-1".to_string(),
                library_name: Some("Anime".to_string()),
                rel_path: "ep1.mkv".to_string(),
                dir_path: "".to_string(),
                file_name: "ep1.mkv".to_string(),
                is_bluray: false,
                file_size: 1_000_000,
                duration_ms: Some(1_440_000),
                width: Some(1920),
                height: Some(1080),
                video_codec: Some(video_codec.to_string()),
                audio_codec: Some("aac".to_string()),
                hdr_format: None,
                container: Some("matroska".to_string()),
                meta_status: MetaStatus::Unmatched,
                display_title: "Episode 1".to_string(),
                original_title: None,
                custom_title: None,
                custom_original_title: None,
                version_note: None,
                version_tags: vec![],
                year: None,
                has_thumb: false,
                has_poster: false,
                progress: None,
            },
            bitrate: Some(5_000_000),
            overview: None,
            has_backdrop: false,
            streams: vec![
                MediaStreamInfo {
                    index: 0,
                    codec_type: "video".to_string(),
                    codec_name: video_codec.to_string(),
                    profile: profile.map(String::from),
                    language: None,
                    title: None,
                    width: Some(1920),
                    height: Some(1080),
                    channels: None,
                    channel_layout: None,
                    bit_rate: None,
                    pix_fmt: pix_fmt.map(String::from),
                    color_transfer: None,
                    color_primaries: None,
                    is_default: true,
                    is_forced: false,
                },
                MediaStreamInfo {
                    index: 1,
                    codec_type: "audio".to_string(),
                    codec_name: "aac".to_string(),
                    profile: None,
                    language: Some("jpn".to_string()),
                    title: None,
                    width: None,
                    height: None,
                    channels: Some(2),
                    channel_layout: Some("stereo".to_string()),
                    bit_rate: None,
                    pix_fmt: None,
                    color_transfer: None,
                    color_primaries: None,
                    is_default: true,
                    is_forced: false,
                },
            ],
            chapters: vec![],
            subtitles: vec![],
            candidates: vec![],
            next_item_id: None,
        }
    }

    fn ios_caps() -> ClientCapabilities {
        ClientCapabilities {
            is_safari: true,
            supports_hevc: true,
            supports_av1: false,
            supports_hdr10: true,
            supports_opus: false,
            max_bitrate_bps: None,
            max_height: None,
            audio_stream_index: None,
            start_time_secs: None,
            force_transcode: false,
            burn_sub_id: None,
            burn_sub_offset_ms: None,
        }
    }

    #[test]
    fn h264_10bit_anime_forces_transcode_instead_of_remux() {
        let detail = sample_detail("h264", Some("yuv420p10le"), Some("High 10"));
        let decision = decide_playback(&detail, &ios_caps(), &sample_hw());
        assert_eq!(decision.play_method, PlayMethod::Transcode);
        assert!(!decision.video_copy);
    }

    #[test]
    fn h264_8bit_mkv_uses_direct_stream_remux() {
        let detail = sample_detail("h264", Some("yuv420p"), Some("High"));
        let decision = decide_playback(&detail, &ios_caps(), &sample_hw());
        assert_eq!(decision.play_method, PlayMethod::DirectStream);
        assert!(decision.video_copy);
    }

    #[test]
    fn hevc_444_forces_transcode_while_hevc_10bit_420_remuxes() {
        let detail_444 = sample_detail("hevc", Some("yuv444p10le"), Some("Rext"));
        let dec_444 = decide_playback(&detail_444, &ios_caps(), &sample_hw());
        assert_eq!(dec_444.play_method, PlayMethod::Transcode);

        let detail_420 = sample_detail("hevc", Some("yuv420p10le"), Some("Main 10"));
        let dec_420 = decide_playback(&detail_420, &ios_caps(), &sample_hw());
        assert_eq!(dec_420.play_method, PlayMethod::DirectStream);
        assert!(dec_420.video_copy);
    }

    #[test]
    fn original_quality_transcode_is_uncapped_and_tracks_true_ultrawide_tier() {
        // 1920x800 (2.40:1 1080p) in Original ("auto") mode: effective height 1080, no bitrate cap
        let mut detail_1080w = sample_detail("h264", Some("yuv420p10le"), Some("High 10"));
        detail_1080w.summary.width = Some(1920);
        detail_1080w.summary.height = Some(800);
        let dec_1080w = decide_playback(&detail_1080w, &ios_caps(), &sample_hw());
        assert_eq!(dec_1080w.play_method, PlayMethod::Transcode);
        assert_eq!(dec_1080w.effective_output_height, Some(1080));
        assert_eq!(dec_1080w.target_bitrate_bps, None);
        assert!(!dec_1080w.user_quality_capped);

        // 3840x1600 (2.40:1 4K) HDR -> SDR in Original mode: effective height 2160, uncapped
        let mut detail_4kw = sample_detail("hevc", Some("yuv420p10le"), Some("Main 10"));
        detail_4kw.summary.width = Some(3840);
        detail_4kw.summary.height = Some(1600);
        detail_4kw.summary.hdr_format = Some("HDR10".to_string());
        let mut sdr_caps = ios_caps();
        sdr_caps.supports_hdr10 = false;
        let dec_4kw = decide_playback(&detail_4kw, &sdr_caps, &sample_hw());
        assert_eq!(dec_4kw.play_method, PlayMethod::Transcode);
        assert!(dec_4kw.hdr_tonemap);
        assert_eq!(dec_4kw.effective_output_height, Some(2160));
        assert_eq!(dec_4kw.target_bitrate_bps, None);
        assert_eq!(dec_4kw.target_video_codec, "h264");

        // Explicit capped tier (e.g. 1080P · 12M) applies exact max_bitrate_bps
        let mut capped_caps = ios_caps();
        capped_caps.max_height = Some(1080);
        capped_caps.max_bitrate_bps = Some(12_000_000);
        let dec_capped = decide_playback(&detail_4kw, &capped_caps, &sample_hw());
        assert_eq!(dec_capped.play_method, PlayMethod::Transcode);
        assert!(dec_capped.user_quality_capped);
        assert_eq!(dec_capped.target_height, Some(1080));
        assert_eq!(dec_capped.target_bitrate_bps, Some(12_000_000));
    }

    #[test]
    fn dovi_profile8_hdr10_base_uses_direct_stream_on_hdr_chrome() {
        let mut detail = sample_detail("hevc", Some("yuv420p10le"), Some("Main 10"));
        detail.summary.hdr_format = Some("Dolby Vision".to_string());
        detail.streams[0].color_transfer = Some("smpte2084".to_string());

        let mut chrome_hdr = ios_caps();
        chrome_hdr.is_safari = false;
        chrome_hdr.supports_hdr10 = true;

        let dec = decide_playback(&detail, &chrome_hdr, &sample_hw());
        assert_eq!(dec.play_method, PlayMethod::DirectStream);
        assert!(!dec.hdr_tonemap);

        // Profile 5 DoVi (no smpte2084 base) still tonemaps on non-Safari
        detail.streams[0].color_transfer = None;
        let dec_p5 = decide_playback(&detail, &chrome_hdr, &sample_hw());
        assert_eq!(dec_p5.play_method, PlayMethod::Transcode);
        assert!(dec_p5.hdr_tonemap);
    }

    #[test]
    fn burn_sub_id_forces_transcode_even_for_direct_streamable_video() {
        let detail = sample_detail("h264", Some("yuv420p"), Some("High"));
        let mut caps = ios_caps();
        caps.burn_sub_id = Some("sub-pgs-1".to_string());

        let dec = decide_playback(&detail, &caps, &sample_hw());
        assert_eq!(dec.play_method, PlayMethod::Transcode);
        assert!(!dec.video_copy);
    }
}
