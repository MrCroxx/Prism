use std::convert::Infallible;
use std::path::PathBuf;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use futures::{Stream, StreamExt};
use prism_core::auth::{hash_password, verify_password};
use prism_core::models::{
    BrowseResponse, FolderTreeNode, GroupItemsResponse, GroupMembershipsResponse, JobRecord,
    Library, LibraryKind, MediaGroup, MediaItemDetail, MediaItemSummary, User, UserRole,
    WatchProgress,
};
use prism_core::PrismError;
use prism_media::HardwareProfile;
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::BroadcastStream;
use tracing::info;
use utoipa::{OpenApi, ToSchema};

use crate::auth::{
    build_clear_cookie, build_session_cookie, issue_token, AdminUser, AuthUser,
};
use crate::error::{ApiError, ApiResult};
use crate::jobs::JobKind;
use crate::state::AppState;
use crate::stream::serve_media_file;

#[derive(OpenApi)]
#[openapi(
    paths(
        health,
        auth_status,
        auth_setup,
        auth_login,
        auth_logout,
        auth_me,
        system_hardware,
        admin_list_users,
        admin_create_user,
        admin_set_user_libraries,
        admin_delete_user,
        list_libraries,
        admin_create_library,
        admin_delete_library,
        admin_trigger_scan,
        browse_library,
        search_media,
        get_item_detail,
        save_progress,
        list_continue_watching,
        get_preferences,
        set_preferences
    ),
    components(schemas(
        HealthResponse,
        AuthStatusResponse,
        LoginRequest,
        AuthResponse,
        CreateUserRequest,
        UpdateUserLibrariesRequest,
        CreateLibraryRequest,
        SaveProgressRequest,
        User,
        UserRole,
        Library,
        LibraryKind,
        BrowseResponse,
        MediaItemSummary,
        MediaItemDetail,
        WatchProgress,
        HardwareProfile,
    )),
    info(title = "Prism Media Server API", version = "0.1.0")
)]
pub struct ApiDoc;

pub fn api_router() -> Router<AppState> {
    Router::new()
        .route("/api/openapi.json", get(openapi_json))
        .route("/api/v1/health", get(health))
        // Auth
        .route("/api/v1/auth/status", get(auth_status))
        .route("/api/v1/auth/setup", post(auth_setup))
        .route("/api/v1/auth/login", post(auth_login))
        .route("/api/v1/auth/logout", post(auth_logout))
        .route("/api/v1/auth/me", get(auth_me))
        // System
        .route("/api/v1/system/hardware", get(system_hardware))
        .route("/api/v1/system/hardware/reprobe", post(system_hardware_reprobe))
        // Admin: Users & Library ACL Isolation
        .route("/api/v1/admin/users", get(admin_list_users).post(admin_create_user))
        .route("/api/v1/admin/users/{id}/libraries", put(admin_set_user_libraries))
        .route("/api/v1/admin/users/{id}", delete(admin_delete_user))
        // Libraries & Unified Browsing
        .route("/api/v1/browse", get(browse_unified))
        .route("/api/v1/libraries", get(list_libraries).post(admin_create_library))
        .route("/api/v1/libraries/{id}", delete(admin_delete_library))
        .route("/api/v1/libraries/{id}/scan", post(admin_trigger_scan))
        .route("/api/v1/libraries/{id}/browse", get(browse_library))
        .route("/api/v1/libraries/{id}/tree", get(library_folder_tree))
        // Background Job Queue
        .route("/api/v1/jobs", get(list_jobs))
        .route("/api/v1/admin/jobs/scan-all", post(admin_scan_all))
        .route("/api/v1/admin/jobs/scrape-all", post(admin_scrape_all))
        // Media items, search, thumbnails & streaming (all ACL-enforced)
        .route("/api/v1/search", get(search_media))
        .route("/api/v1/items/{id}", get(get_item_detail))
        .route("/api/v1/items/{id}/groups", get(get_item_groups))
        .route("/api/v1/items/{id}/thumb", get(get_item_thumb))
        .route("/api/v1/stream/{id}/direct", get(stream_direct))
        // Per-user media groups (collections)
        .route("/api/v1/groups", get(list_groups).post(create_group))
        .route("/api/v1/groups/memberships", get(list_group_memberships))
        .route("/api/v1/groups/{id}", put(update_group).delete(delete_group))
        .route(
            "/api/v1/groups/{id}/items",
            get(list_group_items).post(add_group_items),
        )
        .route(
            "/api/v1/groups/{id}/folder",
            post(add_group_folder).delete(remove_group_folder),
        )
        .route(
            "/api/v1/groups/{id}/items/{item_id}",
            delete(remove_group_item),
        )
        .route("/api/v1/folders/groups", get(get_folder_groups))
        // Per-user progress & preferences
        .route(
            "/api/v1/progress/{item_id}",
            put(save_progress).delete(clear_progress),
        )
        .route("/api/v1/continue-watching", get(list_continue_watching))
        .route("/api/v1/preferences", get(get_preferences).put(set_preferences))
        // Live SSE scan events
        .route("/api/v1/events", get(sse_events))
}

