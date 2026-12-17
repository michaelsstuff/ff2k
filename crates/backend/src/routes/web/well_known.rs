use crate::{routes::web::seo::resolve_base_url, services::well_known_service, state::AppState};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap},
    response::{IntoResponse, Redirect, Response},
    Json,
};
use serde::Deserialize;
use shared::AppError;

#[derive(Debug, Deserialize)]
pub struct WebfingerParams {
    pub resource: Option<String>,
}

pub async fn security_txt_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let body = well_known_service::get_security_txt(&base_url)?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        body,
    )
        .into_response())
}

pub async fn pgp_key_handler() -> Result<Response, AppError> {
    let body = well_known_service::get_pgp_key()?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        body,
    )
        .into_response())
}

pub async fn change_password_handler() -> Redirect {
    Redirect::to("/profile")
}

pub async fn apple_app_site_handler() -> Result<Response, AppError> {
    let body = well_known_service::get_apple_app_site_association()?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        Json(body),
    )
        .into_response())
}

pub async fn apple_domain_association_handler(
    State(state): State<AppState>,
) -> Result<Response, AppError> {
    let content = state
        .config()
        .apple_domain_association_txt
        .clone()
        .ok_or_else(|| {
            AppError::NotFound("Apple domain association file is not configured".to_string())
        })?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        content,
    )
        .into_response())
}

pub async fn assetlinks_handler() -> Result<Response, AppError> {
    let body = well_known_service::get_assetlinks()?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        Json(body),
    )
        .into_response())
}

pub async fn traffic_advice_handler() -> Result<Response, AppError> {
    let body = well_known_service::get_traffic_advice()?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/trafficadvice+json"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        Json(body),
    )
        .into_response())
}

pub async fn openid_configuration_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let body = well_known_service::get_openid_configuration(&base_url)?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        Json(body),
    )
        .into_response())
}

pub async fn jwks_handler() -> Result<Response, AppError> {
    let body = well_known_service::get_jwks()?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        Json(body),
    )
        .into_response())
}

pub async fn webfinger_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<WebfingerParams>,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let body = well_known_service::get_webfinger(params.resource.as_deref(), &base_url)?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/jrd+json"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        Json(body),
    )
        .into_response())
}
