use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};

use prism_core::{PrismError, Result};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::Mutex;
use utoipa::ToSchema;

fn inflight_locks() -> &'static Mutex<HashMap<String, Arc<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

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

    if let Some(existing) = read_cached_manifest(&manifest_path, &sprite_path).await {
        return Ok(existing);
    }

    // Deduplicate concurrent trickplay requests for the same item so we never spawn duplicate FFmpeg jobs
    let item_lock = {
        let mut map = inflight_locks().lock().await;
        map.entry(item_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let _guard = item_lock.lock().await;

    if let Some(existing) = read_cached_manifest(&manifest_path, &sprite_path).await {
        return Ok(existing);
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
    let tmp_sprite_path = dir.join("sprite.tmp.jpg");

    // `-skip_frame nokey` decodes keyframes only -> 10-30x faster with minimal CPU & HDD contention
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-skip_frame",
            "nokey",
            "-i",
        ])
        .arg(source_path)
        .args(["-an", "-sn", "-vf", &filter, "-frames:v", "1", "-q:v", "5"])
        .arg(&tmp_sprite_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(|e| PrismError::Internal(format!("trickplay ffmpeg failed: {e}")))?;

    if !status.success() || !tmp_sprite_path.exists() {
        let _ = tokio::fs::remove_file(&tmp_sprite_path).await;
        return Err(PrismError::Internal(
            "failed to generate trickplay sprite".to_string(),
        ));
    }

    tokio::fs::rename(&tmp_sprite_path, &sprite_path).await?;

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

async fn read_cached_manifest(
    manifest_path: &Path,
    sprite_path: &Path,
) -> Option<TrickplayManifest> {
    if !manifest_path.exists() || !sprite_path.exists() {
        return None;
    }
    let text = tokio::fs::read_to_string(manifest_path).await.ok()?;
    serde_json::from_str::<TrickplayManifest>(&text).ok()
}

pub fn trickplay_sprite_path(trickplay_root: &Path, item_id: &str) -> PathBuf {
    trickplay_root.join(item_id).join("sprite.jpg")
}
