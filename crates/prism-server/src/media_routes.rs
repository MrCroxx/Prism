use std::collections::HashMap;
use std::path::PathBuf;

use axum::extract::{Multipart, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use prism_core::models::{
    JobRecord, LibraryKind, MediaItemSummary, MetadataCandidate, SubtitleTrack,
};
use prism_core::PrismError;
use prism_media::{
    build_vobsub_bundle, convert_subtitle_to_webvtt, decide_playback, decode_subtitle_text,
    ensure_extracted_fonts, ensure_trickplay, extract_subtitle_window, find_companion_idx,
    find_system_cjk_font, merge_subtitles_to_webvtt, slice_pgs_sup_window, subtitle_output_spec,
    trickplay_sprite_path, BurnSubtitleSpec, ClientCapabilities, PlayMethod, PlaybackDecision,
    SubtitleExtractJob, TrickplayManifest,
};
use prism_metadata::providers::{search_bangumi, search_tmdb, ProviderConfig};
use serde::{Deserialize, Serialize};
use tracing::info;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser};
use crate::error::{ApiError, ApiResult};
use crate::jobs::JobKind;
use crate::state::AppState;
use crate::stream::serve_file_with_range;

pub fn media_router() -> Router<AppState> {
    Router::new()
        // Playback negotiation & on-demand CMAF HLS sessions
        .route("/api/v1/playback/{item_id}/plan", post(plan_playback))
        .route("/api/v1/hls/{session_id}/{file_name}", get(serve_hls_file))
        .route("/api/v1/sessions/{session_id}", delete(stop_session))
        // Subtitles & embedded/fallback fonts (zero video burn-in)
        .route("/api/v1/subtitles/{sub_id}", get(get_subtitle_content))
        .route(
            "/api/v1/items/{item_id}/subtitles/upload",
            post(upload_subtitle),
        )
        .route("/api/v1/items/{item_id}/fonts", get(list_item_fonts))
        .route(
            "/api/v1/items/{item_id}/fonts/{font_name}",
            get(get_item_font),
        )
        .route("/api/v1/system/fallback-font", get(get_fallback_font))
        // Trickplay sprite previews
        .route("/api/v1/items/{item_id}/trickplay", get(get_trickplay))
        .route(
            "/api/v1/items/{item_id}/trickplay/sprite.jpg",
            get(get_trickplay_sprite),
        )
        // Metadata artwork (from /data/metadata/posters)
        .route("/api/v1/items/{item_id}/poster", get(get_item_poster))
        .route("/api/v1/items/{item_id}/backdrop", get(get_item_backdrop))
        // Restraint-first metadata scraping, review queue & manual identify
        .route(
            "/api/v1/admin/libraries/{id}/scrape",
            post(admin_scrape_library),
        )
        .route(
            "/api/v1/admin/metadata/pending",
            get(admin_list_pending_metadata),
        )
        .route("/api/v1/admin/metadata/search", get(admin_search_metadata))
        .route(
            "/api/v1/admin/items/{id}/metadata/match",
            post(admin_match_item),
        )
        .route(
            "/api/v1/admin/items/{id}/metadata/unmatch",
            post(admin_unmatch_item),
        )
        // Custom bilingual naming & version notes (item-level & folder-level)
        .route(
            "/api/v1/admin/items/{id}/naming",
            put(admin_update_item_naming),
        )
        .route("/api/v1/admin/folders/naming", put(admin_update_folder_naming))
        // Server settings (TMDB key, Bangumi token, HW mode override)
        .route(
            "/api/v1/admin/settings",
            get(admin_get_settings).put(admin_update_settings),
        )
}

#[derive(Serialize, ToSchema)]
pub struct PlaybackPlanResponse {
    pub play_method: PlayMethod,
    pub stream_url: String,
    pub session_id: Option<String>,
    pub start_offset_secs: f64,
    pub decision: PlaybackDecision,
}

