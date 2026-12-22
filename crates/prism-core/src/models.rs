use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UserRole {
    Admin,
    User,
}

impl UserRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            UserRole::Admin => "admin",
            UserRole::User => "user",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "admin" => UserRole::Admin,
            _ => UserRole::User,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct User {
    pub id: String,
    pub username: String,
    pub role: UserRole,
    pub created_at: String,
    pub library_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UserWithHash {
    pub user: User,
    pub password_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LibraryKind {
    Mixed,
    Movie,
    Tv,
    Anime,
}

impl LibraryKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            LibraryKind::Mixed => "mixed",
            LibraryKind::Movie => "movie",
            LibraryKind::Tv => "tv",
            LibraryKind::Anime => "anime",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "movie" => LibraryKind::Movie,
            "tv" => LibraryKind::Tv,
            "anime" => LibraryKind::Anime,
            _ => LibraryKind::Mixed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Library {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub kind: LibraryKind,
    pub created_at: String,
    pub last_scanned_at: Option<String>,
    pub item_count: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetaStatus {
    Unmatched,
    PendingReview,
    Matched,
}

impl MetaStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            MetaStatus::Unmatched => "unmatched",
            MetaStatus::PendingReview => "pending_review",
            MetaStatus::Matched => "matched",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "pending_review" => MetaStatus::PendingReview,
            "matched" => MetaStatus::Matched,
            _ => MetaStatus::Unmatched,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MediaStreamInfo {
    pub index: i32,
    pub codec_type: String,
    pub codec_name: String,
    pub profile: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub channels: Option<i32>,
    pub channel_layout: Option<String>,
    pub bit_rate: Option<i64>,
    pub pix_fmt: Option<String>,
    pub color_transfer: Option<String>,
    pub color_primaries: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ChapterInfo {
    pub index: i32,
    pub title: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SubtitleTrack {
    pub id: String,
    pub media_item_id: String,
    pub source: String,
    pub stream_index: Option<i32>,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WatchProgress {
    pub position_ms: i64,
    pub duration_ms: i64,
    pub completed: bool,
    pub subtitle_offset_ms: i64,
    pub preferred_audio_track: Option<i32>,
    pub preferred_sub_id: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MediaItemSummary {
    pub id: String,
    pub library_id: String,
    pub library_name: Option<String>,
    pub rel_path: String,
    pub dir_path: String,
    pub file_name: String,
    pub is_bluray: bool,
    pub file_size: i64,
    pub duration_ms: Option<i64>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub hdr_format: Option<String>,
    pub container: Option<String>,
    pub meta_status: MetaStatus,
    pub display_title: String,
    pub original_title: Option<String>,
    pub custom_title: Option<String>,
    pub custom_original_title: Option<String>,
    pub version_note: Option<String>,
    pub version_tags: Vec<String>,
    pub year: Option<i32>,
    pub has_thumb: bool,
    pub has_poster: bool,
    pub progress: Option<WatchProgress>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MetadataCandidate {
    pub provider: String,
    pub external_id: String,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    pub backdrop_url: Option<String>,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MediaItemDetail {
    pub summary: MediaItemSummary,
    pub bitrate: Option<i64>,
    pub overview: Option<String>,
    pub has_backdrop: bool,
    pub streams: Vec<MediaStreamInfo>,
    pub chapters: Vec<ChapterInfo>,
    pub subtitles: Vec<SubtitleTrack>,
    pub candidates: Vec<MetadataCandidate>,
    pub next_item_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FolderEntry {
    pub library_id: String,
    pub library_name: Option<String>,
    pub name: String,
    pub display_name: String,
    pub original_name: Option<String>,
    pub custom_title: Option<String>,
    pub custom_original_title: Option<String>,
    pub version_note: Option<String>,
    pub version_tags: Vec<String>,
    pub year: Option<i32>,
    pub total_size: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub video_codec: Option<String>,
    pub hdr_format: Option<String>,
    pub is_bluray: bool,
    pub path: String,
    pub item_count: i64,
    pub subfolder_count: i64,
    pub cover_item_id: Option<String>,
    pub single_item: Option<MediaItemSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FolderOverrideInfo {
    pub library_id: String,
    pub folder_path: String,
    pub raw_name: String,
    pub display_name: String,
    pub original_name: Option<String>,
    pub custom_title: Option<String>,
    pub custom_original_title: Option<String>,
    pub version_note: Option<String>,
    pub version_tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FolderTreeNode {
    pub name: String,
    pub display_name: String,
    pub path: String,
    pub item_count: i64,
    pub children: Vec<FolderTreeNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BrowseResponse {
    pub library: Option<Library>,
    pub current_path: String,
    pub current_folder: Option<FolderOverrideInfo>,
    pub mode: String,
    pub breadcrumbs: Vec<Breadcrumb>,
    pub folders: Vec<FolderEntry>,
    pub items: Vec<MediaItemSummary>,
    pub total_items_in_subtree: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Breadcrumb {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpsertMediaItem {
    pub library_id: String,
    pub rel_path: String,
    pub dir_path: String,
    pub file_name: String,
    pub source_path: String,
    pub is_bluray: bool,
    pub file_size: i64,
    pub quick_hash: String,
    pub mtime_secs: i64,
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
    pub display_title: String,
    pub original_title: Option<String>,
    pub year: Option<i32>,
    pub thumb_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertSubtitleTrack {
    pub source: String,
    pub stream_index: Option<i32>,
    pub file_path: Option<String>,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScanEvent {
    pub library_id: String,
    pub status: String,
    pub scanned_files: u64,
    pub added_or_updated: u64,
    pub removed: u64,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct JobRecord {
    pub id: String,
    pub kind: String,
    pub library_id: String,
    pub library_name: String,
    pub status: String,
    pub progress_current: u64,
    pub progress_total: u64,
    pub message: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MediaGroup {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub hide_from_continue_watching: bool,
    pub item_count: i64,
    pub cover_item_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GroupItemsResponse {
    pub group: MediaGroup,
    pub folders: Vec<FolderEntry>,
    pub items: Vec<MediaItemSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GroupMembershipsResponse {
    pub items: HashMap<String, Vec<String>>,
    pub folders: HashMap<String, Vec<String>>,
}
