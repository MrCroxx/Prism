use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use prism_core::PrismError;
use serde::Serialize;
use utoipa::ToSchema;

#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorBody {
    pub error: String,
    pub code: String,
}

#[derive(Debug)]
pub struct ApiError(pub PrismError);

impl From<PrismError> for ApiError {
    fn from(e: PrismError) -> Self {
        Self(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code) = match &self.0 {
            PrismError::Unauthorized(_) => (StatusCode::UNAUTHORIZED, "unauthorized"),
            PrismError::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden"),
            PrismError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
            PrismError::Gone(_) => (StatusCode::GONE, "gone"),
            PrismError::BadRequest(_) => (StatusCode::BAD_REQUEST, "bad_request"),
            PrismError::Conflict(_) => (StatusCode::CONFLICT, "conflict"),
            PrismError::Config(_)
            | PrismError::Db(_)
            | PrismError::Migration(_)
            | PrismError::Io(_)
            | PrismError::Json(_)
            | PrismError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
        };

        let body = ErrorBody {
            error: self.0.to_string(),
            code: code.to_string(),
        };
        (status, Json(body)).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