async fn plan_playback(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    Json(caps): Json<ClientCapabilities>,
) -> ApiResult<Json<PlaybackPlanResponse>> {
    let detail = state.db.get_item_detail_for_user(&user, &item_id).await?;
    let (source_path, _) = state
        .db
        .get_item_source_path_for_user(&user, &item_id)
        .await?;
    let hw = state.hw.read().await.clone();

    let decision = decide_playback(&detail, &caps, &hw);
    let start_offset = caps.start_time_secs.unwrap_or(0.0).max(0.0);

    if decision.play_method == PlayMethod::DirectPlay {
        return Ok(Json(PlaybackPlanResponse {
            play_method: PlayMethod::DirectPlay,
            stream_url: format!("/api/v1/stream/{item_id}/direct"),
            session_id: None,
            start_offset_secs: 0.0,
            decision,
        }));
    }

    let source_buf = PathBuf::from(&source_path);
    let burn_sub = if let Some(ref burn_id) = caps.burn_sub_id {
        if !burn_id.trim().is_empty() {
            resolve_burn_subtitle(
                &state,
                &user,
                &item_id,
                &source_buf,
                burn_id.trim(),
                caps.burn_sub_offset_ms.unwrap_or(0),
            )
            .await?
        } else {
            None
        }
    } else {
        None
    };

    let started = state
        .transcoder
        .start_session(
            user.id.clone(),
            item_id.clone(),
            &source_buf,
            start_offset,
            decision.clone(),
            &hw,
            burn_sub,
        )
        .await?;

    Ok(Json(PlaybackPlanResponse {
        play_method: decision.play_method,
        stream_url: format!("/api/v1/hls/{}/index.m3u8", started.session_id),
        session_id: Some(started.session_id),
        start_offset_secs: started.start_offset_secs,
        decision,
    }))
}

async fn resolve_burn_subtitle(
    state: &AppState,
    user: &prism_core::models::User,
    item_id: &str,
    source_path: &PathBuf,
    sub_id: &str,
    offset_ms: i64,
) -> ApiResult<Option<BurnSubtitleSpec>> {
    let (_, track, file_path) = state.db.get_subtitle_for_user(user, sub_id).await?;
    if track.media_item_id != item_id {
        return Err(ApiError(PrismError::BadRequest(
            "subtitle track does not belong to this media item".to_string(),
        )));
    }

    let codec_lower = track.codec.to_lowercase();
    let is_bitmap = matches!(
        codec_lower.as_str(),
        "hdmv_pgs_subtitle" | "pgssub" | "sup" | "dvd_subtitle" | "vobsub"
    );

    if is_bitmap {
        if track.source == "embedded" {
            let stream_index = track.stream_index.ok_or_else(|| {
                ApiError(PrismError::Internal(
                    "embedded subtitle missing stream_index".to_string(),
                ))
            })?;
            return Ok(Some(BurnSubtitleSpec::BitmapEmbedded {
                stream_index,
                offset_ms,
            }));
        }
        let raw_path = PathBuf::from(file_path.ok_or_else(|| {
            ApiError(PrismError::NotFound("subtitle path missing".to_string()))
        })?);
        let input_path = if codec_lower == "vobsub" {
            find_companion_idx(&raw_path).unwrap_or(raw_path)
        } else {
            raw_path
        };
        return Ok(Some(BurnSubtitleSpec::BitmapExternal {
            path: input_path,
            offset_ms,
        }));
    }

    // Text subtitle (ASS/SSA/SRT/VTT)
    let sub_path = if track.source == "embedded" {
        let stream_index = track.stream_index.ok_or_else(|| {
            ApiError(PrismError::Internal(
                "embedded subtitle missing stream_index".to_string(),
            ))
        })?;
        let jobs: Vec<SubtitleExtractJob> = state
            .db
            .list_embedded_subtitles_for_item(item_id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| {
                Some(SubtitleExtractJob {
                    sub_id: t.id,
                    stream_index: t.stream_index?,
                    codec: t.codec,
                })
            })
            .collect();
        let (p, _) = state
            .subtitles
            .ensure_extracted_all(
                item_id,
                source_path,
                &state.config.subtitles_dir().join(item_id),
                &jobs,
                &track.id,
                stream_index,
                &track.codec,
            )
            .await?;
        p
    } else {
        PathBuf::from(file_path.ok_or_else(|| {
            ApiError(PrismError::NotFound("subtitle path missing".to_string()))
        })?)
    };

    if codec_lower == "ass" || codec_lower == "ssa" {
        let _ = ensure_extracted_fonts(source_path, &state.config.fonts_dir(), item_id).await;
        let fonts_dir = state.config.fonts_dir().join(item_id);
        return Ok(Some(BurnSubtitleSpec::TextAss {
            path: sub_path,
            fonts_dir: fonts_dir.is_dir().then_some(fonts_dir),
            offset_ms,
        }));
    }

    Ok(Some(BurnSubtitleSpec::TextSrtVtt {
        path: sub_path,
        offset_ms,
    }))
}

