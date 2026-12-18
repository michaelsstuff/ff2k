use crate::{services::sitemap_service, state::AppState};
use axum::{
    extract::State,
    http::{header, HeaderMap},
    response::{IntoResponse, Response},
};
use shared::AppError;

/// Returns the canonical configured base URL without trusting request `Host` or `X-Forwarded-*` headers.
/// Always use this for transactional email links, OAuth `redirect_uri`, and sitemap cache keys to
/// prevent Host Header Password Reset Poisoning, cache poisoning, and Redis OOM amplification.
pub fn canonical_base_url(default_base: &str) -> String {
    default_base.trim().trim_end_matches('/').to_string()
}

/// Validates that an HTTP `Host` header contains only a safe RFC hostname (ASCII alphanumeric,
/// `.`, `-`) and an optional valid numeric port, with no whitespace, CR/LF, path, or userinfo.
fn is_valid_host_header(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    let (hostname, port_opt) = match host.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (host, None),
    };
    if hostname.is_empty() || hostname.starts_with('.') || hostname.ends_with('.') {
        return false;
    }
    if !hostname
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return false;
    }
    if let Some(port_str) = port_opt {
        if port_str.is_empty() || port_str.parse::<u16>().ok().filter(|&p| p > 0).is_none() {
            return false;
        }
    }
    true
}

/// Resolves a base URL for unauthenticated discovery endpoints (`.well-known/*`).
/// Prefers configured `BASE_URL`; when `BASE_URL` is left at the local development default,
/// falls back to a strictly validated `Host` header (never trusting `X-Forwarded-Host`).
pub fn resolve_base_url(headers: &HeaderMap, default_base: &str) -> String {
    let canonical = canonical_base_url(default_base);
    if !canonical.is_empty() && canonical != "http://localhost:3000" {
        return canonical;
    }

    if let Some(host) = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        if is_valid_host_header(host) {
            let scheme = if host.starts_with("localhost")
                || host.starts_with("127.0.0.1")
                || host.starts_with("localhost:")
                || host.starts_with("127.0.0.1:")
            {
                "http"
            } else {
                "https"
            };
            return format!("{}://{}", scheme, host);
        }
    }

    canonical
}

pub async fn robots_txt_handler(
    State(state): State<AppState>,
    _headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = canonical_base_url(&state.config().base_url);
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
    _headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = canonical_base_url(&state.config().base_url);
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
    _headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = canonical_base_url(&state.config().base_url);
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
    _headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = canonical_base_url(&state.config().base_url);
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
    _headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = canonical_base_url(&state.config().base_url);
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
    _headers: HeaderMap,
) -> Result<Response, AppError> {
    let base_url = canonical_base_url(&state.config().base_url);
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn test_resolve_base_url_rejects_forwarded_and_malformed_hosts() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-host",
            HeaderValue::from_static("evil.example.com"),
        );
        headers.insert("x-forwarded-proto", HeaderValue::from_static("javascript"));
        assert_eq!(
            resolve_base_url(&headers, "http://localhost:3000"),
            "http://localhost:3000"
        );

        let mut bad_host = HeaderMap::new();
        bad_host.insert(header::HOST, HeaderValue::from_static("evil.com/path@x"));
        assert_eq!(
            resolve_base_url(&bad_host, "http://localhost:3000"),
            "http://localhost:3000"
        );

        let mut valid_host = HeaderMap::new();
        valid_host.insert(header::HOST, HeaderValue::from_static("ff2k.net"));
        assert_eq!(
            resolve_base_url(&valid_host, "http://localhost:3000"),
            "https://ff2k.net"
        );
        // Configured production BASE_URL always wins over Host header
        assert_eq!(
            resolve_base_url(&valid_host, "https://archive.ff2k.net/"),
            "https://archive.ff2k.net"
        );
    }
}
