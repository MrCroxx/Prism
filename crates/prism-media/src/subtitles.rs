use std::path::{Path, PathBuf};
use std::process::Stdio;

use prism_core::{PrismError, Result};
use tokio::process::Command;

/// Extracts an embedded subtitle track from MKV/M2TS/MP4 strictly into Prism's dedicated
/// `/data/subtitles/` cache (never touches RO media mounts).
/// - ASS / SSA -> `.ass` (for client-side `jassub` libass WASM)
/// - Blu-ray PGS (`hdmv_pgs_subtitle`) -> `.sup` (for client-side PGS Canvas decoder!)
/// - SubRip / WebVTT / mov_text -> `.vtt` (for unified client-side text renderer)
pub async fn ensure_extracted_subtitle(
    source_path: &Path,
    cache_dir: &Path,
    sub_id: &str,
    stream_index: i32,
    codec: &str,
) -> Result<(PathBuf, &'static str)> {
    let codec_lower = codec.to_lowercase();
    let (ext, out_codec, content_type) = match codec_lower.as_str() {
        "ass" | "ssa" => ("ass", "copy", "text/plain; charset=utf-8"),
        "hdmv_pgs_subtitle" | "pgssub" | "sup" => ("sup", "copy", "application/octet-stream"),
        _ => ("vtt", "webvtt", "text/vtt; charset=utf-8"),
    };

    tokio::fs::create_dir_all(cache_dir).await?;
    let dest = cache_dir.join(format!("{sub_id}.{ext}"));
    if dest.exists() {
        return Ok((dest, content_type));
    }

    let tmp_dest = cache_dir.join(format!("{sub_id}.tmp.{ext}"));
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-i",
        ])
        .arg(source_path)
        .args([
            "-map",
            &format!("0:{stream_index}"),
            "-c:s",
            out_codec,
        ])
        .arg(&tmp_dest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(|e| PrismError::Internal(format!("ffmpeg subtitle extract failed: {e}")))?;

    if !status.success() || !tmp_dest.exists() {
        let _ = tokio::fs::remove_file(&tmp_dest).await;
        return Err(PrismError::Internal(format!(
            "failed to extract subtitle stream #{stream_index} ({codec})"
        )));
    }

    tokio::fs::rename(&tmp_dest, &dest).await?;
    Ok((dest, content_type))
}

/// Extracts all embedded font attachments (`.ttf`/`.otf`/`.ttc`/`.woff`) from an MKV container
/// into `/data/fonts/<item_id>/` so `jassub` (libass WASM) renders anime ASS typography accurately.
pub async fn ensure_extracted_fonts(
    source_path: &Path,
    fonts_root: &Path,
    item_id: &str,
) -> Result<Vec<String>> {
    let item_fonts_dir = fonts_root.join(item_id);
    let marker = item_fonts_dir.join(".extracted");

    if !marker.exists() {
        tokio::fs::create_dir_all(&item_fonts_dir).await?;
        let _ = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-dump_attachment:t",
                "",
                "-i",
            ])
            .arg(source_path)
            .current_dir(&item_fonts_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        let _ = tokio::fs::write(&marker, b"1").await;
    }

    let mut font_files = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(&item_fonts_dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_lowercase();
            if lower.ends_with(".ttf")
                || lower.ends_with(".otf")
                || lower.ends_with(".ttc")
                || lower.ends_with(".woff")
                || lower.ends_with(".woff2")
            {
                font_files.push(name);
            }
        }
    }
    font_files.sort();
    Ok(font_files)
}

/// Locates a bundled system CJK fallback font (e.g. Noto Sans CJK installed in the Docker image)
/// so ASS subtitles with missing embedded fonts still render crisp Chinese/Japanese glyphs.
pub fn find_system_cjk_font() -> Option<PathBuf> {
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    for c in CANDIDATES {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}