async fn serve_hls_file(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path((session_id, file_name)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let target = state
        .transcoder
        .get_session_file(&session_id, &user.id, &file_name)
        .await?;

    let content_type = if file_name.ends_with(".m3u8") {
        "application/vnd.apple.mpegurl"
    } else if file_name.ends_with(".mp4") {
        "video/mp4"
    } else if file_name.ends_with(".m4s") {
        "video/iso.segment"
    } else {
        "application/octet-stream"
    };

    let cache_ctrl = if file_name.ends_with(".m3u8") {
        "no-store"
    } else {
        "private, max-age=3600"
    };

    // Binary HLS assets (init.mp4 / .m4s) support full HTTP Byte-Range for iOS Safari native HLS
    if !file_name.ends_with(".m3u8") {
        return serve_file_with_range(&target, &headers, content_type, cache_ctrl).await;
    }

    let bytes = tokio::fs::read(&target)
        .await
        .map_err(|_| ApiError(PrismError::NotFound("HLS segment unavailable".to_string())))?;

    let mut resp = bytes.into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(cache_ctrl));
    Ok(resp)
}

async fn stop_session(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> StatusCode {
    state
        .transcoder
        .stop_session_for_user(&session_id, &user.id)
        .await;
    StatusCode::NO_CONTENT
}

// ---------------- Subtitles & Fonts ----------------

const HEADER_SUB_COMPLETE: HeaderName = HeaderName::from_static("x-prism-subtitle-complete");

#[derive(Deserialize, Default)]
struct SubtitleQuery {
    format: Option<String>,
    offset_ms: Option<i64>,
    secondary_id: Option<String>,
    window_start: Option<f64>,
    window_secs: Option<f64>,
}

async fn get_subtitle_content(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(sub_id): Path<String>,
    Query(query): Query<SubtitleQuery>,
) -> ApiResult<Response> {
    let (source_path, track, file_path) = state.db.get_subtitle_for_user(&user, &sub_id).await?;
    let codec_lower = track.codec.to_lowercase();
    let want_vtt = query
        .format
        .as_deref()
        .map(|f| f.eq_ignore_ascii_case("vtt"))
        .unwrap_or(false);

    if track.source == "embedded" {
        let stream_index = track.stream_index.ok_or_else(|| {
            ApiError(PrismError::Internal(
                "embedded subtitle missing stream_index".to_string(),
            ))
        })?;
        let source_buf = PathBuf::from(&source_path);
        let cache_dir = state.config.subtitles_dir().join(&track.media_item_id);
        let (ext, _, _, ct) = subtitle_output_spec(&track.codec);
        let cached_dest = cache_dir.join(format!("{}.{ext}", track.id));

        // Fast-start time-window path: returns subtitles around the current playhead in <1s
        // (slicing huge cached 30-50MB PGS files in RAM or fast-seeking uncached MKVs via -ss/-to)
        // while kicking off single-pass background caching of all embedded tracks.
        if let Some(raw_start) = query.window_start {
            if !want_vtt && raw_start.is_finite() {
                let w_start = raw_start.max(0.0);
                let w_secs = query.window_secs.unwrap_or(240.0).clamp(30.0, 900.0);

                if cached_dest.exists() {
                    if ext == "sup" {
                        let bytes = tokio::fs::read(&cached_dest).await.map_err(|_| {
                            ApiError(PrismError::NotFound("subtitle file unavailable".to_string()))
                        })?;
                        if bytes.len() > 512 * 1024 {
                            let sliced = slice_pgs_sup_window(&bytes, w_start, w_start + w_secs);
                            let mut resp = sliced.into_response();
                            resp.headers_mut()
                                .insert(CONTENT_TYPE, HeaderValue::from_static(ct));
                            resp.headers_mut().insert(
                                CACHE_CONTROL,
                                HeaderValue::from_static("private, max-age=3600"),
                            );
                            resp.headers_mut()
                                .insert(HEADER_SUB_COMPLETE, HeaderValue::from_static("0"));
                            return Ok(resp);
                        }
                    }
                    // Small cached tracks (.ass, .vtt, small .sup) fall through to return complete file immediately
                } else {
                    // Kick off deduplicated single-pass full extraction in the background
                    let bg_extractor = state.subtitles.clone();
                    let bg_db = state.db.clone();
                    let bg_item_id = track.media_item_id.clone();
                    let bg_source = source_buf.clone();
                    let bg_cache = cache_dir.clone();
                    let bg_sub_id = track.id.clone();
                    let bg_codec = track.codec.clone();
                    tokio::spawn(async move {
                        let jobs: Vec<SubtitleExtractJob> = bg_db
                            .list_embedded_subtitles_for_item(&bg_item_id)
                            .await
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|t| {
                                Some(SubtitleExtractJob {
                                    sub_id: t.id,
                                    stream_index: t.stream_index?,
                                    codec: t.codec,
                                })
                            })
                            .collect();
                        let _ = bg_extractor
                            .ensure_extracted_all(
                                &bg_item_id,
                                &bg_source,
                                &bg_cache,
                                &jobs,
                                &bg_sub_id,
                                stream_index,
                                &bg_codec,
                            )
                            .await;
                    });

                    // Serve fast-window slice immediately (~0.15-1.0s)
                    if let Ok((window_bytes, win_ct)) = extract_subtitle_window(
                        &source_buf,
                        stream_index,
                        &track.codec,
                        w_start,
                        w_secs,
                    )
                    .await
                    {
                        let mut resp = window_bytes.into_response();
                        resp.headers_mut()
                            .insert(CONTENT_TYPE, HeaderValue::from_static(win_ct));
                        resp.headers_mut()
                            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
                        resp.headers_mut()
                            .insert(HEADER_SUB_COMPLETE, HeaderValue::from_static("0"));
                        return Ok(resp);
                    }
                }
            }
        }
    }

    let (target_path, content_type) = if track.source == "embedded" {
        let stream_index = track.stream_index.ok_or_else(|| {
            ApiError(PrismError::Internal(
                "embedded subtitle missing stream_index".to_string(),
            ))
        })?;
        let jobs: Vec<SubtitleExtractJob> = state
            .db
            .list_embedded_subtitles_for_item(&track.media_item_id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| {
                Some(SubtitleExtractJob {
                    sub_id: t.id,
                    stream_index: t.stream_index?,
                    codec: t.codec,
                })
            })
            .collect();
        state
            .subtitles
            .ensure_extracted_all(
                &track.media_item_id,
                &PathBuf::from(source_path),
                &state.config.subtitles_dir().join(&track.media_item_id),
                &jobs,
                &track.id,
                stream_index,
                &track.codec,
            )
            .await?
    } else {
        let p = PathBuf::from(file_path.ok_or_else(|| {
            ApiError(PrismError::NotFound("subtitle path missing".to_string()))
        })?);
        let ct = match codec_lower.as_str() {
            "sup" | "vobsub" | "dvd_subtitle" | "pgssub" | "hdmv_pgs_subtitle" => {
                "application/octet-stream"
            }
            "vtt" => "text/vtt; charset=utf-8",
            _ => "text/plain; charset=utf-8",
        };
        (p, ct)
    };

    let bytes = tokio::fs::read(&target_path)
        .await
        .map_err(|_| ApiError(PrismError::NotFound("subtitle file unavailable".to_string())))?;

    let cache_control = if track.source == "external" {
        "private, no-cache"
    } else {
        "private, max-age=86400"
    };

    // VobSub (`.idx` + `.sub`): bundle companion `.idx` + `.sub` + track index into a single binary payload
    if codec_lower == "vobsub" {
        let idx_path = find_companion_idx(&target_path).ok_or_else(|| {
            ApiError(PrismError::NotFound(
                "companion VobSub .idx file unavailable".to_string(),
            ))
        })?;
        let idx_bytes = tokio::fs::read(&idx_path).await.map_err(|_| {
            ApiError(PrismError::NotFound(
                "companion VobSub .idx file unreadable".to_string(),
            ))
        })?;
        let track_idx = track.stream_index.unwrap_or(0).max(0) as u32;
        let bundle = build_vobsub_bundle(track_idx, &idx_bytes, &bytes);
        let mut resp = bundle.into_response();
        resp.headers_mut().insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
        resp.headers_mut()
            .insert(HEADER_SUB_COMPLETE, HeaderValue::from_static("1"));
        return Ok(resp);
    }

    let is_bitmap_sub = matches!(
        codec_lower.as_str(),
        "sup" | "pgssub" | "hdmv_pgs_subtitle" | "dvd_subtitle"
    );

    if !is_bitmap_sub {
        let decoded = decode_subtitle_text(&bytes, track.language.as_deref());
        if want_vtt {
            let offset_ms = query.offset_ms.unwrap_or(0);
            let vtt = if let Some(sec_id) = query
                .secondary_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != sub_id)
            {
                if let Ok((sec_src, sec_track, sec_fp)) =
                    state.db.get_subtitle_for_user(&user, sec_id).await
                {
                    let sec_path = if sec_track.source == "embedded" {
                        if let Some(si) = sec_track.stream_index {
                            let jobs: Vec<SubtitleExtractJob> = state
                                .db
                                .list_embedded_subtitles_for_item(&sec_track.media_item_id)
                                .await
                                .unwrap_or_default()
                                .into_iter()
                                .filter_map(|t| {
                                    Some(SubtitleExtractJob {
                                        sub_id: t.id,
                                        stream_index: t.stream_index?,
                                        codec: t.codec,
                                    })
                                })
                                .collect();
                            state
                                .subtitles
                                .ensure_extracted_all(
                                    &sec_track.media_item_id,
                                    &PathBuf::from(sec_src),
                                    &state.config.subtitles_dir().join(&sec_track.media_item_id),
                                    &jobs,
                                    &sec_track.id,
                                    si,
                                    &sec_track.codec,
                                )
                                .await
                                .ok()
                                .map(|(p, _)| p)
                        } else {
                            None
                        }
                    } else {
                        sec_fp.map(PathBuf::from)
                    };
                    if let Some(sp) = sec_path {
                        if let Ok(sec_bytes) = tokio::fs::read(&sp).await {
                            let sec_decoded =
                                decode_subtitle_text(&sec_bytes, sec_track.language.as_deref());
                            merge_subtitles_to_webvtt(
                                &decoded,
                                &track.codec,
                                &sec_decoded,
                                &sec_track.codec,
                                offset_ms,
                            )
                        } else {
                            convert_subtitle_to_webvtt(&decoded, &track.codec, offset_ms)
                        }
                    } else {
                        convert_subtitle_to_webvtt(&decoded, &track.codec, offset_ms)
                    }
                } else {
                    convert_subtitle_to_webvtt(&decoded, &track.codec, offset_ms)
                }
            } else {
                convert_subtitle_to_webvtt(&decoded, &track.codec, offset_ms)
            };
            let mut resp = vtt.into_response();
            resp.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static("text/vtt; charset=utf-8"),
            );
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
            resp.headers_mut()
                .insert(HEADER_SUB_COMPLETE, HeaderValue::from_static("1"));
            return Ok(resp);
        }

        let mut resp = decoded.into_response();
        resp.headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
        resp.headers_mut()
            .insert(HEADER_SUB_COMPLETE, HeaderValue::from_static("1"));
        return Ok(resp);
    }

    let mut resp = bytes.into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    resp.headers_mut()
        .insert(HEADER_SUB_COMPLETE, HeaderValue::from_static("1"));
    Ok(resp)
}

