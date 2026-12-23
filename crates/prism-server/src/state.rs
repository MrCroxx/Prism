use std::sync::Arc;

use prism_core::models::JobRecord;
use prism_core::{AppConfig, CidrList, Database};
use prism_media::{HardwareProfile, SubtitleExtractor, TranscodeManager};
use tokio::sync::{broadcast, RwLock};

use crate::jobs::JobManager;

#[derive(Clone)]
pub struct AppState {
    pub config: AppConfig,
    pub db: Database,
    pub hw: Arc<RwLock<HardwareProfile>>,
    pub transcoder: TranscodeManager,
    pub subtitles: SubtitleExtractor,
    pub jobs: JobManager,
    pub job_events: broadcast::Sender<JobRecord>,
    pub auth_bypass_cidrs: Arc<RwLock<CidrList>>,
}
