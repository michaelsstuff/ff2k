use crate::state::AppState;
use deadpool_redis::redis::AsyncCommands;
use shared::{
    crypto::{mask_ip_to_subnet, verify_ephemeral_like_token},
    models::{User, Work},
    AppError, AppResult,
};
use uuid::Uuid;

async fn fetch_cached_scoring_constants(redis_conn: &mut deadpool_redis::Connection) -> (f64, f64) {
    let vals: Vec<Option<f64>> = deadpool_redis::redis::cmd("HMGET")
        .arg("ff2k:scoring:constants")
        .arg("c")
        .arg("r")
        .query_async(redis_conn)
        .await
        .unwrap_or(vec![None, None]);

    let c = vals.first().copied().flatten().unwrap_or(50.0);
    let r = vals.get(1).copied().flatten().unwrap_or(0.0);
    (c, r)
}

/// Updates the work's likes count and bayesian score, returning the new likes count.
async fn increment_work_like_and_scoring(
    executor: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    work_id: Uuid,
    c: f64,
    r: f64,
) -> AppResult<i32> {
    let new_count: i32 = sqlx::query_scalar(
        r#"
        UPDATE works
        SET likes_count = likes_count + 1,
            bayesian_score = (likes_count + 1 + ($1::float8 * $2::float8)) / (views_count::float8 + $1::float8)
        WHERE id = $3
        RETURNING likes_count
        "#,
    )
    .bind(c)
    .bind(r)
    .bind(work_id)
    .fetch_one(&mut **executor)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(new_count)
}

/// Records a like from an authenticated user.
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

    let (c, r) = fetch_cached_scoring_constants(&mut redis_conn).await;

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let insert_res = sqlx::query(
        "INSERT INTO work_likes (work_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(work_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    if insert_res.rows_affected() > 0 {
        let new_count = increment_work_like_and_scoring(&mut tx, work_id, c, r).await?;

        tx.commit().await.map_err(AppError::DatabaseError)?;

        let redis_key = format!("work:{}:likes_count", work_id);
        let _: () = redis_conn.set(&redis_key, new_count).await.unwrap_or(());

        Ok((new_count, true))
    } else {
        tx.rollback().await.map_err(AppError::DatabaseError)?;
        let current_count: i32 = sqlx::query_scalar("SELECT likes_count FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_one(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

        Ok((current_count, false))
    }
}

/// Records a like from an anonymous/guest reader after verifying proof of engagement.
pub async fn record_guest_like(
    state: &AppState,
    work_id: Uuid,
    client_ip: &str,
    token: &str,
) -> AppResult<(i32, bool)> {
    let secret = &state.config().edge_hmac_secret;
    if !verify_ephemeral_like_token(token, &work_id, secret) {
        return Err(AppError::BadRequest(
            "Invalid or expired reading proof token. Please scroll and finish reading to like."
                .to_string(),
        ));
    }

    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let subnet = mask_ip_to_subnet(client_ip);
    let work_subnets_key = format!("work:{}:subnets", work_id);

    let already_liked: bool = redis_conn
        .sismember(&work_subnets_key, &subnet)
        .await
        .unwrap_or(false);

    if already_liked {
        let current_count: i32 = sqlx::query_scalar("SELECT likes_count FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_one(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

        return Ok((current_count, false));
    }

    let subnet_rate_key = format!("subnet_rate:{}:24h", subnet);
    let rate_count: i64 = redis_conn.incr(&subnet_rate_key, 1).await.unwrap_or(1);
    if rate_count == 1 {
        let _: () = redis_conn
            .expire(&subnet_rate_key, 86400)
            .await
            .unwrap_or(());
    }

    if rate_count > 10 {
        return Err(AppError::RateLimitExceeded);
    }

    let (c, r) = fetch_cached_scoring_constants(&mut redis_conn).await;
    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let new_count = increment_work_like_and_scoring(&mut tx, work_id, c, r).await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;

    let _: () = redis_conn
        .sadd(&work_subnets_key, &subnet)
        .await
        .unwrap_or(());
    let redis_likes_key = format!("work:{}:likes_count", work_id);
    let _: () = redis_conn
        .set(&redis_likes_key, new_count)
        .await
        .unwrap_or(());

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
    let works: Vec<Work> = sqlx::query_as::<_, Work>(
        r#"
        SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating, w.language, w.word_count, w.chapter_count,
               w.likes_count, w.views_count, w.bayesian_score, w.status, w.completion_status, w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
        FROM works w
        JOIN work_likes wl ON w.id = wl.work_id
        WHERE wl.user_id = $1 AND w.status = 'published'
        ORDER BY wl.created_at DESC
        "#
    )
    .bind(user_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(works)
}