async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

#[derive(Serialize, ToSchema)]
struct HealthResponse {
    status: String,
    version: String,
}

#[utoipa::path(get, path = "/api/v1/health", responses((status = 200, body = HealthResponse)))]
async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

// ---------------- Auth ----------------

#[derive(Serialize, ToSchema)]
struct AuthStatusResponse {
    needs_setup: bool,
}

#[utoipa::path(get, path = "/api/v1/auth/status", responses((status = 200, body = AuthStatusResponse)))]
async fn auth_status(State(state): State<AppState>) -> ApiResult<Json<AuthStatusResponse>> {
    let count = state.db.count_users().await?;
    Ok(Json(AuthStatusResponse {
        needs_setup: count == 0,
    }))
}

#[derive(Deserialize, ToSchema)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Serialize, ToSchema)]
struct AuthResponse {
    token: String,
    user: User,
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/setup",
    request_body = LoginRequest,
    responses((status = 200, body = AuthResponse))
)]
async fn auth_setup(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Response> {
    if state.db.count_users().await? > 0 {
        return Err(ApiError(PrismError::Conflict(
            "initial admin already exists".to_string(),
        )));
    }
    if req.username.trim().is_empty() {
        return Err(ApiError(PrismError::BadRequest(
            "username cannot be empty".to_string(),
        )));
    }

    let hash = hash_password(&req.password)?;
    let user = state
        .db
        .create_user(&req.username, &hash, UserRole::Admin, &[])
        .await?;
    let token = issue_token(&user, &state.config.jwt_secret)?;

    let mut resp = Json(AuthResponse {
        token: token.clone(),
        user,
    })
    .into_response();
    resp.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&build_session_cookie(&token)).unwrap(),
    );
    Ok(resp)
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    request_body = LoginRequest,
    responses((status = 200, body = AuthResponse))
)]
async fn auth_login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Response> {
    let record = state
        .db
        .get_user_by_username(&req.username)
        .await?
        .ok_or_else(|| ApiError(PrismError::Unauthorized("invalid credentials".to_string())))?;

    if !verify_password(&req.password, &record.password_hash) {
        return Err(ApiError(PrismError::Unauthorized(
            "invalid credentials".to_string(),
        )));
    }

    let token = issue_token(&record.user, &state.config.jwt_secret)?;
    let mut resp = Json(AuthResponse {
        token: token.clone(),
        user: record.user,
    })
    .into_response();
    resp.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&build_session_cookie(&token)).unwrap(),
    );
    Ok(resp)
}

#[utoipa::path(post, path = "/api/v1/auth/logout", responses((status = 204)))]
async fn auth_logout() -> Response {
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&build_clear_cookie()).unwrap(),
    );
    resp
}

#[utoipa::path(get, path = "/api/v1/auth/me", responses((status = 200, body = User)))]
async fn auth_me(AuthUser(user): AuthUser) -> Json<User> {
    Json(user)
}

// ---------------- System Hardware ----------------

