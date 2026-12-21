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

    // Check video codec support
    let video_codec_ok = match video_codec.as_str() {
        "h264" => true,
        "hevc" | "h265" => caps.supports_hevc,
        "av1" => caps.supports_av1,
        "vp9" => !caps.is_safari,
        _ => false,
    };
    if !video_codec_ok {
        reasons.push(format!("Client does not natively decode '{video_codec}'"));
    }

    // Check HDR compatibility
    let is_hdr = summary.hdr_format.is_some();
    let is_dovi = summary
        .hdr_format
        .as_deref()
        .map(|h| h.contains("Dolby"))
        .unwrap_or(false);
    let hdr_tonemap = is_hdr && (!caps.supports_hdr10 || (is_dovi && !caps.is_safari));
    if hdr_tonemap {
        reasons.push(format!(
            "HDR ({}) -> SDR tone-mapping enabled for client display",
            summary.hdr_format.as_deref().unwrap_or("HDR")
        ));
    }

    // Check bitrate / resolution cap
    let source_height = summary.height.unwrap_or(1080);
    let source_bitrate = detail.bitrate.unwrap_or(0);
    let height_exceeded = caps.max_height.map(|mh| source_height > mh).unwrap_or(false);
    let bitrate_exceeded = caps
        .max_bitrate_bps
        .map(|mb| source_bitrate > 0 && source_bitrate > mb)
        .unwrap_or(false);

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

    let video_needs_transcode = caps.force_transcode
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
            reasons,
        };
    }

    // Tier 3: Hardware (or auto-tuned CPU) Transcode
    let active_cap = hw
        .backends
        .iter()
        .find(|b| b.backend == hw.active_backend);
    let can_encode_hevc = active_cap.map(|b| b.hevc_encode).unwrap_or(false);
    // Prefer HEVC for Safari/4K when HW supports it; otherwise H.264 for universal fast decode
    let target_video_codec = if caps.supports_hevc
        && can_encode_hevc
        && !hdr_tonemap
        && caps.max_height.unwrap_or(source_height) >= 1440
    {
        "hevc".to_string()
    } else {
        "h264".to_string()
    };

    let target_height = caps.max_height.map(|mh| mh.min(source_height));
    let target_bitrate_bps = caps.max_bitrate_bps.or_else(|| {
        let h = target_height.unwrap_or(source_height);
        Some(if h >= 2160 {
            24_000_000
        } else if h >= 1080 {
            10_000_000
        } else if h >= 720 {
            4_500_000
        } else {
            2_000_000
        })
    });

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
        reasons,
    }
}