async fn upload_subtitle(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Json<SubtitleTrack>> {
    // Verify ACL first
    let _ = state
        .db
        .get_item_source_path_for_user(&user, &item_id)
        .await?;

    let mut file_name = "uploaded.srt".to_string();
    let mut data: Option<Vec<u8>> = None;
    let mut language: Option<String> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError(PrismError::BadRequest(format!("multipart error: {e}"))))?
    {
        match field.name() {
            Some("file") => {
                if let Some(name) = field.file_name() {
                    file_name = name.to_string();
                }
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError(PrismError::BadRequest(format!("read failed: {e}"))))?;
                if bytes.len() > 25 * 1024 * 1024 {
                    return Err(ApiError(PrismError::BadRequest(
                        "subtitle file exceeds 25MB limit".to_string(),
                    )));
                }
                data = Some(bytes.to_vec());
            }
            Some("language") => {
                if let Ok(txt) = field.text().await {
                    if !txt.trim().is_empty() {
                        language = Some(txt.trim().to_string());
                    }
                }
            }
            _ => {}
        }
    }

    let bytes = data.ok_or_else(|| {
        ApiError(PrismError::BadRequest(
            "missing 'file' field in multipart upload".to_string(),
        ))
    })?;

    let ext = PathBuf::from(&file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| "srt".to_string());
    if !matches!(ext.as_str(), "ass" | "ssa" | "srt" | "vtt" | "sup" | "sub") {
        return Err(ApiError(PrismError::BadRequest(
            "supported subtitle formats: .ass, .ssa, .srt, .vtt, .sup, .sub".to_string(),
        )));
    }
    if ext == "sub" && prism_scanner::parser::looks_like_binary_sub(&bytes) {
        return Err(ApiError(PrismError::BadRequest(
            "binary VobSub .sub requires its paired .idx file in the video folder; text .sub (MicroDVD/SubViewer) can be uploaded directly".to_string(),
        )));
    }

    // Store strictly inside Prism's `/data/subtitles/uploads/`, NEVER inside RO media folders
    let uploads_dir = state.config.subtitles_dir().join("uploads").join(&item_id);
    tokio::fs::create_dir_all(&uploads_dir)
        .await
        .map_err(|e| ApiError(PrismError::Io(e)))?;
    let stored_name = format!("{}.{ext}", Uuid::new_v4());
    let stored_path = uploads_dir.join(&stored_name);
    tokio::fs::write(&stored_path, &bytes)
        .await
        .map_err(|e| ApiError(PrismError::Io(e)))?;

    let track = state
        .db
        .add_uploaded_subtitle(
            &user,
            &item_id,
            &stored_path.to_string_lossy(),
            &ext,
            language.as_deref(),
            Some(&file_name),
        )
        .await?;

    Ok(Json(track))
}

