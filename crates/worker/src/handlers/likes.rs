use super::{
    flush_recovery::{
        delete_flushing_key_with_retry, recover_orphaned_hashes, recover_orphaned_sets,
        remerge_hash, remerge_set, FLUSH_DB_STATEMENT_TIMEOUT_MS, FLUSH_KEY_TTL_SECS,
        FLUSH_LEASE_CUTOFF_SECS, ORPHAN_MAX_TTL_SECS,
    },
    scoring,
};
use deadpool_redis::redis::{AsyncCommands, Script};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const REDIS_PENDING_LIKES_KEY: &str = "ff2k:likes:pending";
pub const REDIS_PENDING_AUTH_LIKES_KEY: &str = "ff2k:likes:auth_pending";
pub const REDIS_FLUSHING_LIKES_HASH_PREFIX: &str = "ff2k:likes:flushing_hash:";
pub const REDIS_FLUSHING_LIKES_SET_PREFIX: &str = "ff2k:likes:flushing_set:";

static RENAME_LIKES_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r#"
        local hash_key = KEYS[1]
        local set_key = KEYS[2]
        local flush_hash = ARGV[1]
        local flush_set = ARGV[2]
        local ttl = tonumber(ARGV[3])
        local res = 0
        if redis.call('EXISTS', hash_key) == 1 then
            redis.call('RENAME', hash_key, flush_hash)
            redis.call('EXPIRE', flush_hash, ttl)
            res = res + 1
        end
        if redis.call('EXISTS', set_key) == 1 then
            redis.call('RENAME', set_key, flush_set)
            redis.call('EXPIRE', flush_set, ttl)
            res = res + 2
        end
        return res
        "#,
    )
});

