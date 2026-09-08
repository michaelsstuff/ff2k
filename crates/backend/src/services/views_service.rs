use crate::state::AppState;
use deadpool_redis::redis::AsyncCommands;
use shared::{crypto::mask_ip_to_subnet, AppError, AppResult};
use uuid::Uuid;

pub const REDIS_PENDING_VIEWS_KEY: &str = "ff2k:views:pending";

/// Records an anonymous unique view for a work in Redis.
/// Uses masked IP subnets (/24 for IPv4, /64 for IPv6) and daily rolling Sets with 24h TTL
/// to prevent refresh-spam and memory leaks without collecting PII or requiring cookie consent.
pub async fn record_work_view(state: &AppState, work_id: Uuid, client_ip: &str) -> AppResult<bool> {
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let subnet = mask_ip_to_subnet(client_ip);
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let view_key = format!("work:{}:views:{}", work_id, today);

    // Add masked subnet to today's unique reader set for this work
    let is_new: i64 = redis_conn.sadd(&view_key, &subnet).await.unwrap_or(0);

    if is_new == 1 {
        // Ensure 24-hour expiration on the subnet set to prevent memory leaks.
        // Using NX flag guarantees the TTL is only applied upon key creation, avoiding sliding window leaks.
        let _: () = deadpool_redis::redis::cmd("EXPIRE")
            .arg(&view_key)
            .arg(86400)
            .arg("NX")
            .query_async(&mut redis_conn)
            .await
            .unwrap_or(());

        // Increment the pending views buffer via explicit HINCRBY command
        let _: () = deadpool_redis::redis::cmd("HINCRBY")
            .arg(REDIS_PENDING_VIEWS_KEY)
            .arg(work_id.to_string())
            .arg(1)
            .query_async(&mut redis_conn)
            .await
            .unwrap_or(());

        Ok(true)
    } else {
        Ok(false)
    }
}