#[derive(Serialize)]
struct FontsListResponse {
    fonts: Vec<String>,
    fallback_url: Option<String>,
}

async fn list_item_fonts(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
) -> ApiResult<Json<FontsListResponse>> {
    let (source_path, _) = state
        .db
        .get_item_source_path_for_user(&user, &item_id)
        .await?;
    let files = ensure_extracted_fonts(
        &PathBuf::from(source_path),
        &state.config.fonts_dir(),
        &item_id,
    )
    .await?;

    let fonts = files
        .into_iter()
        .map(|f| format!("/api/v1/items/{item_id}/fonts/{f}"))
        .collect();
    let fallback_url = find_system_cjk_font().map(|_| "/api/v1/system/fallback-font".to_string());

    Ok(Json(FontsListResponse {
        fonts,
        fallback_url,
    }))
}

async fn get_item_font(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path((item_id, font_name)): Path<(String, String)>,
) -> ApiResult<Response> {
    if font_name.contains('/') || font_name.contains('\\') || font_name.contains("..") {
        return Err(ApiError(PrismError::BadRequest(
            "invalid font name".to_string(),
        )));
    }
    let _ = state
        .db
        .get_item_source_path_for_user(&user, &item_id)
        .await?;
    let path = state.config.fonts_dir().join(&item_id).join(&font_name);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError(PrismError::NotFound("font not found".to_string())))?;

    let mut resp = bytes.into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=604800"),
    );
    Ok(resp)
}

