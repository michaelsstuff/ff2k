use crate::state::AppState;
use deadpool_redis::redis::AsyncCommands;
use shared::{
    crypto::{mask_ip_to_subnet, verify_engagement_token},
    AppError, AppResult,
};
use uuid::Uuid;

/// Validates an engagement token for a work from a client IP.
/// Enforces:
/// 1. Token signature, work_id binding, and subnet binding
/// 2. Proof of engagement minimum time (5s) and expiry (1h)
/// 3. Rate limiting per subnet per 24 hours
///
/// Returns the masked subnet string on success.
pub async fn validate_engagement(
    state: &AppState,
    work_id: Uuid,
    client_ip: &str,
    token: &str,
    rate_limit_key_prefix: &str,
    max_daily: i64,
) -> AppResult<String> {
    let subnet = mask_ip_to_subnet(client_ip);
    let secret = &state.config().edge_hmac_secret;

    if !verify_engagement_token(token, &work_id, &subnet, secret) {
        return Err(AppError::BadRequest(
            "Invalid, expired, or insufficient reading engagement proof token. Please spend at least 5 seconds reading.".to_string(),
        ));
    }

    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let rate_key = format!("{}:{}:{}", rate_limit_key_prefix, subnet, today);
    let rate_count: i64 = redis_conn.incr(&rate_key, 1).await.unwrap_or(1);
    if rate_count == 1 {
        let _: () = redis_conn.expire(&rate_key, 86400).await.unwrap_or(());
    }

    if rate_count > max_daily {
        return Err(AppError::RateLimitExceeded);
    }

    Ok(subnet)
}
