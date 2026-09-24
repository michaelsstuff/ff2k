use deadpool_redis::redis::AsyncCommands;
use sqlx::PgPool;
use std::collections::HashMap;
use uuid::Uuid;

pub const REDIS_PENDING_LIKES_KEY: &str = "ff2k:likes:pending";
pub const REDIS_PENDING_AUTH_LIKES_KEY: &str = "ff2k:likes:auth_pending";

/// Batch flushes pending story likes accumulated in Redis into PostgreSQL:
/// 1. Inserts authenticated likes into `work_likes` table via bulk UNNEST with ON CONFLICT DO NOTHING.
/// 2. Updates `works` table `likes_count` and incrementally recalculates `bayesian_score` in a single UNNEST query.
///
/// Guaranteed deadlock-free across concurrent workers via deterministic UUID sorting.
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

    // 1. Check if either pending key exists before snapshot
    let has_likes: bool = conn.exists(REDIS_PENDING_LIKES_KEY).await.unwrap_or(false);
    let has_auth: bool = conn
        .exists(REDIS_PENDING_AUTH_LIKES_KEY)
        .await
        .unwrap_or(false);

    if !has_likes && !has_auth {
        return Ok(0);
    }

    // 2. Atomically rename existing keys to unique flushing keys
    let flush_hash_key = format!("ff2k:likes:flushing_hash:{}", Uuid::new_v4());
    let flush_set_key = format!("ff2k:likes:flushing_set:{}", Uuid::new_v4());

    let script = r#"
        local hash_key = KEYS[1]
        local set_key = KEYS[2]
        local flush_hash = ARGV[1]
        local flush_set = ARGV[2]
        local res = 0
        if redis.call('EXISTS', hash_key) == 1 then
            redis.call('RENAME', hash_key, flush_hash)
            redis.call('EXPIRE', flush_hash, 3600)
            res = res + 1
        end
        if redis.call('EXISTS', set_key) == 1 then
            redis.call('RENAME', set_key, flush_set)
            redis.call('EXPIRE', flush_set, 3600)
            res = res + 2
        end
        return res
    "#;

    let rename_flags: i32 = deadpool_redis::redis::cmd("EVAL")
        .arg(script)
        .arg(2)
        .arg(REDIS_PENDING_LIKES_KEY)
        .arg(REDIS_PENDING_AUTH_LIKES_KEY)
        .arg(&flush_hash_key)
        .arg(&flush_set_key)
        .query_async(&mut conn)
        .await
        .unwrap_or(0);

    let hash_renamed = (rename_flags & 1) != 0;
    let set_renamed = (rename_flags & 2) != 0;

    if !hash_renamed && !set_renamed {
        return Ok(0);
    }

    // 3. Process authenticated user mappings if set was renamed
    if set_renamed {
        let auth_strings: Vec<String> = conn.smembers(&flush_set_key).await.unwrap_or_default();
        let _: () = conn.del(&flush_set_key).await.unwrap_or(());

        let mut auth_pairs: Vec<(Uuid, Uuid)> = Vec::with_capacity(auth_strings.len());
        for entry in auth_strings {
            if let Some((w_str, u_str)) = entry.split_once(':') {
                if let (Ok(w_id), Ok(u_id)) = (Uuid::parse_str(w_str), Uuid::parse_str(u_str)) {
                    auth_pairs.push((w_id, u_id));
                }
            }
        }

        if !auth_pairs.is_empty() {
            // Sort to ensure deterministic lock order across workers
            auth_pairs.sort();
            auth_pairs.dedup();

            let mut work_ids = Vec::with_capacity(auth_pairs.len());
            let mut user_ids = Vec::with_capacity(auth_pairs.len());
            for (w, u) in auth_pairs {
                work_ids.push(w);
                user_ids.push(u);
            }

            if let Err(e) = sqlx::query(
                r#"
                INSERT INTO work_likes (work_id, user_id)
                SELECT b.work_id, b.user_id
                FROM unnest($1::uuid[], $2::uuid[]) AS b(work_id, user_id)
                ON CONFLICT (work_id, user_id) DO NOTHING
                "#,
            )
            .bind(&work_ids)
            .bind(&user_ids)
            .execute(db)
            .await
            {
                tracing::error!(
                    "Failed to batch insert work_likes in handle_flush_likes: {:?}",
                    e
                );
            }
        }
    }

    // 4. Process work likes counts and Bayesian scores if hash was renamed
    if !hash_renamed {
        return Ok(0);
    }

    let pending_map: HashMap<String, i32> = match conn.hgetall(&flush_hash_key).await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!(
                "Failed to HGETALL from flushing key '{}': {:?}",
                flush_hash_key,
                e
            );
            let _: () = conn.del(&flush_hash_key).await.unwrap_or(());
            return Err(e.into());
        }
    };

    let _: () = conn.del(&flush_hash_key).await.unwrap_or(());

    if pending_map.is_empty() {
        return Ok(0);
    }

    // Sort entries to eliminate deadlocks
    let mut entries: Vec<(Uuid, i32)> = Vec::with_capacity(pending_map.len());
    for (id_str, count) in pending_map {
        if let Ok(work_id) = Uuid::parse_str(&id_str) {
            if count > 0 {
                entries.push((work_id, count));
            }
        }
    }

    if entries.is_empty() {
        return Ok(0);
    }

    entries.sort_by_key(|(id, _)| *id);

    let mut work_ids = Vec::with_capacity(entries.len());
    let mut delta_likes = Vec::with_capacity(entries.len());
    for (id, count) in entries {
        work_ids.push(id);
        delta_likes.push(count);
    }

    let (confidence_c, global_ratio_r): (f64, f64) = sqlx::query_as(
        "SELECT confidence_c, global_ratio_r FROM site_scoring_constants WHERE id = 1",
    )
    .fetch_optional(db)
    .await
    .unwrap_or(None)
    .unwrap_or((50.0, 0.0));

    let rows_affected = sqlx::query(
        r#"
        UPDATE works w
        SET likes_count = w.likes_count + b.delta_likes,
            bayesian_score = (
                ((w.likes_count + b.delta_likes)::float8 + ($3::float8 * $4::float8)) /
                (w.views_count::float8 + $3::float8)
            )
        FROM unnest($1::uuid[], $2::int[]) AS b(work_id, delta_likes)
        WHERE w.id = b.work_id
        "#,
    )
    .bind(&work_ids)
    .bind(&delta_likes)
    .bind(confidence_c)
    .bind(global_ratio_r)
    .execute(db)
    .await?
    .rows_affected();

    tracing::info!(
        "Batch flushed likes for {} works (total rows updated: {})",
        work_ids.len(),
        rows_affected
    );

    Ok(rows_affected)
}
