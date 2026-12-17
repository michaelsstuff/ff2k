use super::{
    flush_recovery::{
        delete_flushing_key_with_retry, recover_orphaned_hashes, remerge_hash,
        FLUSH_DB_STATEMENT_TIMEOUT_MS, FLUSH_KEY_TTL_SECS, FLUSH_LEASE_CUTOFF_SECS,
        ORPHAN_MAX_TTL_SECS,
    },
    scoring,
};
use deadpool_redis::redis::{AsyncCommands, Script};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const REDIS_PENDING_VIEWS_KEY: &str = "ff2k:views:pending";
pub const REDIS_FLUSHING_VIEWS_PREFIX: &str = "ff2k:views:flushing:";

static RENAME_VIEWS_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r#"
        local pending = KEYS[1]
        local flushing = ARGV[1]
        local ttl = tonumber(ARGV[2])
        if redis.call('EXISTS', pending) == 1 then
            redis.call('RENAME', pending, flushing)
            redis.call('EXPIRE', flushing, ttl)
            return 1
        end
        return 0
        "#,
    )
});

/// Batch flushes pending story views accumulated in Redis into PostgreSQL
/// and incrementally recalculates `bayesian_score` for the modified works in a single UNNEST query.
///
/// Delivery semantics: intentionally **at-least-once**. Recovers orphaned flushing keys from crashed
/// workers, bounds Postgres writes via a pre-write lease cutoff plus transaction-local
/// `statement_timeout` strictly below the 120s orphan grace period, deletes flushing keys (with
/// retries) only after Postgres commits, and re-merges batches back into pending on DB errors.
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

    // 1. Recover any orphaned flushing keys left behind by crashed workers
    let pattern = format!("{}*", REDIS_FLUSHING_VIEWS_PREFIX);
    match recover_orphaned_hashes(
        &mut conn,
        &pattern,
        REDIS_PENDING_VIEWS_KEY,
        ORPHAN_MAX_TTL_SECS,
    )
    .await
    {
        Ok(recovered) if recovered > 0 => {
            tracing::warn!(
                "Recovered {} orphaned views flushing key(s) back to pending",
                recovered
            );
        }
        Err(e) => {
            tracing::warn!("Failed scanning orphaned views flushing keys: {:?}", e);
        }
        Ok(_) => {}
    }

    // 2. Atomically move pending views to a unique flushing key with 1h TTL in a single Lua script
    let flushing_key = format!("{}{}", REDIS_FLUSHING_VIEWS_PREFIX, Uuid::new_v4());
    let flush_started = Instant::now();
    let statement_timeout = format!("{}ms", FLUSH_DB_STATEMENT_TIMEOUT_MS);

    let renamed: i32 = RENAME_VIEWS_SCRIPT
        .key(REDIS_PENDING_VIEWS_KEY)
        .arg(&flushing_key)
        .arg(FLUSH_KEY_TTL_SECS)
        .invoke_async(&mut conn)
        .await?;

    if renamed == 0 {
        return Ok(0);
    }

    // 3. Read all pending view increments
    let pending_map: HashMap<String, i32> = match conn.hgetall(&flushing_key).await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!(
                "Failed to HGETALL from flushing key '{}'; attempting re-merge: {:?}",
                flushing_key,
                e
            );
            let _ = remerge_hash(&mut conn, &flushing_key, REDIS_PENDING_VIEWS_KEY, -1).await;
            return Err(e.into());
        }
    };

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
    let (confidence_c, global_ratio_r) = match scoring::fetch_site_scoring_constants(db).await {
        Ok(constants) => constants,
        Err(e) => {
            tracing::error!(
                "Failed to fetch site_scoring_constants in handle_flush_views; re-merging batch: {:?}",
                e
            );
            if let Err(re) =
                remerge_hash(&mut conn, &flushing_key, REDIS_PENDING_VIEWS_KEY, -1).await
            {
                tracing::error!(
                    "Failed to re-merge flushing views key '{}' back to pending: {:?}",
                    flushing_key,
                    re
                );
            }
            return Err(e.into());
        }
    };

    if flush_started.elapsed() >= Duration::from_secs(FLUSH_LEASE_CUTOFF_SECS) {
        tracing::warn!(
            elapsed_secs = flush_started.elapsed().as_secs(),
            "Views flush lease cutoff exceeded before works update; re-merging batch"
        );
        if let Err(re) = remerge_hash(&mut conn, &flushing_key, REDIS_PENDING_VIEWS_KEY, -1).await {
            tracing::error!(
                "Failed to re-merge flushing views key '{}' back to pending: {:?}",
                flushing_key,
                re
            );
        }
        return Err(anyhow::anyhow!(
            "views flush lease window exceeded before works update"
        ));
    }

    // 5. Batch update works views_count and bayesian_score with SQL-enforced lock ordering
    let update_res: Result<u64, sqlx::Error> = async {
        let mut tx = db.begin().await?;
        sqlx::query("SELECT set_config('statement_timeout', $1, true)")
            .bind(&statement_timeout)
            .execute(&mut *tx)
            .await?;
        let rows = sqlx::query(
            r#"
            WITH locked_works AS MATERIALIZED (
                SELECT id
                FROM works
                WHERE id = ANY($1::uuid[])
                ORDER BY id
                FOR UPDATE
            )
            UPDATE works w
            SET views_count = w.views_count + b.delta_views,
                bayesian_score = COALESCE(
                    (w.likes_count::float8 + ($3::float8 * $4::float8)) /
                    NULLIF(GREATEST((w.views_count + b.delta_views)::float8 + $3::float8, 0.0), 0.0),
                    0.0
                )
            FROM unnest($1::uuid[], $2::int[]) AS b(work_id, delta_views)
            INNER JOIN locked_works lw ON lw.id = b.work_id
            WHERE w.id = lw.id
            "#,
        )
        .bind(&work_ids)
        .bind(&delta_views)
        .bind(confidence_c)
        .bind(global_ratio_r)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(rows)
    }
    .await;

    let rows_affected = match update_res {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(
                "Failed to batch update works views in handle_flush_views; re-merging batch: {:?}",
                e
            );
            if let Err(re) =
                remerge_hash(&mut conn, &flushing_key, REDIS_PENDING_VIEWS_KEY, -1).await
            {
                tracing::error!(
                    "Failed to re-merge flushing views key '{}' back to pending: {:?}",
                    flushing_key,
                    re
                );
            }
            return Err(e.into());
        }
    };

    // 6. Delete temporary flushing key only after Postgres commit succeeds
    delete_flushing_key_with_retry(&mut conn, redis_pool, &flushing_key, "views_hash").await;

    tracing::info!(
        "Batch flushed views for {} works (total rows updated: {})",
        work_ids.len(),
        rows_affected
    );

    Ok(rows_affected)
}