async fn get_fallback_font(AuthUser(_): AuthUser) -> ApiResult<Response> {
    let path = find_system_cjk_font()
        .ok_or_else(|| ApiError(PrismError::NotFound("fallback font unavailable".to_string())))?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError(PrismError::NotFound("fallback font unreadable".to_string())))?;
    let mut resp = bytes.into_response();
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=604800"),
    );
    Ok(resp)
}

// ---------------- Trickplay ----------------

async fn get_trickplay(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
) -> ApiResult<Json<TrickplayManifest>> {
    let detail = state.db.get_item_detail_for_user(&user, &item_id).await?;
    let (source_path, _) = state
        .db
        .get_item_source_path_for_user(&user, &item_id)
        .await?;
    let dur = detail.summary.duration_ms.unwrap_or(600_000);
    let manifest = ensure_trickplay(
        &PathBuf::from(source_path),
        &state.config.trickplay_dir(),
        &item_id,
        dur,
    )
    .await?;
    Ok(Json(manifest))
}

async fn get_trickplay_sprite(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
) -> ApiResult<Response> {
    let _ = state
        .db
        .get_item_source_path_for_user(&user, &item_id)
        .await?;
    let sprite = trickplay_sprite_path(&state.config.trickplay_dir(), &item_id);
    let bytes = tokio::fs::read(&sprite)
        .await
        .map_err(|_| ApiError(PrismError::NotFound("trickplay sprite not ready".to_string())))?;
    let mut resp = bytes.into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(resp)
}