#[utoipa::path(get, path = "/api/v1/system/hardware", responses((status = 200, body = HardwareProfile)))]
async fn system_hardware(
    _admin: AdminUser,
    State(state): State<AppState>,
) -> Json<HardwareProfile> {
    let hw = state.hw.read().await.clone();
    Json(hw)
}

async fn system_hardware_reprobe(
    _admin: AdminUser,
    State(state): State<AppState>,
) -> Json<HardwareProfile> {
    let fresh = prism_media::hw::probe_hardware(&state.config.hw_accel_mode).await;
    *state.hw.write().await = fresh.clone();
    Json(fresh)
}

// ---------------- Admin: Users & Library ACL ----------------

#[utoipa::path(get, path = "/api/v1/admin/users", responses((status = 200, body = Vec<User>)))]
async fn admin_list_users(
    _admin: AdminUser,
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<User>>> {
    Ok(Json(state.db.list_users().await?))
}

#[derive(Deserialize, ToSchema)]
struct CreateUserRequest {
    username: String,
    password: String,
    #[serde(default = "default_user_role")]
    role: UserRole,
    #[serde(default)]
    library_ids: Vec<String>,
}

fn default_user_role() -> UserRole {
    UserRole::User
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/users",
    request_body = CreateUserRequest,
    responses((status = 200, body = User))
)]
async fn admin_create_user(
    _admin: AdminUser,
    State(state): State<AppState>,
    Json(req): Json<CreateUserRequest>,
) -> ApiResult<Json<User>> {
    if req.username.trim().is_empty() {
        return Err(ApiError(PrismError::BadRequest(
            "username cannot be empty".to_string(),
        )));
    }
    let hash = hash_password(&req.password)?;
    let user = state
        .db
        .create_user(&req.username, &hash, req.role, &req.library_ids)
        .await?;
    Ok(Json(user))
}

#[derive(Deserialize, ToSchema)]
struct UpdateUserLibrariesRequest {
    library_ids: Vec<String>,
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/users/{id}/libraries",
    request_body = UpdateUserLibrariesRequest,
    responses((status = 200, body = User))
)]
async fn admin_set_user_libraries(
    _admin: AdminUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateUserLibrariesRequest>,
) -> ApiResult<Json<User>> {
    let user = state.db.set_user_libraries(&id, &req.library_ids).await?;
    Ok(Json(user))
}

