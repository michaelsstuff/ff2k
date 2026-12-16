pub mod audit_logs;
pub mod dashboard;
pub mod health;
pub mod recommendations;
pub mod reports;
pub mod users;
pub mod webhooks;

use crate::{error::AdminError, state::AdminState};
use axum::{
    extract::Request,
    http::{header, Method},
    middleware::{from_fn, Next},
    response::Response,
    routing::{get, post},
    Router,
};

pub fn create_router(state: AdminState) -> Router {
    let ui_router = Router::new()
        .route("/", get(dashboard::dashboard_handler))
        .route("/reports", get(reports::list_reports_handler))
        .route(
            "/reports/:id/dismiss",
            post(reports::dismiss_report_handler),
        )
        .route(
            "/reports/:id/quarantine",
            post(reports::quarantine_report_handler),
        )
        .route("/audit-logs", get(audit_logs::list_audit_logs_handler))
        .route("/users", get(users::list_users_handler))
        .route("/users/:id/role", post(users::update_user_role_handler))
        .route("/users/:id/ban", post(users::ban_user_handler))
        .route("/users/:id/unban", post(users::unban_user_handler))
        .route(
            "/recommendations",
            get(recommendations::recommendations_diagnostics_handler),
        )
        .route(
            "/recommendations/gate-mode",
            post(recommendations::update_gate_mode_handler),
        )
        .route(
            "/recommendations/recompute-pmi",
            post(recommendations::recompute_pmi_handler),
        )
        .layer(from_fn(csrf_same_origin_middleware));

    let webhook_router = Router::new()
        .route(
            "/api/admin/webhooks/resolve-report",
            post(webhooks::resolve_report_webhook_handler),
        )
        .route(
            "/api/admin/webhooks/ban-user",
            post(webhooks::ban_user_webhook_handler),
        );

    Router::new()
        .route("/healthz", get(health::healthz))
        .merge(ui_router)
        .merge(webhook_router)
        .layer(from_fn(security_headers_middleware))
        .with_state(state)
}

async fn security_headers_middleware(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store, no-cache, must-revalidate"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::HeaderName::from_static("referrer-policy"),
        header::HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        header::HeaderName::from_static("content-security-policy"),
        header::HeaderValue::from_static(
            "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'",
        ),
    );
    response
}

async fn csrf_same_origin_middleware(request: Request, next: Next) -> Result<Response, AdminError> {
    let method = request.method();
    if matches!(
        *method,
        Method::POST | Method::PUT | Method::DELETE | Method::PATCH
    ) {
        // 1. Check Sec-Fetch-Site (modern browsers)
        if let Some(site) = request
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
        {
            if site.eq_ignore_ascii_case("cross-site") {
                return Err(AdminError::Forbidden(
                    "Cross-site request blocked by security policy.".to_string(),
                ));
            }
        }

        // 2. Check Origin header against Host header if Origin is present
        if let Some(origin) = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(host) = request
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
            {
                let clean_origin = origin
                    .strip_prefix("https://")
                    .or_else(|| origin.strip_prefix("http://"))
                    .unwrap_or(origin)
                    .trim_end_matches('/');

                let clean_host = host.trim_end_matches('/');

                if !clean_origin.eq_ignore_ascii_case(clean_host) {
                    return Err(AdminError::Forbidden(
                        "Origin header does not match Host. Cross-site request rejected."
                            .to_string(),
                    ));
                }
            }
        }
    }

    Ok(next.run(request).await)
}