// ---------------- Metadata Artwork & Review ----------------

async fn get_item_poster(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
) -> ApiResult<Response> {
    let (poster_key, _) = state.db.get_item_artwork_for_user(&user, &item_id).await?;
    let key = poster_key
        .ok_or_else(|| ApiError(PrismError::NotFound("poster not available".to_string())))?;
    serve_jpeg(state.config.posters_dir().join(key)).await
}

async fn get_item_backdrop(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
) -> ApiResult<Response> {
    let (_, backdrop_key) = state.db.get_item_artwork_for_user(&user, &item_id).await?;
    let key = backdrop_key
        .ok_or_else(|| ApiError(PrismError::NotFound("backdrop not available".to_string())))?;
    serve_jpeg(state.config.posters_dir().join(key)).await
}

async fn serve_jpeg(path: PathBuf) -> ApiResult<Response> {
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError(PrismError::NotFound("artwork file missing".to_string())))?;
    let mut resp = bytes.into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(resp)
}

async fn admin_scrape_library(
    _admin: AdminUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<JobRecord>> {
    let lib = state
        .db
        .get_library_by_id(&id)
        .await?
        .ok_or_else(|| ApiError(PrismError::NotFound("library not found".to_string())))?;

    let job = state.jobs.enqueue(JobKind::Scrape, lib.id, lib.name).await;
    Ok(Json(job))
}

#[derive(Serialize)]
struct PendingReviewEntry {
    item: MediaItemSummary,
    candidates: Vec<MetadataCandidate>,
}

async fn admin_list_pending_metadata(
    _admin: AdminUser,
    State(state): State<AppState>,
) -> ApiResult<Json<Vec<PendingReviewEntry>>> {
    let list = state.db.list_pending_review_items().await?;
    Ok(Json(
        list.into_iter()
            .map(|(item, candidates)| PendingReviewEntry { item, candidates })
            .collect(),
    ))
}

#[derive(Deserialize)]
struct MetaSearchQuery {
    q: String,
    #[serde(default = "default_provider")]
    provider: String,
    year: Option<i32>,
}

fn default_provider() -> String {
    "tmdb".to_string()
}

async fn admin_search_metadata(
    _admin: AdminUser,
    State(state): State<AppState>,
    Query(q): Query<MetaSearchQuery>,
) -> ApiResult<Json<Vec<MetadataCandidate>>> {
    let settings = state.db.get_all_settings().await?;
    let provider_cfg = ProviderConfig::from_settings(&settings);
    let results = match q.provider.as_str() {
        "bangumi" => search_bangumi(&provider_cfg, &q.q, q.year).await?,
        _ => search_tmdb(&provider_cfg, &q.q, q.year, LibraryKind::Mixed).await?,
    };
    Ok(Json(results))
}

async fn admin_match_item(
    _admin: AdminUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(candidate): Json<MetadataCandidate>,
) -> ApiResult<StatusCode> {
    let settings = state.db.get_all_settings().await?;
    let provider_cfg = ProviderConfig::from_settings(&settings);
    prism_metadata::apply_candidate_with_config(
        &state.db,
        &state.config,
        &id,
        &candidate,
        Some(&provider_cfg),
    )
    .await?;
    info!(item_id = %id, title = %candidate.title, provider = %candidate.provider, "applied metadata match");
    Ok(StatusCode::NO_CONTENT)
}

async fn admin_unmatch_item(
    AdminUser(admin): AdminUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let detail = state.db.get_item_detail_for_user(&admin, &id).await?;
    let parsed = prism_core::naming::parse_media_name_with_context(
        &detail.summary.file_name,
        &detail.summary.dir_path,
    );
    state
        .db
        .reset_item_metadata(
            &id,
            &parsed.display_title,
            parsed.secondary_title.as_deref(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct UpdateItemNamingRequest {
    custom_title: Option<String>,
    custom_original_title: Option<String>,
    version_note: Option<String>,
}

async fn admin_update_item_naming(
    _admin: AdminUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateItemNamingRequest>,
) -> ApiResult<StatusCode> {
    state
        .db
        .update_item_naming(
            &id,
            req.custom_title.as_deref(),
            req.custom_original_title.as_deref(),
            req.version_note.as_deref(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct UpdateFolderNamingRequest {
    library_id: String,
    folder_path: String,
    custom_title: Option<String>,
    custom_original_title: Option<String>,
    version_note: Option<String>,
}

async fn admin_update_folder_naming(
    _admin: AdminUser,
    State(state): State<AppState>,
    Json(req): Json<UpdateFolderNamingRequest>,
) -> ApiResult<StatusCode> {
    state
        .db
        .update_folder_naming(
            &req.library_id,
            &req.folder_path,
            req.custom_title.as_deref(),
            req.custom_original_title.as_deref(),
            req.version_note.as_deref(),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------- Admin Server Settings ----------------

#[derive(Serialize, Deserialize)]
struct ServerSettingsPayload {
    tmdb_api_key: String,
    bangumi_token: String,
    metadata_language: String,
    hw_accel_mode: String,
    #[serde(default)]
    auth_bypass_cidrs: String,
}

async fn admin_get_settings(
    _admin: AdminUser,
    State(state): State<AppState>,
) -> ApiResult<Json<ServerSettingsPayload>> {
    let map: HashMap<String, String> = state.db.get_all_settings().await?;
    let cidrs = map
        .get("auth_bypass_cidrs")
        .cloned()
        .unwrap_or_else(|| state.config.auth_bypass_cidrs.clone());
    Ok(Json(ServerSettingsPayload {
        tmdb_api_key: map.get("tmdb_api_key").cloned().unwrap_or_default(),
        bangumi_token: map.get("bangumi_token").cloned().unwrap_or_default(),
        metadata_language: map
            .get("metadata_language")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "zh-CN".to_string()),
        hw_accel_mode: map
            .get("hw_accel_mode")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| state.config.hw_accel_mode.clone()),
        auth_bypass_cidrs: cidrs,
    }))
}

async fn admin_update_settings(
    _admin: AdminUser,
    State(state): State<AppState>,
    Json(req): Json<ServerSettingsPayload>,
) -> ApiResult<Json<ServerSettingsPayload>> {
    state
        .db
        .set_setting("tmdb_api_key", req.tmdb_api_key.trim())
        .await?;
    state
        .db
        .set_setting("bangumi_token", req.bangumi_token.trim())
        .await?;
    state
        .db
        .set_setting(
            "metadata_language",
            if req.metadata_language.trim().is_empty() {
                "zh-CN"
            } else {
                req.metadata_language.trim()
            },
        )
        .await?;

    let hw_mode = match req.hw_accel_mode.trim().to_lowercase().as_str() {
        "nvenc" | "vaapi" | "qsv" | "cpu" | "auto" => req.hw_accel_mode.trim().to_lowercase(),
        _ => "auto".to_string(),
    };
    state.db.set_setting("hw_accel_mode", &hw_mode).await?;

    let bypass_csv = req.auth_bypass_cidrs.trim().to_string();
    state
        .db
        .set_setting("auth_bypass_cidrs", &bypass_csv)
        .await?;
    *state.auth_bypass_cidrs.write().await = prism_core::CidrList::parse_csv(&bypass_csv);

    // Re-probe hardware profile immediately when mode changes
    let fresh = prism_media::hw::probe_hardware(&hw_mode).await;
    *state.hw.write().await = fresh;

    Ok(Json(ServerSettingsPayload {
        hw_accel_mode: hw_mode,
        auth_bypass_cidrs: bypass_csv,
        ..req
    }))
}
