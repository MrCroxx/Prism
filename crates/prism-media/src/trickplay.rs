use std::path::{Path, PathBuf};
use std::process::Stdio;

use prism_core::{PrismError, Result};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TrickplayManifest {
    pub interval_secs: u32,
    pub thumb_width: u32,
    pub thumb_height: u32,
    pub columns: u32,
    pub rows: u32,
    pub count: u32,
    pub sprite_url: String,
}

/// Generates a compact trickplay sprite sheet strictly inside `/data/trickplay/<item_id>/`
/// for instant scrubbing thumbnail previews on mobile & desktop.
pub async fn ensure_trickplay(
    source_path: &Path,
    trickplay_root: &Path,
    item_id: &str,
    duration_ms: i64,
) -> Result<TrickplayManifest> {
    let dir = trickplay_root.join(item_id);
    let manifest_path = dir.join("manifest.json");
    let sprite_path = dir.join("sprite.jpg");

    if manifest_path.exists() && sprite_path.exists() {
        if let Ok(text) = tokio::fs::read_to_string(&manifest_path).await {
            if let Ok(m) = serde_json::from_str::<TrickplayManifest>(&text) {
                return Ok(m);
            }
        }
    }

    tokio::fs::create_dir_all(&dir).await?;

    let dur_secs = (duration_ms / 1000).max(10) as u32;
    // Target ~40–80 thumbnails across the video (10x8 max grid = 80 thumbs)
    let interval_secs = (dur_secs / 60).clamp(5, 60);
    let count = ((dur_secs / interval_secs) + 1).min(80);
    let columns = 10u32;
    let rows = count.div_ceil(columns).max(1);
    let thumb_width = 160u32;
    let thumb_height = 90u32;

    let filter = format!(
        "fps=1/{interval_secs},scale={thumb_width}:{thumb_height}:force_original_aspect_ratio=decrease,pad={thumb_width}:{thumb_height}:(ow-iw)/2:(oh-ih)/2,tile={columns}x{rows}"
    );

    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(source_path)
        .args(["-vf", &filter, "-frames:v", "1", "-q:v", "5"])
        .arg(&sprite_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(|e| PrismError::Internal(format!("trickplay ffmpeg failed: {e}")))?;

    if !status.success() || !sprite_path.exists() {
        return Err(PrismError::Internal(
            "failed to generate trickplay sprite".to_string(),
        ));
    }

    let manifest = TrickplayManifest {
        interval_secs,
        thumb_width,
        thumb_height,
        columns,
        rows,
        count,
        sprite_url: format!("/api/v1/items/{item_id}/trickplay/sprite.jpg"),
    };
    tokio::fs::write(&manifest_path, serde_json::to_string(&manifest)?).await?;
    Ok(manifest)
}

pub fn trickplay_sprite_path(trickplay_root: &Path, item_id: &str) -> PathBuf {
    trickplay_root.join(item_id).join("sprite.jpg")
}
