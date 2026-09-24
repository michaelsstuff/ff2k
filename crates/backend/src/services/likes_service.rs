use crate::state::AppState;
use deadpool_redis::redis::AsyncCommands;
use shared::{
    models::{User, Work},
    AppError, AppResult,
};
use uuid::Uuid;

pub const REDIS_PENDING_LIKES_KEY: &str = "ff2k:likes:pending";
pub const REDIS_PENDING_AUTH_LIKES_KEY: &str = "ff2k:likes:auth_pending";

/// Helper to fetch the current likes count, reading from Redis cache or falling back to PostgreSQL.
pub async fn get_or_cache_likes_count(
    state: &AppState,
    redis_conn: &mut deadpool_redis::Connection,
    work_id: Uuid,
) -> AppResult<i32> {
    let redis_likes_key = format!("work:{}:likes_count", work_id);
    let cached: Option<i32> = redis_conn.get(&redis_likes_key).await.unwrap_or(None);
    if let Some(count) = cached {
        return Ok(count);
    }

    let db_count: i32 = sqlx::query_scalar("SELECT likes_count FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_optional(state.db())
        .await
        .map_err(AppError::DatabaseError)?
        .unwrap_or(0);

    let _: () = deadpool_redis::redis::cmd("SETNX")
        .arg(&redis_likes_key)
        .arg(db_count)
        .query_async(redis_conn)
        .await
        .unwrap_or(());

    Ok(db_count)
}

/// Records a like from an authenticated user.
/// Checks existing like status in Redis and PostgreSQL, then atomically writes to the Redis buffer.
pub async fn record_user_like(
    state: &AppState,
    work_id: Uuid,
    user_id: Uuid,
) -> AppResult<(i32, bool)> {
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    // 1. Check if user already liked (Redis buffer or PostgreSQL)
    let auth_pair = format!("{}:{}", work_id, user_id);
    let recent_likes_key = format!("user:{}:recent_likes", user_id);

    let in_recent: bool = redis_conn
        .sismember(&recent_likes_key, work_id.to_string())
        .await
        .unwrap_or(false);
    let in_pending: bool = redis_conn
        .sismember(REDIS_PENDING_AUTH_LIKES_KEY, &auth_pair)
        .await
        .unwrap_or(false);

    let already_liked = if in_recent || in_pending {
        true
    } else {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM work_likes WHERE work_id = $1 AND user_id = $2)",
        )
        .bind(work_id)
        .bind(user_id)
        .fetch_one(state.db())
        .await
        .map_err(AppError::DatabaseError)?;
        exists
    };

    let base_count = get_or_cache_likes_count(state, &mut redis_conn, work_id).await?;

    if already_liked {
        return Ok((base_count, false));
    }

    // 2. User daily rate limit (e.g. max 100 likes / 24h)
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let rate_key = format!("user_likes_rate:{}:{}", user_id, today);
    let rate_count: i64 = redis_conn.incr(&rate_key, 1).await.unwrap_or(1);
    if rate_count == 1 {
        let _: () = redis_conn.expire(&rate_key, 86400).await.unwrap_or(());
    }
    if rate_count > 100 {
        return Err(AppError::RateLimitExceeded);
    }

    // 3. Atomically buffer like in Redis using a Pipeline
    let redis_likes_key = format!("work:{}:likes_count", work_id);
    let mut pipe = deadpool_redis::redis::pipe();
    pipe.atomic()
        .cmd("HINCRBY")
        .arg(REDIS_PENDING_LIKES_KEY)
        .arg(work_id.to_string())
        .arg(1)
        .cmd("SADD")
        .arg(REDIS_PENDING_AUTH_LIKES_KEY)
        .arg(&auth_pair)
        .cmd("SADD")
        .arg(&recent_likes_key)
        .arg(work_id.to_string())
        .cmd("EXPIRE")
        .arg(&recent_likes_key)
        .arg(60)
        .cmd("INCR")
        .arg(&redis_likes_key);

    let results: Vec<i64> = pipe
        .query_async(&mut redis_conn)
        .await
        .map_err(AppError::RedisError)?;

    // The last command was INCR on redis_likes_key
    let new_count = results.last().copied().unwrap_or((base_count + 1) as i64) as i32;

    Ok((new_count, true))
}

