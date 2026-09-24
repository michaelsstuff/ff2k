use deadpool_redis::redis::AsyncCommands;
use sqlx::PgPool;
use std::collections::HashMap;
use uuid::Uuid;

pub const REDIS_PENDING_VIEWS_KEY: &str = "ff2k:views:pending";

/// Batch flushes pending story views accumulated in Redis into PostgreSQL
/// and incrementally recalculates bayesian_score for the modified works in a single UNNEST query.
pub async fn handle_flush_views(
    db: &PgPool,
    redis_pool: &deadpool_redis::Pool,
) -> Result<u64, anyhow::Error> {
    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("Redis pool connection error in handle_flush_views: {:?}", e);
            return Ok(0);
        }
    };

    // 1. Redis Buffer Safety: Check if ff2k:views:pending exists before RENAME to avoid ERR no such key
    let exists: bool = conn.exists(REDIS_PENDING_VIEWS_KEY).await.unwrap_or(false);
    if !exists {
        return Ok(0);
    }

    // 2. Atomically move pending views to a unique flushing key with 1h TTL safety
    let flushing_key = format!("ff2k:views:flushing:{}", Uuid::new_v4());
    if let Err(e) = conn
        .rename::<_, _, ()>(REDIS_PENDING_VIEWS_KEY, &flushing_key)
        .await
    {
        tracing::debug!("No pending views to rename or rename error: {:?}", e);
        return Ok(0);
    }
    let _: () = conn.expire(&flushing_key, 3600).await.unwrap_or(());

    // 3. Read all pending view increments
    let pending_map: HashMap<String, i32> = match conn.hgetall(&flushing_key).await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!(
                "Failed to HGETALL from flushing key '{}': {:?}",
                flushing_key,
                e
            );
            let _: () = conn.del(&flushing_key).await.unwrap_or(());
            return Err(e.into());
        }
    };

    if pending_map.is_empty() {
        let _: () = conn.del(&flushing_key).await.unwrap_or(());
        return Ok(0);
    }

    // Distributed Systems Guard: Sort entries by work_id to guarantee deterministic
    // row lock ordering in PostgreSQL and prevent concurrent worker deadlocks.
    let mut entries: Vec<(Uuid, i32)> = Vec::with_capacity(pending_map.len());
    for (id_str, count) in pending_map {
        if let Ok(work_id) = Uuid::parse_str(&id_str) {
            if count > 0 {
                entries.push((work_id, count));
            }
        }
    }

    if entries.is_empty() {
        let _: () = conn.del(&flushing_key).await.unwrap_or(());
        return Ok(0);
    }

    entries.sort_by_key(|(id, _)| *id);

    let mut work_ids = Vec::with_capacity(entries.len());
    let mut delta_views = Vec::with_capacity(entries.len());
    for (id, count) in entries {
        work_ids.push(id);
        delta_views.push(count);
    }

    // 4. Fetch current dynamic site scoring constants (C and R)
    let (confidence_c, global_ratio_r): (f64, f64) = sqlx::query_as(
        "SELECT confidence_c, global_ratio_r FROM site_scoring_constants WHERE id = 1",
    )
    .fetch_optional(db)
    .await
    .unwrap_or(None)
    .unwrap_or((50.0, 0.0));

    // 5. Batch update works views_count and bayesian_score in Postgres using a single UNNEST query
    let rows_affected = sqlx::query(
        r#"
        UPDATE works w
        SET views_count = w.views_count + b.delta_views,
            bayesian_score = (
                (w.likes_count::float8 + ($3::float8 * $4::float8)) /
                ((w.views_count + b.delta_views)::float8 + $3::float8)
            )
        FROM unnest($1::uuid[], $2::int[]) AS b(work_id, delta_views)
        WHERE w.id = b.work_id
        "#,
    )
    .bind(&work_ids)
    .bind(&delta_views)
    .bind(confidence_c)
    .bind(global_ratio_r)
    .execute(db)
    .await?
    .rows_affected();

    // 6. Delete temporary flushing key
    let _: () = conn.del(&flushing_key).await.unwrap_or(());

    tracing::info!(
        "Batch flushed views for {} works (total rows updated: {})",
        work_ids.len(),
        rows_affected
    );

    Ok(rows_affected)
}
