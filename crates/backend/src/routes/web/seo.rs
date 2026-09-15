use crate::{services::sitemap_service, state::AppState};
use axum::{
    extract::State,
    http::{header, HeaderMap},
    response::{IntoResponse, Response},
};
use shared::AppError;

pub fn resolve_base_url(headers: &HeaderMap, default_base: &str) -> String {
    if !default_base.is_empty() && default_base != "http://localhost:3000" {
        return default_base.trim_end_matches('/').to_string();
    }

    if let Some(host) = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|v| v.to_str().ok())
    {
        let scheme = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_else(|| {
                if host.starts_with("localhost") || host.starts_with("127.0.0.1") {
                    "http"
                } else {
                    "https"
                }
            });
        return format!("{}://{}", scheme, host.trim_end_matches('/'));
    }

    default_base.trim_end_matches('/').to_string()
}

pub async fn robots_txt_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let body = sitemap_service::get_robots_txt(&base_url).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        body,
    )
        .into_response())
}

pub async fn sitemap_index_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let xml = sitemap_service::get_sitemap_index(&state, &base_url).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=43200"),
        ],
        xml,
    )
        .into_response())
}

pub async fn sitemap_pages_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let xml = sitemap_service::get_pages_sitemap(&state, &base_url).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=43200"),
        ],
        xml,
    )
        .into_response())
}

pub async fn sitemap_works_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let xml = sitemap_service::get_works_sitemap(&state, &base_url).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=43200"),
        ],
        xml,
    )
        .into_response())
}

pub async fn sitemap_fandoms_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let xml = sitemap_service::get_fandoms_sitemap(&state, &base_url).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=43200"),
        ],
        xml,
    )
        .into_response())
}

pub async fn sitemap_users_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let xml = sitemap_service::get_users_sitemap(&state, &base_url).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=43200"),
        ],
        xml,
    )
        .into_response())
}
