use crate::state::AdminState;
use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use deadpool_redis::redis::cmd;
use serde_json::json;

pub async fn healthz(State(state): State<AdminState>) -> impl IntoResponse {
    let db_ok = sqlx::query("SELECT 1").execute(state.db()).await.is_ok();

    let redis_ok = match state.redis().get().await {
        Ok(mut conn) => cmd("PING").query_async::<String>(&mut conn).await.is_ok(),
        Err(_) => false,
    };

    if db_ok && redis_ok {
        (
            StatusCode::OK,
            Json(json!({
                "status": "ok",
                "service": "admin-backend",
                "database": "connected",
                "redis": "connected"
            })),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "status": "degraded",
                "service": "admin-backend",
                "database": if db_ok { "connected" } else { "unreachable" },
                "redis": if redis_ok { "connected" } else { "unreachable" }
            })),
        )
    }
}