/// Batch flushes pending story likes accumulated in Redis into PostgreSQL:
/// 1. Recovers any orphaned flushing keys left behind by crashed workers.
/// 2. Atomically renames pending Redis keys to unique flushing keys via Lua (`EVALSHA`).
/// 3. Inserts authenticated likes into `work_likes` via bulk `UNNEST` with FK filtering and `ON CONFLICT DO NOTHING`.
/// 4. Updates `works.likes_count` and recalculates `bayesian_score` with SQL-enforced row lock ordering.
///
/// Delivery semantics: intentionally **at-least-once** for `works.likes_count` (and idempotent for
/// `work_likes`). Flushing keys are deleted (with retries) only after Postgres commits, and DB writes
/// are bounded by a pre-write lease cutoff plus transaction-local `statement_timeout` strictly below
/// the 120s orphan grace period. On failure, flushing keys are atomically re-merged back into pending.
pub async fn handle_flush_likes(
    db: &PgPool,
    redis_pool: &deadpool_redis::Pool,
) -> Result<u64, anyhow::Error> {
    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("Redis pool connection error in handle_flush_likes: {:?}", e);
            return Ok(0);
        }
    };

    // 1. Recover any orphaned flushing keys left behind by crashed workers
    let hash_pattern = format!("{}*", REDIS_FLUSHING_LIKES_HASH_PREFIX);
    match recover_orphaned_hashes(
        &mut conn,
        &hash_pattern,
        REDIS_PENDING_LIKES_KEY,
        ORPHAN_MAX_TTL_SECS,
    )
    .await
    {
        Ok(recovered) if recovered > 0 => {
            tracing::warn!(
                "Recovered {} orphaned likes hash flushing key(s) back to pending",
                recovered
            );
        }
        Err(e) => {
            tracing::warn!("Failed scanning orphaned likes hash flushing keys: {:?}", e);
        }
        Ok(_) => {}
    }

    let set_pattern = format!("{}*", REDIS_FLUSHING_LIKES_SET_PREFIX);
    match recover_orphaned_sets(
        &mut conn,
        &set_pattern,
        REDIS_PENDING_AUTH_LIKES_KEY,
        ORPHAN_MAX_TTL_SECS,
    )
    .await
    {
        Ok(recovered) if recovered > 0 => {
            tracing::warn!(
                "Recovered {} orphaned likes auth set flushing key(s) back to pending",
                recovered
            );
        }
        Err(e) => {
            tracing::warn!("Failed scanning orphaned likes set flushing keys: {:?}", e);
        }
        Ok(_) => {}
    }

    // 2. Atomically rename existing pending keys to unique flushing keys in a single round-trip
    let flush_hash_key = format!("{}{}", REDIS_FLUSHING_LIKES_HASH_PREFIX, Uuid::new_v4());
    let flush_set_key = format!("{}{}", REDIS_FLUSHING_LIKES_SET_PREFIX, Uuid::new_v4());
    let flush_started = Instant::now();
    let statement_timeout = format!("{}ms", FLUSH_DB_STATEMENT_TIMEOUT_MS);

    let rename_flags: i32 = RENAME_LIKES_SCRIPT
        .key(REDIS_PENDING_LIKES_KEY)
        .key(REDIS_PENDING_AUTH_LIKES_KEY)
        .arg(&flush_hash_key)
        .arg(&flush_set_key)
        .arg(FLUSH_KEY_TTL_SECS)
        .invoke_async(&mut conn)
        .await?;

    let hash_renamed = (rename_flags & 1) != 0;
    let set_renamed = (rename_flags & 2) != 0;

    if !hash_renamed && !set_renamed {
        return Ok(0);
    }

    // 3. Process authenticated user mappings if set was renamed
    if set_renamed {
        let auth_strings: Vec<String> = match conn.smembers(&flush_set_key).await {
            Ok(members) => members,
            Err(e) => {
                tracing::error!(
                    "Failed to SMEMBERS from flushing key '{}': {:?}",
                    flush_set_key,
                    e
                );
                let _ =
                    remerge_set(&mut conn, &flush_set_key, REDIS_PENDING_AUTH_LIKES_KEY, -1).await;
                if hash_renamed {
                    let _ =
                        remerge_hash(&mut conn, &flush_hash_key, REDIS_PENDING_LIKES_KEY, -1).await;
                }
                return Err(e.into());
            }
        };

        let mut auth_pairs: Vec<(Uuid, Uuid)> = Vec::with_capacity(auth_strings.len());
        for entry in auth_strings {
            if let Some((w_str, u_str)) = entry.split_once(':') {
                if let (Ok(w_id), Ok(u_id)) = (Uuid::parse_str(w_str), Uuid::parse_str(u_str)) {
                    auth_pairs.push((w_id, u_id));
                }
            }
        }

        if !auth_pairs.is_empty() {
            if flush_started.elapsed() >= Duration::from_secs(FLUSH_LEASE_CUTOFF_SECS) {
                tracing::warn!(
                    elapsed_secs = flush_started.elapsed().as_secs(),
                    "Likes flush lease cutoff exceeded before work_likes insert; re-merging batch"
                );
                let _ =
                    remerge_set(&mut conn, &flush_set_key, REDIS_PENDING_AUTH_LIKES_KEY, -1).await;
                if hash_renamed {
                    let _ =
                        remerge_hash(&mut conn, &flush_hash_key, REDIS_PENDING_LIKES_KEY, -1).await;
                }
                return Err(anyhow::anyhow!(
                    "likes flush lease window exceeded before work_likes insert"
                ));
            }

            // Sort to ensure deterministic lock order across workers
            auth_pairs.sort();
            auth_pairs.dedup();

            let mut work_ids = Vec::with_capacity(auth_pairs.len());
            let mut user_ids = Vec::with_capacity(auth_pairs.len());
            for (w, u) in auth_pairs {
                work_ids.push(w);
                user_ids.push(u);
            }

            let insert_res: Result<(), sqlx::Error> = async {
                let mut tx = db.begin().await?;
                sqlx::query("SELECT set_config('statement_timeout', $1, true)")
                    .bind(&statement_timeout)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    r#"
                    WITH pairs AS (
                        SELECT b.work_id, b.user_id
                        FROM unnest($1::uuid[], $2::uuid[]) AS b(work_id, user_id)
                        INNER JOIN works w ON w.id = b.work_id
                        INNER JOIN users u ON u.id = b.user_id
                        ORDER BY b.work_id, b.user_id
                    )
                    INSERT INTO work_likes (work_id, user_id)
                    SELECT work_id, user_id
                    FROM pairs
                    ON CONFLICT (work_id, user_id) DO NOTHING
                    "#,
                )
                .bind(&work_ids)
                .bind(&user_ids)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                Ok(())
            }
            .await;

            if let Err(e) = insert_res {
                tracing::error!(
                    "Failed to batch insert work_likes in handle_flush_likes; re-merging pending keys: {:?}",
                    e
                );
                if let Err(re) =
                    remerge_set(&mut conn, &flush_set_key, REDIS_PENDING_AUTH_LIKES_KEY, -1).await
                {
                    tracing::error!(
                        "Failed to re-merge flushing set '{}' back to pending: {:?}",
                        flush_set_key,
                        re
                    );
                }
                if hash_renamed {
                    if let Err(re) =
                        remerge_hash(&mut conn, &flush_hash_key, REDIS_PENDING_LIKES_KEY, -1).await
                    {
                        tracing::error!(
                            "Failed to re-merge flushing hash '{}' back to pending: {:?}",
                            flush_hash_key,
                            re
                        );
                    }
                }
                return Err(e.into());
            }
        }

        delete_flushing_key_with_retry(&mut conn, redis_pool, &flush_set_key, "likes_auth_set")
            .await;
    }

    // 4. Process work likes counts and Bayesian scores if hash was renamed
    if !hash_renamed {
        return Ok(0);
    }

    let pending_map: HashMap<String, i32> = match conn.hgetall(&flush_hash_key).await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!(
                "Failed to HGETALL from flushing key '{}'; attempting re-merge: {:?}",
                flush_hash_key,
                e
            );
            let _ = remerge_hash(&mut conn, &flush_hash_key, REDIS_PENDING_LIKES_KEY, -1).await;
            return Err(e.into());
        }
    };

    // Sort entries for deterministic lock order
    let mut entries: Vec<(Uuid, i32)> = Vec::with_capacity(pending_map.len());
    for (id_str, count) in pending_map {
        if let Ok(work_id) = Uuid::parse_str(&id_str) {
            if count > 0 {
                entries.push((work_id, count));
            }
        }
    }

    if entries.is_empty() {
        let _: () = conn.del(&flush_hash_key).await.unwrap_or(());
        return Ok(0);
    }

    entries.sort_by_key(|(id, _)| *id);

    let mut work_ids = Vec::with_capacity(entries.len());
    let mut delta_likes = Vec::with_capacity(entries.len());
    for (id, count) in entries {
        work_ids.push(id);
        delta_likes.push(count);
    }

    let (confidence_c, global_ratio_r) = match scoring::fetch_site_scoring_constants(db).await {
        Ok(constants) => constants,
        Err(e) => {
            tracing::error!(
                "Failed to fetch site_scoring_constants in handle_flush_likes; re-merging batch: {:?}",
                e
            );
            if let Err(re) =
                remerge_hash(&mut conn, &flush_hash_key, REDIS_PENDING_LIKES_KEY, -1).await
            {
                tracing::error!(
                    "Failed to re-merge flushing hash '{}' back to pending: {:?}",
                    flush_hash_key,
                    re
                );
            }
            return Err(e.into());
        }
    };

    if flush_started.elapsed() >= Duration::from_secs(FLUSH_LEASE_CUTOFF_SECS) {
        tracing::warn!(
            elapsed_secs = flush_started.elapsed().as_secs(),
            "Likes flush lease cutoff exceeded before works update; re-merging batch"
        );
        if let Err(re) = remerge_hash(&mut conn, &flush_hash_key, REDIS_PENDING_LIKES_KEY, -1).await
        {
            tracing::error!(
                "Failed to re-merge flushing hash '{}' back to pending: {:?}",
                flush_hash_key,
                re
            );
        }
        return Err(anyhow::anyhow!(
            "likes flush lease window exceeded before works update"
        ));
    }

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
            SET likes_count = w.likes_count + b.delta_likes,
                bayesian_score = COALESCE(
                    ((w.likes_count + b.delta_likes)::float8 + ($3::float8 * $4::float8)) /
                    NULLIF(GREATEST(w.views_count::float8 + $3::float8, 0.0), 0.0),
                    0.0
                )
            FROM unnest($1::uuid[], $2::int[]) AS b(work_id, delta_likes)
            INNER JOIN locked_works lw ON lw.id = b.work_id
            WHERE w.id = lw.id
            "#,
        )
        .bind(&work_ids)
        .bind(&delta_likes)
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
                "Failed to batch update works likes in handle_flush_likes; re-merging batch: {:?}",
                e
            );
            if let Err(re) =
                remerge_hash(&mut conn, &flush_hash_key, REDIS_PENDING_LIKES_KEY, -1).await
            {
                tracing::error!(
                    "Failed to re-merge flushing hash '{}' back to pending: {:?}",
                    flush_hash_key,
                    re
                );
            }
            return Err(e.into());
        }
    };

    // 5. Delete temporary flushing key only after Postgres commit succeeds
    delete_flushing_key_with_retry(&mut conn, redis_pool, &flush_hash_key, "likes_hash").await;

    tracing::info!(
        "Batch flushed likes for {} works (total rows updated: {})",
        work_ids.len(),
        rows_affected
    );

    Ok(rows_affected)
}
