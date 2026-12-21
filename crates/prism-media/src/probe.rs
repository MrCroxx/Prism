use std::path::Path;
use std::process::Stdio;

use prism_core::models::{ChapterInfo, MediaStreamInfo, UpsertSubtitleTrack};
use prism_core::{PrismError, Result};
use serde::Deserialize;
use tokio::process::Command;

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub duration_ms: Option<i64>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub hdr_format: Option<String>,
    pub container: Option<String>,
    pub bitrate: Option<i64>,
    pub streams: Vec<MediaStreamInfo>,
    pub chapters: Vec<ChapterInfo>,
    pub embedded_subtitles: Vec<UpsertSubtitleTrack>,
}

#[derive(Debug, Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    #[serde(default)]
    chapters: Vec<FfprobeChapter>,
    format: Option<FfprobeFormat>,
}

#[derive(Debug, Deserialize)]
struct FfprobeFormat {
    format_name: Option<String>,
    duration: Option<String>,
    bit_rate: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FfprobeStream {
    index: i32,
    codec_type: Option<String>,
    codec_name: Option<String>,
    profile: Option<String>,
    width: Option<i32>,
    height: Option<i32>,
    channels: Option<i32>,
    channel_layout: Option<String>,
    bit_rate: Option<String>,
    pix_fmt: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
    disposition: Option<FfprobeDisposition>,
    #[serde(default)]
    side_data_list: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct FfprobeDisposition {
    #[serde(default)]
    default: i32,
    #[serde(default)]
    forced: i32,
}

#[derive(Debug, Deserialize)]
struct FfprobeChapter {
    start_time: Option<String>,
    end_time: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

pub async fn probe_media_file(path: &Path) -> Result<ProbeResult> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-show_chapters",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| PrismError::Internal(format!("failed to invoke ffprobe: {e}")))?;

    if !output.status.success() {
        return Err(PrismError::Internal(format!(
            "ffprobe failed on {} (exit {:?})",
            path.display(),
            output.status.code()
        )));
    }

    let parsed: FfprobeOutput = serde_json::from_slice(&output.stdout)?;

    let duration_ms = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_deref())
        .and_then(|d| d.parse::<f64>().ok())
        .map(|s| (s * 1000.0) as i64);

    let bitrate = parsed
        .format
        .as_ref()
        .and_then(|f| f.bit_rate.as_deref())
        .and_then(|b| b.parse::<i64>().ok());

    let container = parsed
        .format
        .as_ref()
        .and_then(|f| f.format_name.as_deref())
        .map(|s| s.split(',').next().unwrap_or(s).to_string());

    let mut width = None;
    let mut height = None;
    let mut video_codec = None;
    let mut audio_codec = None;
    let mut hdr_format = None;
    let mut streams = Vec::new();
    let mut embedded_subtitles = Vec::new();

    for s in parsed.streams {
        let codec_type = s.codec_type.unwrap_or_else(|| "unknown".to_string());
        let codec_name = s.codec_name.unwrap_or_else(|| "unknown".to_string());
        let is_default = s.disposition.as_ref().map(|d| d.default != 0).unwrap_or(false);
        let is_forced = s.disposition.as_ref().map(|d| d.forced != 0).unwrap_or(false);
        let language = s
            .tags
            .get("language")
            .or_else(|| s.tags.get("LANGUAGE"))
            .cloned();
        let title = s
            .tags
            .get("title")
            .or_else(|| s.tags.get("TITLE"))
            .cloned();

        if codec_type == "video" && video_codec.is_none() && codec_name != "mjpeg" && codec_name != "png" {
            video_codec = Some(codec_name.clone());
            width = s.width;
            height = s.height;
            hdr_format = detect_hdr(&s.color_transfer, &s.color_primaries, &s.side_data_list);
        }

        if codec_type == "audio" && audio_codec.is_none() {
            audio_codec = Some(codec_name.clone());
        }

        if codec_type == "subtitle" {
            embedded_subtitles.push(UpsertSubtitleTrack {
                source: "embedded".to_string(),
                stream_index: Some(s.index),
                file_path: None,
                codec: codec_name.clone(),
                language: language.clone(),
                title: title.clone(),
                is_default,
                is_forced,
            });
        }

        streams.push(MediaStreamInfo {
            index: s.index,
            codec_type,
            codec_name,
            profile: s.profile,
            language,
            title,
            width: s.width,
            height: s.height,
            channels: s.channels,
            channel_layout: s.channel_layout,
            bit_rate: s.bit_rate.and_then(|b| b.parse::<i64>().ok()),
            pix_fmt: s.pix_fmt,
            color_transfer: s.color_transfer,
            color_primaries: s.color_primaries,
            is_default,
            is_forced,
        });
    }

    let chapters = parsed
        .chapters
        .into_iter()
        .enumerate()
        .map(|(i, c)| ChapterInfo {
            index: i as i32,
            title: c.tags.get("title").or_else(|| c.tags.get("TITLE")).cloned(),
            start_ms: c
                .start_time
                .as_deref()
                .and_then(|t| t.parse::<f64>().ok())
                .map(|s| (s * 1000.0) as i64)
                .unwrap_or(0),
            end_ms: c
                .end_time
                .as_deref()
                .and_then(|t| t.parse::<f64>().ok())
                .map(|s| (s * 1000.0) as i64)
                .unwrap_or(0),
        })
        .collect();

    Ok(ProbeResult {
        duration_ms,
        width,
        height,
        video_codec,
        audio_codec,
        hdr_format,
        container,
        bitrate,
        streams,
        chapters,
        embedded_subtitles,
    })
}

fn detect_hdr(
    color_transfer: &Option<String>,
    color_primaries: &Option<String>,
    side_data: &[serde_json::Value],
) -> Option<String> {
    let has_dovi = side_data.iter().any(|sd| {
        sd.get("side_data_type")
            .and_then(|v| v.as_str())
            .map(|s| s.to_lowercase().contains("dovi") || s.to_lowercase().contains("dolby"))
            .unwrap_or(false)
    });
    if has_dovi {
        return Some("Dolby Vision".to_string());
    }

    match color_transfer.as_deref() {
        Some("smpte2084") => Some("HDR10".to_string()),
        Some("arib-std-b67") => Some("HLG".to_string()),
        _ => {
            if color_primaries.as_deref() == Some("bt2020") {
                Some("HDR".to_string())
            } else {
                None
            }
        }
    }
}

/// Extracts a clean 16:9 JPEG thumbnail frame strictly into Prism's dedicated `/data/metadata/thumbs`
/// directory (NEVER writes into read-only media mounts).
pub async fn extract_thumbnail(
    source_path: &Path,
    dest_path: &Path,
    duration_ms: Option<i64>,
) -> Result<bool> {
    let seek_secs = match duration_ms {
        Some(ms) if ms > 60_000 => (ms / 1000 / 8).clamp(15, 300),
        Some(ms) if ms > 5_000 => ms / 1000 / 3,
        _ => 1,
    };

    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-ss",
            &seek_secs.to_string(),
            "-i",
        ])
        .arg(source_path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=640:-2:flags=lanczos",
            "-q:v",
            "4",
        ])
        .arg(dest_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;

    Ok(matches!(status, Ok(s) if s.success() && dest_path.exists()))
}
