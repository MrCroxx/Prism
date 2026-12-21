use std::io::SeekFrom;
use std::path::Path;

use axum::body::Body;
use axum::http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use prism_core::PrismError;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::error::{ApiError, ApiResult};

/// Serves a media file with full HTTP Byte-Range (`206 Partial Content` + `Accept-Ranges: bytes`)
/// compliance — required by Safari and mobile browsers for seeking and Direct Play.
pub async fn serve_media_file(path: &Path, headers: &HeaderMap) -> ApiResult<Response> {
    serve_file_with_range(path, headers, guess_media_mime(path), "private, no-transform").await
}

/// Serves an arbitrary file (e.g. HLS fMP4 init/segment or direct media) with full HTTP Byte-Range support.
pub async fn serve_file_with_range(
    path: &Path,
    headers: &HeaderMap,
    mime: &'static str,
    cache_control: &'static str,
) -> ApiResult<Response> {
    let mut file = File::open(path).await.map_err(|e| {
        ApiError(PrismError::NotFound(format!(
            "media file unavailable: {e}"
        )))
    })?;
    let file_size = file
        .metadata()
        .await
        .map_err(|e| ApiError(PrismError::Io(e)))?
        .len();

    if let Some(range_header) = headers.get(RANGE).and_then(|v| v.to_str().ok()) {
        if let Some((start, end)) = parse_byte_range(range_header, file_size) {
            let chunk_len = end - start + 1;
            file.seek(SeekFrom::Start(start))
                .await
                .map_err(|e| ApiError(PrismError::Io(e)))?;

            let stream = ReaderStream::with_capacity(file.take(chunk_len), 256 * 1024);
            let mut resp = Response::new(Body::from_stream(stream));
            *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
            let h = resp.headers_mut();
            h.insert(CONTENT_TYPE, HeaderValue::from_str(mime).unwrap());
            h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            h.insert(
                CONTENT_LENGTH,
                HeaderValue::from_str(&chunk_len.to_string()).unwrap(),
            );
            h.insert(
                CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes {start}-{end}/{file_size}")).unwrap(),
            );
            h.insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
            return Ok(resp);
        } else {
            let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            resp.headers_mut().insert(
                CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{file_size}")).unwrap(),
            );
            return Ok(resp);
        }
    }

    let stream = ReaderStream::with_capacity(file, 256 * 1024);
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_str(mime).unwrap());
    h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&file_size.to_string()).unwrap(),
    );
    h.insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    Ok(resp)
}

fn parse_byte_range(range: &str, file_size: u64) -> Option<(u64, u64)> {
    if file_size == 0 {
        return None;
    }
    let spec = range.strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;

    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = file_size.saturating_sub(suffix);
        Some((start, file_size - 1))
    } else {
        let start: u64 = start_s.parse().ok()?;
        if start >= file_size {
            return None;
        }
        let end = if end_s.is_empty() {
            file_size - 1
        } else {
            end_s.parse::<u64>().ok()?.min(file_size - 1)
        };
        if end < start {
            return None;
        }
        Some((start, end))
    }
}

fn guess_media_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("mkv") => "video/x-matroska",
        Some("ts" | "m2ts" | "mts") => "video/mp2t",
        Some("avi") => "video/x-msvideo",
        _ => "application/octet-stream",
    }
}
