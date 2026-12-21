mod auth;
mod error;
mod jobs;
mod media_routes;
mod routes;
mod state;
mod stream;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::http::Method;
use prism_core::auth::hash_password;
use prism_core::models::UserRole;
use prism_core::{AppConfig, CidrList, Database};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, RwLock};
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;
use tracing::info;
use tracing_subscriber::EnvFilter;

use crate::state::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Support lightweight built-in Docker HEALTHCHECK without needing curl/wget in runtime image
    if std::env::args().any(|a| a == "--healthcheck") {
        let bind = std::env::var("PRISM_BIND").unwrap_or_else(|_| "127.0.0.1:8096".to_string());
        let port = bind.rsplit(':').next().unwrap_or("8096");
        let addr = format!("127.0.0.1:{port}");
        match tokio::net::TcpStream::connect(&addr).await {
            Ok(_) => std::process::exit(0),
            Err(_) => std::process::exit(1),
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("prism_server=info,prism_scanner=info,prism_media=info")),
        )
        .init();

    let config = AppConfig::from_env()?;
    info!(
        data_dir = %config.data_dir.display(),
        cache_dir = %config.cache_dir.display(),
        hw_mode = %config.hw_accel_mode,
        "starting Prism media server"
    );

    let db = Database::connect(&config.db_path()).await?;

    // Load CIDR auth bypass list (DB setting overrides env var if explicitly saved)
    let effective_bypass_csv = db
        .get_setting("auth_bypass_cidrs")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| config.auth_bypass_cidrs.clone());
    let bypass_cidrs = CidrList::parse_csv(&effective_bypass_csv);

    // If CIDR auth bypass or PRISM_ADMIN_PASSWORD is configured and no users exist yet,
    // auto-bootstrap the initial `admin` account so trusted LAN/Tailscale access works immediately.
    if db.count_users().await? == 0
        && (!bypass_cidrs.is_empty() || config.default_admin_password.is_some())
    {
        let (initial_pass, generated) = match config.default_admin_password.clone() {
            Some(pw) => (pw, false),
            None => (uuid::Uuid::new_v4().simple().to_string()[..16].to_string(), true),
        };
        let hash = hash_password(&initial_pass)?;
        let _ = db.create_user("admin", &hash, UserRole::Admin, &[]).await?;
        if generated {
            info!(
                password = %initial_pass,
                "auto-bootstrapped initial admin account (username: admin) with random password"
            );
        } else {
            info!("auto-bootstrapped initial admin account (username: admin)");
        }
    }

    if !bypass_cidrs.is_empty() {
        info!(cidrs = %bypass_cidrs.raw(), "CIDR auth bypass enabled");
    }

    let effective_hw_mode = db
        .get_setting("hw_accel_mode")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| config.hw_accel_mode.clone());
    let hw_profile = prism_media::hw::probe_hardware(&effective_hw_mode).await;
    let transcoder = prism_media::TranscodeManager::new(config.transcode_cache_dir());
    let (job_events, _) = broadcast::channel(256);
    let jobs = jobs::JobManager::new(db.clone(), config.clone(), job_events.clone());

    let state = AppState {
        config: config.clone(),
        db,
        hw: Arc::new(RwLock::new(hw_profile)),
        transcoder,
        jobs,
        job_events,
        auth_bypass_cidrs: Arc::new(RwLock::new(bypass_cidrs)),
    };

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE, Method::OPTIONS])
        .allow_headers(Any);

    let mut app = routes::api_router()
        .merge(media_routes::media_router())
        .with_state(state)
        .layer(TraceLayer::new_for_http())
        .layer(cors);

    if let Some(web_dir) = config.web_dir.clone() {
        if web_dir.exists() {
            info!(web_dir = %web_dir.display(), "serving SPA frontend assets");
            let index = web_dir.join("index.html");
            app = app.fallback_service(ServeDir::new(web_dir).fallback(ServeFile::new(index)));
        }
    }

    let listener = TcpListener::bind(config.bind_addr).await?;
    info!(addr = %config.bind_addr, "Prism listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
