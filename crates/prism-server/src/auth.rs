use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::request::Parts;
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use prism_core::models::{User, UserRole};
use prism_core::net::is_loopback_ip;
use prism_core::PrismError;
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::error::ApiError;
use crate::state::AppState;

pub const SESSION_COOKIE_NAME: &str = "prism_token";

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    pub role: String,
    pub exp: usize,
    pub iat: usize,
}

pub fn issue_token(user: &User, secret: &str) -> Result<String, PrismError> {
    let now = Utc::now();
    let exp = (now + Duration::days(30)).timestamp() as usize;
    let claims = Claims {
        sub: user.id.clone(),
        role: user.role.as_str().to_string(),
        iat: now.timestamp() as usize,
        exp,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| PrismError::Internal(format!("jwt encode failed: {e}")))
}

pub fn build_session_cookie(token: &str) -> String {
    format!(
        "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}",
        30 * 24 * 3600
    )
}

pub fn build_clear_cookie() -> String {
    format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0")
}

/// Extractor authenticating any logged-in user:
/// 1. Explicit `Authorization: Bearer` or `prism_token` cookie always takes precedence
///    (so you can still switch to an isolated standard user from a trusted LAN/Tailscale subnet).
/// 2. If no token is provided and the client IP matches configured `auth_bypass_cidrs`,
///    transparently authenticates as `auth_bypass_user` (or the primary admin).
pub struct AuthUser(pub User);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(token) = extract_token(parts) {
            if let Ok(decoded) = decode::<Claims>(
                &token,
                &DecodingKey::from_secret(state.config.jwt_secret.as_bytes()),
                &Validation::default(),
            ) {
                if let Some(user) = state
                    .db
                    .get_user_by_id(&decoded.claims.sub)
                    .await
                    .map_err(ApiError)?
                {
                    return Ok(AuthUser(user));
                }
            }
            // If an explicit invalid token was provided and client isn't bypassed, reject below
        }

        // Check CIDR-based auth bypass (LAN / Tailscale)
        if let Some(client_ip) = extract_client_ip(parts) {
            let bypassed = {
                let cidrs = state.auth_bypass_cidrs.read().await;
                cidrs.contains(client_ip)
            };
            if bypassed {
                let bypass_user = if let Some(ref uname) = state.config.auth_bypass_user {
                    state
                        .db
                        .get_user_by_username(uname)
                        .await
                        .map_err(ApiError)?
                        .map(|r| r.user)
                } else {
                    state.db.get_first_admin_user().await.map_err(ApiError)?
                };
                if let Some(user) = bypass_user {
                    debug!(ip = %client_ip, user = %user.username, "authenticated via CIDR bypass");
                    return Ok(AuthUser(user));
                }
            }
        }

        Err(ApiError(PrismError::Unauthorized(
            "authentication required".to_string(),
        )))
    }
}

/// Extractor requiring admin role.
pub struct AdminUser(pub User);

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let AuthUser(user) = AuthUser::from_request_parts(parts, state).await?;
        if user.role != UserRole::Admin {
            return Err(ApiError(PrismError::Forbidden(
                "admin privileges required".to_string(),
            )));
        }
        Ok(AdminUser(user))
    }
}

fn extract_client_ip(parts: &Parts) -> Option<IpAddr> {
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().to_canonical())?;

    // Only trust X-Real-IP / X-Forwarded-For when traffic arrives via local loopback reverse proxy
    if is_loopback_ip(peer) {
        if let Some(ip) = parts
            .headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
        {
            return Some(ip.to_canonical());
        }
        if let Some(ip) = parts
            .headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
        {
            return Some(ip.to_canonical());
        }
    }

    Some(peer)
}

fn extract_token(parts: &Parts) -> Option<String> {
    if let Some(auth_val) = parts.headers.get(AUTHORIZATION) {
        if let Ok(s) = auth_val.to_str() {
            if let Some(bearer) = s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")) {
                let trimmed = bearer.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }

    if let Some(cookie_val) = parts.headers.get(COOKIE) {
        if let Ok(cookie_str) = cookie_val.to_str() {
            for pair in cookie_str.split(';') {
                let mut split = pair.trim().splitn(2, '=');
                if let (Some(k), Some(v)) = (split.next(), split.next()) {
                    if k.trim() == SESSION_COOKIE_NAME && !v.trim().is_empty() {
                        return Some(v.trim().to_string());
                    }
                }
            }
        }
    }

    None
}
