use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AdminError {
    #[error("Unauthorized: {0}")]
    Unauthorized(String),

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Not Found: {0}")]
    NotFound(String),

    #[error("Bad Request: {0}")]
    BadRequest(String),

    #[error("Database error: {0}")]
    DatabaseError(#[from] sqlx::Error),

    #[error("Redis pool error: {0}")]
    RedisPoolError(#[from] deadpool_redis::PoolError),

    #[error("Redis error: {0}")]
    RedisError(#[from] deadpool_redis::redis::RedisError),

    #[error("JWT error: {0}")]
    JwtError(#[from] jsonwebtoken::errors::Error),

    #[error("Template error: {0}")]
    TemplateError(#[from] askama::Error),

    #[error("Internal server error: {0}")]
    InternalServerError(String),
}

impl IntoResponse for AdminError {
    fn into_response(self) -> Response {
        let (status, message) = match &self {
            AdminError::Unauthorized(msg) => (StatusCode::UNAUTHORIZED, msg.clone()),
            AdminError::Forbidden(msg) => (StatusCode::FORBIDDEN, msg.clone()),
            AdminError::NotFound(msg) => (StatusCode::NOT_FOUND, msg.clone()),
            AdminError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg.clone()),
            AdminError::DatabaseError(e) => {
                tracing::error!("Database error in admin-backend: {:?}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "An unexpected database error occurred.".to_string(),
                )
            }
            AdminError::RedisPoolError(e) => {
                tracing::error!("Redis pool error in admin-backend: {:?}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Redis cache unavailable.".to_string(),
                )
            }
            AdminError::RedisError(e) => {
                tracing::error!("Redis error in admin-backend: {:?}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Redis operation failed.".to_string(),
                )
            }
            AdminError::JwtError(e) => (
                StatusCode::UNAUTHORIZED,
                format!("Invalid or expired authentication assertion: {}", e),
            ),
            AdminError::TemplateError(e) => {
                tracing::error!("Template render error: {:?}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Failed to render dashboard view.".to_string(),
                )
            }
            AdminError::InternalServerError(msg) => {
                tracing::error!("Internal error: {}", msg);
                (StatusCode::INTERNAL_SERVER_ERROR, msg.clone())
            }
        };

        let html = format!(
            r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <title>Error {status} - FF2K Admin Control</title>
    <style>
        body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #f8fafc; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
        .card {{ background: #1e293b; border: 1px solid #334155; border-radius: 12px; padding: 2.5rem; max-width: 480px; width: 100%; box-shadow: 0 10px 25px rgba(0,0,0,0.5); text-align: center; }}
        h1 {{ margin: 0 0 1rem 0; font-size: 2.5rem; color: #ef4444; }}
        p {{ margin: 0 0 1.5rem 0; color: #94a3b8; font-size: 1.05rem; line-height: 1.5; }}
        a {{ display: inline-block; background: #3b82f6; color: #fff; text-decoration: none; padding: 0.65rem 1.25rem; border-radius: 6px; font-weight: 500; }}
        a:hover {{ background: #2563eb; }}
    </style>
</head>
<body>
    <div class="card">
        <h1>{code}</h1>
        <p>{msg}</p>
        <a href="/">Return to Dashboard</a>
    </div>
</body>
</html>"#,
            status = status,
            code = status.as_u16(),
            msg = html_escape(&message),
        );

        (status, Html(html)).into_response()
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}