/// Records a like from an anonymous/guest reader after verifying proof of engagement.
/// Enforces subnet-bound token, time lock (5s), rate limiting, and subnet uniqueness.
pub async fn record_guest_like(
    state: &AppState,
    work_id: Uuid,
    client_ip: &str,
    token: &str,
) -> AppResult<(i32, bool)> {
    let subnet = crate::services::engagement_service::validate_engagement(
        state,
        work_id,
        client_ip,
        token,
        "subnet_rate",
        10, // Max 10 guest likes per subnet per 24h
    )
    .await?;

    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let work_subnets_key = format!("work:{}:subnets", work_id);
    let already_liked: bool = redis_conn
        .sismember(&work_subnets_key, &subnet)
        .await
        .unwrap_or(false);

    let base_count = get_or_cache_likes_count(state, &mut redis_conn, work_id).await?;

    if already_liked {
        return Ok((base_count, false));
    }

    // Atomically record guest like in Redis
    let redis_likes_key = format!("work:{}:likes_count", work_id);
    let mut pipe = deadpool_redis::redis::pipe();
    pipe.atomic()
        .cmd("SADD")
        .arg(&work_subnets_key)
        .arg(&subnet)
        .cmd("HINCRBY")
        .arg(REDIS_PENDING_LIKES_KEY)
        .arg(work_id.to_string())
        .arg(1)
        .cmd("INCR")
        .arg(&redis_likes_key);

    let results: Vec<i64> = pipe
        .query_async(&mut redis_conn)
        .await
        .map_err(AppError::RedisError)?;

    let new_count = results.last().copied().unwrap_or((base_count + 1) as i64) as i32;

    Ok((new_count, true))
}

pub async fn record_work_like(
    state: &AppState,
    work_id: Uuid,
    user_opt: Option<&User>,
    client_ip: &str,
    token_opt: Option<&str>,
) -> AppResult<(i32, bool)> {
    if let Some(user) = user_opt {
        record_user_like(state, work_id, user.id).await
    } else {
        let token = token_opt.ok_or_else(|| {
            AppError::BadRequest(
                "Reading engagement proof token required for guest likes".to_string(),
            )
        })?;
        record_guest_like(state, work_id, client_ip, token).await
    }
}

pub async fn fetch_user_liked_works(state: &AppState, user_id: Uuid) -> AppResult<Vec<Work>> {
    let mut works: Vec<Work> = sqlx::query_as::<_, Work>(
        r#"
        SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating, w.language, w.word_count, w.chapter_count,
               w.likes_count, w.views_count, w.bayesian_score, w.status, w.completion_status, w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
        FROM works w
        JOIN work_likes wl ON w.id = wl.work_id
        WHERE wl.user_id = $1 AND w.status = 'published'
        ORDER BY wl.created_at DESC
        "#,
    )
    .bind(user_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    // Read-your-writes eventual consistency jitter compensation:
    // If the user liked works within the last 60 seconds that haven't been flushed to DB yet, include them.
    if let Ok(mut redis_conn) = state.redis().get().await {
        let recent_key = format!("user:{}:recent_likes", user_id);
        let recent_ids: Vec<String> = redis_conn.smembers(&recent_key).await.unwrap_or_default();
        for id_str in recent_ids {
            if let Ok(w_id) = Uuid::parse_str(&id_str) {
                if !works.iter().any(|w| w.id == w_id) {
                    if let Ok(recent_work) =
                        crate::services::work_service::fetch_work_by_id(state, w_id).await
                    {
                        works.insert(0, recent_work);
                    }
                }
            }
        }
    }

    Ok(works)
}