#[utoipa::path(delete, path = "/api/v1/admin/users/{id}", responses((status = 204)))]
async fn admin_delete_user(
    AdminUser(admin): AdminUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    if admin.id == id {
        return Err(ApiError(PrismError::BadRequest(
            "cannot delete your own admin account".to_string(),
        )));
    }
    state.db.delete_user(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------- Libraries & Scan ----------------

#[utoipa::path(get, path = "/api/v1/libraries", responses((status = 200, body = Vec<Library>)))]
async fn list_libraries(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<Library>>> {
    Ok(Json(state.db.list_libraries_for_user(&user).await?))
}

#[derive(Deserialize, ToSchema)]
struct CreateLibraryRequest {
    name: String,
    root_path: String,
    #[serde(default = "default_library_kind")]
    kind: LibraryKind,
}

fn default_library_kind() -> LibraryKind {
    LibraryKind::Mixed
}

#[utoipa::path(
    post,
    path = "/api/v1/libraries",
    request_body = CreateLibraryRequest,
    responses((status = 200, body = Library))
)]
async fn admin_create_library(
    _admin: AdminUser,
    State(state): State<AppState>,
    Json(req): Json<CreateLibraryRequest>,
) -> ApiResult<Json<Library>> {
    if req.name.trim().is_empty() || req.root_path.trim().is_empty() {
        return Err(ApiError(PrismError::BadRequest(
            "name and root_path are required".to_string(),
        )));
    }
    let lib = state
        .db
        .create_library(&req.name, &req.root_path, req.kind)
        .await?;
    // Auto-queue scan immediately when a new library is added
    let _ = state
        .jobs
        .enqueue(JobKind::Scan, lib.id.clone(), lib.name.clone())
        .await;
    Ok(Json(lib))
}

#[utoipa::path(delete, path = "/api/v1/libraries/{id}", responses((status = 204)))]
async fn admin_delete_library(
    _admin: AdminUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state.db.delete_library(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/v1/libraries/{id}/scan", responses((status = 202)))]
async fn admin_trigger_scan(
    _admin: AdminUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<JobRecord>> {
    let lib = state
        .db
        .get_library_by_id(&id)
        .await?
        .ok_or_else(|| ApiError(PrismError::NotFound("library not found".to_string())))?;

    let job = state.jobs.enqueue(JobKind::Scan, lib.id, lib.name).await;
    Ok(Json(job))
}

async fn list_jobs(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<JobRecord>>> {
    let all = state.jobs.list_jobs().await;
    let mut visible = Vec::with_capacity(all.len());
    for job in all {
        if state
            .db
            .user_can_access_library(&user, &job.library_id)
            .await
            .unwrap_or(false)
        {
            visible.push(job);
        }
    }
    Ok(Json(visible))
}

async fn admin_scan_all(_admin: AdminUser, State(state): State<AppState>) -> StatusCode {
    state.jobs.enqueue_all_libraries(JobKind::Scan).await;
    StatusCode::ACCEPTED
}

async fn admin_scrape_all(_admin: AdminUser, State(state): State<AppState>) -> StatusCode {
    state.jobs.enqueue_all_libraries(JobKind::Scrape).await;
    StatusCode::ACCEPTED
}

// ---------------- Browsing, Search, Detail & Streaming ----------------

#[derive(Deserialize)]
struct UnifiedBrowseQuery {
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    path: String,
    #[serde(default = "default_browse_mode")]
    mode: String,
    #[serde(default)]
    q: Option<String>,
    #[serde(default = "default_browse_sort")]
    sort: String,
    #[serde(default = "default_browse_category")]
    category: String,
}

async fn browse_unified(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Query(q): Query<UnifiedBrowseQuery>,
) -> ApiResult<Json<BrowseResponse>> {
    let source = q.source.as_deref().filter(|s| !s.is_empty() && *s != "all");
    let res = state
        .db
        .browse_unified(
            &user,
            source,
            &q.path,
            &q.mode,
            q.q.as_deref(),
            &q.sort,
            &q.category,
        )
        .await?;
    Ok(Json(res))
}

#[derive(Deserialize)]
struct BrowseQuery {
    #[serde(default)]
    path: String,
    #[serde(default = "default_browse_mode")]
    mode: String,
    #[serde(default)]
    q: Option<String>,
    #[serde(default = "default_browse_sort")]
    sort: String,
    #[serde(default = "default_browse_category")]
    category: String,
}

fn default_browse_mode() -> String {
    "smart".to_string()
}

fn default_browse_sort() -> String {
    "name".to_string()
}

fn default_browse_category() -> String {
    "all".to_string()
}

#[utoipa::path(get, path = "/api/v1/libraries/{id}/browse", responses((status = 200, body = BrowseResponse)))]
async fn browse_library(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<BrowseQuery>,
) -> ApiResult<Json<BrowseResponse>> {
    let res = state
        .db
        .browse_library(
            &user,
            &id,
            &q.path,
            &q.mode,
            q.q.as_deref(),
            &q.sort,
            &q.category,
        )
        .await?;
    Ok(Json(res))
}

async fn library_folder_tree(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<FolderTreeNode>>> {
    let tree = state.db.get_folder_tree(&user, &id).await?;
    Ok(Json(tree))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    #[serde(default = "default_search_limit")]
    limit: i64,
}

fn default_search_limit() -> i64 {
    40
}

#[utoipa::path(get, path = "/api/v1/search", responses((status = 200, body = Vec<MediaItemSummary>)))]
async fn search_media(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<Vec<MediaItemSummary>>> {
    if q.q.trim().is_empty() {
        return Ok(Json(vec![]));
    }
    let items = state
        .db
        .search_items(&user, &q.q, q.limit.clamp(1, 100))
        .await?;
    Ok(Json(items))
}

#[utoipa::path(get, path = "/api/v1/items/{id}", responses((status = 200, body = MediaItemDetail)))]
async fn get_item_detail(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<MediaItemDetail>> {
    // Live-refresh sidecar external subtitles from the video's directory on playback open
    // so newly added/renamed/removed subtitle files work immediately without a full library scan.
    if let Ok((source_path, is_bluray)) = state.db.get_item_sync_info_for_user(&user, &id).await {
        let path_buf = PathBuf::from(source_path);
        if let Ok(external_subs) = tokio::task::spawn_blocking(move || {
            prism_scanner::discover_external_subtitles_for_item(&path_buf, is_bluray)
        })
        .await
        {
            let _ = state.db.sync_external_subtitles(&id, &external_subs).await;
        }
    }

    let detail = state.db.get_item_detail_for_user(&user, &id).await?;
    Ok(Json(detail))
}

async fn get_item_thumb(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let (_source, thumb_key) = state.db.get_item_source_path_for_user(&user, &id).await?;
    let Some(key) = thumb_key else {
        return Err(ApiError(PrismError::NotFound(
            "thumbnail not available".to_string(),
        )));
    };
    let thumb_path = state.config.thumbs_dir().join(key);
    let bytes = tokio::fs::read(&thumb_path)
        .await
        .map_err(|_| ApiError(PrismError::NotFound("thumbnail file missing".to_string())))?;

    let mut resp = bytes.into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(resp)
}

#[derive(Deserialize, Default)]
struct DirectStreamQuery {
    #[serde(default)]
    download: bool,
}

async fn stream_direct(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<DirectStreamQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let (source_path, file_name) = state.db.get_item_download_info_for_user(&user, &id).await?;
    info!(
        user = %user.username,
        item_id = %id,
        download = q.download,
        "direct play stream requested"
    );
    let mut resp = serve_media_file(&PathBuf::from(source_path), &headers).await?;
    if q.download {
        let header_val = build_content_disposition(&file_name);
        if let Ok(hv) = HeaderValue::from_str(&header_val) {
            resp.headers_mut().insert(CONTENT_DISPOSITION, hv);
        }
    }
    Ok(resp)
}

fn build_content_disposition(file_name: &str) -> String {
    let ascii_fallback: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let fallback = if ascii_fallback.trim().is_empty() {
        "video".to_string()
    } else {
        ascii_fallback.replace('"', "")
    };
    let mut encoded = String::with_capacity(file_name.len() * 2);
    for b in file_name.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
            encoded.push(c);
        } else {
            encoded.push_str(&format!("%{:02X}", b));
        }
    }
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

// ---------------- Per-User Media Groups ----------------

async fn list_groups(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<MediaGroup>>> {
    Ok(Json(state.db.list_groups_for_user(&user).await?))
}

async fn list_group_memberships(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
) -> ApiResult<Json<GroupMembershipsResponse>> {
    Ok(Json(state.db.get_user_group_memberships(&user).await?))
}

#[derive(Deserialize)]
struct GroupPayload {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    hide_from_continue_watching: Option<bool>,
}

async fn create_group(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(req): Json<GroupPayload>,
) -> ApiResult<Json<MediaGroup>> {
    let group = state
        .db
        .create_group(
            &user,
            &req.name,
            req.description.as_deref(),
            req.hide_from_continue_watching.unwrap_or(false),
        )
        .await?;
    Ok(Json(group))
}

async fn update_group(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<GroupPayload>,
) -> ApiResult<Json<MediaGroup>> {
    let group = state
        .db
        .update_group(
            &user,
            &id,
            &req.name,
            req.description.as_deref(),
            req.hide_from_continue_watching,
        )
        .await?;
    Ok(Json(group))
}

async fn delete_group(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    state.db.delete_group(&user, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct GroupItemsQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default = "default_group_sort")]
    sort: String,
}

fn default_group_sort() -> String {
    "recent".to_string()
}

async fn list_group_items(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<GroupItemsQuery>,
) -> ApiResult<Json<GroupItemsResponse>> {
    let res = state
        .db
        .list_group_items(&user, &id, q.q.as_deref(), &q.sort)
        .await?;
    Ok(Json(res))
}

#[derive(Deserialize)]
struct AddGroupItemsRequest {
    media_item_ids: Vec<String>,
}

async fn add_group_items(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<AddGroupItemsRequest>,
) -> ApiResult<Json<MediaGroup>> {
    let group = state
        .db
        .add_items_to_group(&user, &id, &req.media_item_ids)
        .await?;
    Ok(Json(group))
}

#[derive(Deserialize)]
struct FolderGroupTarget {
    library_id: String,
    folder_path: String,
}

async fn add_group_folder(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<FolderGroupTarget>,
) -> ApiResult<Json<MediaGroup>> {
    let group = state
        .db
        .add_folder_to_group(&user, &id, &req.library_id, &req.folder_path)
        .await?;
    Ok(Json(group))
}

async fn remove_group_folder(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<FolderGroupTarget>,
) -> ApiResult<StatusCode> {
    state
        .db
        .remove_folder_from_group(&user, &id, &q.library_id, &q.folder_path)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_folder_groups(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Query(q): Query<FolderGroupTarget>,
) -> ApiResult<Json<Vec<String>>> {
    let ids = state
        .db
        .get_folder_group_ids(&user, &q.library_id, &q.folder_path)
        .await?;
    Ok(Json(ids))
}

async fn remove_group_item(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path((id, item_id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    state
        .db
        .remove_item_from_group(&user, &id, &item_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_item_groups(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<String>>> {
    let ids = state.db.get_item_group_ids(&user, &id).await?;
    Ok(Json(ids))
}

// ---------------- Progress & Preferences ----------------

#[derive(Deserialize, ToSchema)]
struct SaveProgressRequest {
    position_ms: i64,
    duration_ms: i64,
    #[serde(default)]
    completed: bool,
    subtitle_offset_ms: Option<i64>,
    preferred_audio_track: Option<i32>,
    preferred_sub_id: Option<String>,
}

#[utoipa::path(
    put,
    path = "/api/v1/progress/{item_id}",
    request_body = SaveProgressRequest,
    responses((status = 200, body = WatchProgress))
)]
async fn save_progress(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    Json(req): Json<SaveProgressRequest>,
) -> ApiResult<Json<WatchProgress>> {
    let progress = state
        .db
        .save_watch_progress(
            &user,
            &item_id,
            req.position_ms,
            req.duration_ms,
            req.completed,
            req.subtitle_offset_ms,
            req.preferred_audio_track,
            req.preferred_sub_id,
        )
        .await?;
    Ok(Json(progress))
}

async fn clear_progress(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
) -> ApiResult<StatusCode> {
    state.db.clear_watch_progress(&user, &item_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/continue-watching", responses((status = 200, body = Vec<MediaItemSummary>)))]
async fn list_continue_watching(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<MediaItemSummary>>> {
    Ok(Json(state.db.list_continue_watching(&user, 20).await?))
}

#[utoipa::path(get, path = "/api/v1/preferences", responses((status = 200)))]
async fn get_preferences(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(state.db.get_user_preferences(&user.id).await?))
}

#[utoipa::path(put, path = "/api/v1/preferences", responses((status = 200)))]
async fn set_preferences(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(prefs): Json<serde_json::Value>,
) -> ApiResult<Json<serde_json::Value>> {
    Ok(Json(state.db.set_user_preferences(&user.id, &prefs).await?))
}

// ---------------- Live SSE Events ----------------

async fn sse_events(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.job_events.subscribe();
    let db = state.db.clone();
    let stream = BroadcastStream::new(rx).filter_map(move |msg| {
        let user = user.clone();
        let db = db.clone();
        async move {
            let Ok(job) = msg else {
                return None;
            };
            let allowed = db
                .user_can_access_library(&user, &job.library_id)
                .await
                .unwrap_or(false);
            if !allowed {
                return None;
            }
            let json = serde_json::to_string(&job).ok()?;
            Some(Ok(Event::default().event("job").data(json)))
        }
    });

    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
