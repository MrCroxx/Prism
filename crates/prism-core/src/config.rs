use std::net::SocketAddr;
use std::path::PathBuf;

use rand::RngCore;
use tracing::info;

use crate::{PrismError, Result};

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub bind_addr: SocketAddr,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub web_dir: Option<PathBuf>,
    pub hw_accel_mode: String,
    pub jwt_secret: String,
    pub auth_bypass_cidrs: String,
    pub auth_bypass_user: Option<String>,
    pub default_admin_password: Option<String>,
}

impl AppConfig {
    pub fn from_env() -> Result<Self> {
        let bind_str = std::env::var("PRISM_BIND").unwrap_or_else(|_| "0.0.0.0:8096".to_string());
        let bind_addr: SocketAddr = bind_str
            .parse()
            .map_err(|e| PrismError::Config(format!("invalid PRISM_BIND '{bind_str}': {e}")))?;

        let data_dir = PathBuf::from(
            std::env::var("PRISM_DATA_DIR").unwrap_or_else(|_| ".prism-data".to_string()),
        );
        let cache_dir = PathBuf::from(
            std::env::var("PRISM_CACHE_DIR").unwrap_or_else(|_| ".prism-cache".to_string()),
        );
        let web_dir = std::env::var("PRISM_WEB_DIR").ok().map(PathBuf::from);
        let hw_accel_mode = std::env::var("PRISM_HW_ACCEL").unwrap_or_else(|_| "auto".to_string());
        let auth_bypass_cidrs = std::env::var("PRISM_AUTH_BYPASS_CIDRS").unwrap_or_default();
        let auth_bypass_user = std::env::var("PRISM_AUTH_BYPASS_USER")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let default_admin_password = std::env::var("PRISM_ADMIN_PASSWORD")
            .ok()
            .filter(|s| !s.trim().is_empty());

        // Ensure dedicated data & cache directories exist (never touch media mounts)
        std::fs::create_dir_all(data_dir.join("db"))?;
        std::fs::create_dir_all(data_dir.join("metadata").join("thumbs"))?;
        std::fs::create_dir_all(data_dir.join("metadata").join("posters"))?;
        std::fs::create_dir_all(data_dir.join("subtitles"))?;
        std::fs::create_dir_all(data_dir.join("fonts"))?;
        std::fs::create_dir_all(data_dir.join("trickplay"))?;
        std::fs::create_dir_all(cache_dir.join("transcode"))?;

        let jwt_secret = match std::env::var("PRISM_JWT_SECRET") {
            Ok(s) if !s.trim().is_empty() => s,
            _ => load_or_create_secret(&data_dir.join("secret.key"))?,
        };

        Ok(Self {
            bind_addr,
            data_dir,
            cache_dir,
            web_dir,
            hw_accel_mode,
            jwt_secret,
            auth_bypass_cidrs,
            auth_bypass_user,
            default_admin_password,
        })
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("db").join("prism.db")
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.data_dir.join("metadata").join("thumbs")
    }

    pub fn posters_dir(&self) -> PathBuf {
        self.data_dir.join("metadata").join("posters")
    }

    pub fn subtitles_dir(&self) -> PathBuf {
        self.data_dir.join("subtitles")
    }

    pub fn fonts_dir(&self) -> PathBuf {
        self.data_dir.join("fonts")
    }

    pub fn trickplay_dir(&self) -> PathBuf {
        self.data_dir.join("trickplay")
    }

    pub fn transcode_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("transcode")
    }
}

fn load_or_create_secret(path: &PathBuf) -> Result<String> {
    if path.exists() {
        let content = std::fs::read_to_string(path)?;
        let trimmed = content.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(path, &hex)?;
    info!("generated persistent JWT secret at {}", path.display());
    Ok(hex)
}
