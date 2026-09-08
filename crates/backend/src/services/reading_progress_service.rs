use crate::state::AppState;
use chrono::{DateTime, TimeZone, Utc};
use deadpool_redis::redis::AsyncCommands;
use shared::{
    models::{
        calculate_reading_time_minutes, calculate_remaining_time_minutes, format_reading_time,
        format_remaining_time, Chapter, CompletionStatus, ReadingHistoryItem, ReadingTimeEstimate,
        UpdateReadingProgressRequest, User, UserReadingState, Work, WorkProgressResponse,
    },
    AppError, AppResult,
};
use sqlx::Row;
use uuid::Uuid;

pub const REDIS_DIRTY_PROGRESS_SET: &str = "progress:dirty_keys";

pub fn redis_progress_key(user_id: &Uuid, work_id: &Uuid) -> String {
    format!("progress:{}:{}", user_id, work_id)
}

/// Records reading progress into the in-memory Redis buffer and enqueues the key for bulk DB flush.
pub async fn record_chapter_progress_buffered(
    state: &AppState,
    user: &User,
    work_id: Uuid,
    sequence_number: i32,
    req: UpdateReadingProgressRequest,
) -> AppResult<WorkProgressResponse> {
    if !user.reading_history_enabled {
        return get_work_reading_progress(state, Some(user), work_id, sequence_number).await;
    }

    let progress_percent = req.progress_percent.clamp(0.0, 100.0);
    let time_spent = req.time_spent_seconds.unwrap_or(0);
    let is_completed = req.is_completed.unwrap_or(progress_percent >= 95.0);

    // Sanity check: must have at least 15s dwell time OR 5% scroll progression OR is_completed
    if time_spent < 15 && progress_percent < 5.0 && !is_completed {
        return get_work_reading_progress(state, Some(user), work_id, sequence_number).await;
    }

    let work: Work = sqlx::query_as::<_, Work>(
        r#"
        SELECT id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status,
               is_locked, cover_image_url, minhash_signature, created_at, updated_at
        FROM works WHERE id = $1
        "#,
    )
    .bind(work_id)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound("Work not found".to_string()))?;

    let chapter: Option<Chapter> = sqlx::query_as::<_, Chapter>(
        r#"
        SELECT id, work_id, sequence_number, title, s3_blob_path, word_count,
               authors_note_before, authors_note_after, published_at, created_at, updated_at
        FROM chapters WHERE work_id = $1 AND sequence_number = $2
        "#,
    )
    .bind(work_id)
    .bind(sequence_number)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let chapter_id = chapter.as_ref().map(|c| c.id);
    let chapter_words = chapter.as_ref().map(|c| c.word_count).unwrap_or(0);
    let total_chapters = work.chapter_count.max(1);

    let reading_state = if sequence_number >= total_chapters && is_completed {
        match work.completion_status {
            CompletionStatus::Complete => UserReadingState::Completed,
            CompletionStatus::InProgress => UserReadingState::CaughtUpInProgress,
            CompletionStatus::Abandoned => UserReadingState::CaughtUpAbandoned,
        }
    } else {
        UserReadingState::Reading
    };

    let work_progress_percent = if total_chapters <= 1 {
        progress_percent
    } else {
        let completed_chaps = (sequence_number - 1).max(0) as f64;
        let cur_chap_fraction = progress_percent / 100.0;
        let total_fraction = (completed_chaps + cur_chap_fraction) / (total_chapters as f64);
        (total_fraction * 100.0).clamp(0.0, 100.0)
    };

    let now_ts = Utc::now().timestamp();
    let rkey = redis_progress_key(&user.id, &work_id);

    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let chapter_id_str = chapter_id.map(|id| id.to_string()).unwrap_or_default();
    let state_str = match reading_state {
        UserReadingState::Reading => "reading",
        UserReadingState::CaughtUpInProgress => "caught_up_in_progress",
        UserReadingState::Completed => "completed",
        UserReadingState::CaughtUpAbandoned => "caught_up_abandoned",
    };

    let fields = [
        ("user_id", user.id.to_string()),
        ("work_id", work_id.to_string()),
        ("chapter_id", chapter_id_str),
        ("sequence", sequence_number.to_string()),
        ("chapter_percent", progress_percent.to_string()),
        ("work_percent", work_progress_percent.to_string()),
        ("reading_state", state_str.to_string()),
        ("is_completed", is_completed.to_string()),
        ("time_spent", time_spent.to_string()),
        ("updated_at", now_ts.to_string()),
    ];

    let _: () = redis_conn.hset_multiple(&rkey, &fields).await.unwrap_or(());
    let _: () = redis_conn.expire(&rkey, 86400 * 7).await.unwrap_or(());

    let dirty_key_val = format!("{}:{}", user.id, work_id);
    let _: () = redis_conn
        .sadd(REDIS_DIRTY_PROGRESS_SET, dirty_key_val)
        .await
        .unwrap_or(());
    if is_completed {
        if let Some(chapter_id) = chapter_id {
            let _ = sqlx::query(
                r#"
            INSERT INTO user_chapter_progress (user_id, work_id, chapter_id, sequence_number, progress_percent, is_completed, time_spent_seconds, last_read_at)
            VALUES ($1, $2, $3, $4, 100.0, TRUE, $5, NOW())
            ON CONFLICT (user_id, chapter_id) DO UPDATE SET
                progress_percent = 100.0,
                is_completed = TRUE,
                time_spent_seconds = user_chapter_progress.time_spent_seconds + EXCLUDED.time_spent_seconds,
                last_read_at = NOW()
            "#
            )
            .bind(user.id)
            .bind(work_id)
            .bind(chapter_id)
            .bind(sequence_number)
            .bind(time_spent)
            .execute(state.db())
            .await;
        }
    }

    let wpm = user.reading_speed_wpm.max(50);
    let chap_tot = calculate_reading_time_minutes(chapter_words, wpm);
    let chap_rem = calculate_remaining_time_minutes(chapter_words, progress_percent / 100.0, wpm);

    let work_tot = calculate_reading_time_minutes(work.word_count, wpm);
    let work_rem =
        calculate_remaining_time_minutes(work.word_count, work_progress_percent / 100.0, wpm);

    Ok(WorkProgressResponse {
        work_id,
        last_read_chapter_id: chapter_id,
        last_read_chapter_sequence: sequence_number,
        chapter_progress_percent: progress_percent,
        work_progress_percent,
        reading_state,
        reading_state_label: reading_state.display_label().to_string(),
        chapter_estimate: ReadingTimeEstimate {
            total_minutes: chap_tot,
            remaining_minutes: chap_rem,
            formatted_total: format_reading_time(chap_tot),
            formatted_remaining: format_remaining_time(chap_rem),
        },
        work_estimate: ReadingTimeEstimate {
            total_minutes: work_tot,
            remaining_minutes: work_rem,
            formatted_total: format_reading_time(work_tot),
            formatted_remaining: format_remaining_time(work_rem),
        },
        last_read_at: Utc::now(),
    })
}

/// Fetches reading progress & time estimates for a work, checking Redis cache first, then PostgreSQL.
pub async fn get_work_reading_progress(
    state: &AppState,
    user_opt: Option<&User>,
    work_id: Uuid,
    sequence_number: i32,
) -> AppResult<WorkProgressResponse> {
    let work: Work = sqlx::query_as::<_, Work>(
        r#"
        SELECT id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status,
               is_locked, cover_image_url, minhash_signature, created_at, updated_at
        FROM works WHERE id = $1
        "#,
    )
    .bind(work_id)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound("Work not found".to_string()))?;

    let chapter: Option<Chapter> = sqlx::query_as::<_, Chapter>(
        r#"
        SELECT id, work_id, sequence_number, title, s3_blob_path, word_count,
               authors_note_before, authors_note_after, published_at, created_at, updated_at
        FROM chapters WHERE work_id = $1 AND sequence_number = $2
        "#,
    )
    .bind(work_id)
    .bind(sequence_number)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let chapter_id = chapter.as_ref().map(|c| c.id);
    let chapter_words = chapter.as_ref().map(|c| c.word_count).unwrap_or(0);
    let wpm = user_opt.map(|u| u.reading_speed_wpm).unwrap_or(200).max(50);

    let default_chap_tot = calculate_reading_time_minutes(chapter_words, wpm);
    let default_work_tot = calculate_reading_time_minutes(work.word_count, wpm);

    let user = match user_opt {
        Some(u) if u.reading_history_enabled => u,
        _ => {
            return Ok(WorkProgressResponse {
                work_id,
                last_read_chapter_id: chapter_id,
                last_read_chapter_sequence: sequence_number,
                chapter_progress_percent: 0.0,
                work_progress_percent: 0.0,
                reading_state: UserReadingState::Reading,
                reading_state_label: UserReadingState::Reading.display_label().to_string(),
                chapter_estimate: ReadingTimeEstimate {
                    total_minutes: default_chap_tot,
                    remaining_minutes: default_chap_tot,
                    formatted_total: format_reading_time(default_chap_tot),
                    formatted_remaining: format_reading_time(default_chap_tot),
                },
                work_estimate: ReadingTimeEstimate {
                    total_minutes: default_work_tot,
                    remaining_minutes: default_work_tot,
                    formatted_total: format_reading_time(default_work_tot),
                    formatted_remaining: format_reading_time(default_work_tot),
                },
                last_read_at: Utc::now(),
            });
        }
    };

    // 1. Check Redis in-memory cache
    let rkey = redis_progress_key(&user.id, &work_id);
    if let Ok(mut redis_conn) = state.redis().get().await {
        let cached: std::collections::HashMap<String, String> =
            redis_conn.hgetall(&rkey).await.unwrap_or_default();
        if !cached.is_empty() {
            let seq = cached
                .get("sequence")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(sequence_number);
            let chap_pct = cached
                .get("chapter_percent")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            let work_pct = cached
                .get("work_percent")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            let chap_id = cached
                .get("chapter_id")
                .and_then(|s| Uuid::parse_str(s).ok())
                .or(chapter_id);
            let state_str = cached
                .get("reading_state")
                .map(|s| s.as_str())
                .unwrap_or("reading");
            let reading_state = match state_str {
                "caught_up_in_progress" => UserReadingState::CaughtUpInProgress,
                "completed" => UserReadingState::Completed,
                "caught_up_abandoned" => UserReadingState::CaughtUpAbandoned,
                _ => UserReadingState::Reading,
            };
            let updated_at_ts = cached
                .get("updated_at")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or_else(|| Utc::now().timestamp());
            let last_read_at = Utc
                .timestamp_opt(updated_at_ts, 0)
                .single()
                .unwrap_or_else(Utc::now);

            let chap_rem = calculate_remaining_time_minutes(chapter_words, chap_pct / 100.0, wpm);
            let work_rem = calculate_remaining_time_minutes(work.word_count, work_pct / 100.0, wpm);

            return Ok(WorkProgressResponse {
                work_id,
                last_read_chapter_id: chap_id,
                last_read_chapter_sequence: seq,
                chapter_progress_percent: chap_pct,
                work_progress_percent: work_pct,
                reading_state,
                reading_state_label: reading_state.display_label().to_string(),
                chapter_estimate: ReadingTimeEstimate {
                    total_minutes: default_chap_tot,
                    remaining_minutes: chap_rem,
                    formatted_total: format_reading_time(default_chap_tot),
                    formatted_remaining: format_reading_time(chap_rem),
                },
                work_estimate: ReadingTimeEstimate {
                    total_minutes: default_work_tot,
                    remaining_minutes: work_rem,
                    formatted_total: format_reading_time(default_work_tot),
                    formatted_remaining: format_remaining_time(work_rem),
                },
                last_read_at,
            });
        }
    }

    // 2. Cache miss: Read from PostgreSQL user_work_progress
    let row = sqlx::query(
        r#"
        SELECT last_read_chapter_id, last_read_chapter_sequence, chapter_progress_percent,
               work_progress_percent, reading_state, last_read_at
        FROM user_work_progress
        WHERE user_id = $1 AND work_id = $2
        "#,
    )
    .bind(user.id)
    .bind(work_id)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    if let Some(r) = row {
        let last_read_chapter_id: Option<Uuid> = r.try_get("last_read_chapter_id").ok();
        let last_seq: i32 = r
            .try_get("last_read_chapter_sequence")
            .unwrap_or(sequence_number);
        let chap_pct: f64 = r.try_get("chapter_progress_percent").unwrap_or(0.0);
        let work_pct: f64 = r.try_get("work_progress_percent").unwrap_or(0.0);
        let reading_state: UserReadingState = r
            .try_get("reading_state")
            .unwrap_or(UserReadingState::Reading);
        let last_read_at: DateTime<Utc> = r.try_get("last_read_at").unwrap_or_else(|_| Utc::now());

        let chap_rem = calculate_remaining_time_minutes(chapter_words, chap_pct / 100.0, wpm);
        let work_rem = calculate_remaining_time_minutes(work.word_count, work_pct / 100.0, wpm);

        Ok(WorkProgressResponse {
            work_id,
            last_read_chapter_id,
            last_read_chapter_sequence: last_seq,
            chapter_progress_percent: chap_pct,
            work_progress_percent: work_pct,
            reading_state,
            reading_state_label: reading_state.display_label().to_string(),
            chapter_estimate: ReadingTimeEstimate {
                total_minutes: default_chap_tot,
                remaining_minutes: chap_rem,
                formatted_total: format_reading_time(default_chap_tot),
                formatted_remaining: format_reading_time(chap_rem),
            },
            work_estimate: ReadingTimeEstimate {
                total_minutes: default_work_tot,
                remaining_minutes: work_rem,
                formatted_total: format_reading_time(default_work_tot),
                formatted_remaining: format_remaining_time(work_rem),
            },
            last_read_at,
        })
    } else {
        Ok(WorkProgressResponse {
            work_id,
            last_read_chapter_id: chapter_id,
            last_read_chapter_sequence: sequence_number,
            chapter_progress_percent: 0.0,
            work_progress_percent: 0.0,
            reading_state: UserReadingState::Reading,
            reading_state_label: UserReadingState::Reading.display_label().to_string(),
            chapter_estimate: ReadingTimeEstimate {
                total_minutes: default_chap_tot,
                remaining_minutes: default_chap_tot,
                formatted_total: format_reading_time(default_chap_tot),
                formatted_remaining: format_reading_time(default_chap_tot),
            },
            work_estimate: ReadingTimeEstimate {
                total_minutes: default_work_tot,
                remaining_minutes: default_work_tot,
                formatted_total: format_reading_time(default_work_tot),
                formatted_remaining: format_reading_time(default_work_tot),
            },
            last_read_at: Utc::now(),
        })
    }
}

/// Fetches reading history for a user, optionally filtered by reading state.
pub async fn get_user_reading_history(
    state: &AppState,
    user: &User,
    state_filter: Option<UserReadingState>,
) -> AppResult<Vec<ReadingHistoryItem>> {
    let rows = if let Some(st) = state_filter {
        sqlx::query(
            r#"
            SELECT uwp.work_id, uwp.last_read_chapter_sequence, uwp.chapter_progress_percent,
                   uwp.work_progress_percent, uwp.reading_state, uwp.last_read_at,
                   w.title, w.slug, w.summary, w.rating, w.word_count, w.chapter_count,
                   w.completion_status
            FROM user_work_progress uwp
            JOIN works w ON uwp.work_id = w.id
            WHERE uwp.user_id = $1 AND uwp.reading_state = $2
            ORDER BY uwp.last_read_at DESC
            "#,
        )
        .bind(user.id)
        .bind(st)
        .fetch_all(state.db())
        .await
        .map_err(AppError::DatabaseError)?
    } else {
        sqlx::query(
            r#"
            SELECT uwp.work_id, uwp.last_read_chapter_sequence, uwp.chapter_progress_percent,
                   uwp.work_progress_percent, uwp.reading_state, uwp.last_read_at,
                   w.title, w.slug, w.summary, w.rating, w.word_count, w.chapter_count,
                   w.completion_status
            FROM user_work_progress uwp
            JOIN works w ON uwp.work_id = w.id
            WHERE uwp.user_id = $1
            ORDER BY uwp.last_read_at DESC
            "#,
        )
        .bind(user.id)
        .fetch_all(state.db())
        .await
        .map_err(AppError::DatabaseError)?
    };

    let wpm = user.reading_speed_wpm.max(50);
    let mut items = Vec::with_capacity(rows.len());

    for r in rows {
        let work_id: Uuid = r.try_get("work_id").map_err(AppError::DatabaseError)?;
        let title: String = r.try_get("title").unwrap_or_default();
        let slug: String = r.try_get("slug").unwrap_or_default();
        let summary: String = r.try_get("summary").unwrap_or_default();
        let rating: shared::models::ContentRating = r
            .try_get("rating")
            .unwrap_or(shared::models::ContentRating::General);
        let word_count: i32 = r.try_get("word_count").unwrap_or(0);
        let total_chapters: i32 = r.try_get("chapter_count").unwrap_or(1);
        let completion_status: CompletionStatus =
            r.try_get("completion_status").unwrap_or_default();

        let last_read_seq: i32 = r.try_get("last_read_chapter_sequence").unwrap_or(1);
        let chap_pct: f64 = r.try_get("chapter_progress_percent").unwrap_or(0.0);
        let work_pct: f64 = r.try_get("work_progress_percent").unwrap_or(0.0);
        let reading_state: UserReadingState = r
            .try_get("reading_state")
            .unwrap_or(UserReadingState::Reading);
        let last_read_at: DateTime<Utc> = r.try_get("last_read_at").unwrap_or_else(|_| Utc::now());

        // Authors
        let authors: Vec<String> = sqlx::query_scalar(
            "SELECT u.username FROM work_authors wa JOIN users u ON wa.user_id = u.id WHERE wa.work_id = $1 ORDER BY wa.is_owner DESC, u.username ASC"
        )
        .bind(work_id)
        .fetch_all(state.db())
        .await
        .unwrap_or_default();

        // Fandoms
        let fandom_rows = sqlx::query(
            "SELECT f.name, f.slug FROM work_fandoms wf JOIN fandoms f ON wf.fandom_id = f.id WHERE wf.work_id = $1 ORDER BY f.name ASC"
        )
        .bind(work_id)
        .fetch_all(state.db())
        .await
        .unwrap_or_default();

        let fandoms: Vec<(String, String)> = fandom_rows
            .into_iter()
            .map(|fr| {
                (
                    fr.try_get("name").unwrap_or_default(),
                    fr.try_get("slug").unwrap_or_default(),
                )
            })
            .collect();

        let remaining_mins = calculate_remaining_time_minutes(word_count, work_pct / 100.0, wpm);

        items.push(ReadingHistoryItem {
            work_id,
            title,
            slug,
            summary,
            authors,
            fandoms,
            rating: rating.display_name().to_string(),
            rating_class: rating.css_class().to_string(),
            completion_status_label: completion_status.label().to_string(),
            completion_status_class: completion_status.badge_class().to_string(),
            last_read_chapter_sequence: last_read_seq,
            total_chapters,
            chapter_progress_percent: chap_pct,
            work_progress_percent: work_pct,
            reading_state,
            reading_state_label: reading_state.display_label().to_string(),
            reading_state_badge_class: reading_state.badge_class().to_string(),
            remaining_minutes: remaining_mins,
            formatted_remaining: format_remaining_time(remaining_mins),
            last_read_at,
        });
    }

    Ok(items)
}

/// Removes a single work from the user's reading history.
pub async fn delete_work_progress(state: &AppState, user_id: Uuid, work_id: Uuid) -> AppResult<()> {
    let rkey = redis_progress_key(&user_id, &work_id);
    if let Ok(mut redis_conn) = state.redis().get().await {
        let _: () = redis_conn.del(&rkey).await.unwrap_or(());
        let dirty_key_val = format!("{}:{}", user_id, work_id);
        let _: () = redis_conn
            .srem(REDIS_DIRTY_PROGRESS_SET, dirty_key_val)
            .await
            .unwrap_or(());
    }

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;
    sqlx::query("DELETE FROM user_chapter_progress WHERE user_id = $1 AND work_id = $2")
        .bind(user_id)
        .bind(work_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    sqlx::query("DELETE FROM user_work_progress WHERE user_id = $1 AND work_id = $2")
        .bind(user_id)
        .bind(work_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;
    Ok(())
}

/// Clears all reading history for a user.
pub async fn clear_user_reading_history(state: &AppState, user_id: Uuid) -> AppResult<()> {
    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;
    sqlx::query("DELETE FROM user_chapter_progress WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    sqlx::query("DELETE FROM user_work_progress WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;
    Ok(())
}

/// Atomically pops dirty keys from Redis and bulk-flushes progress rows to PostgreSQL in a single multi-row query.
pub async fn flush_dirty_progress_batch(state: &AppState, batch_size: usize) -> AppResult<usize> {
    let mut redis_conn = match state.redis().get().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("Redis pool error during progress batch flush: {:?}", e);
            return Ok(0);
        }
    };

    let mut dirty_keys: Vec<String> = Vec::with_capacity(batch_size);
    for _ in 0..batch_size {
        let key: Option<String> = redis_conn
            .spop(REDIS_DIRTY_PROGRESS_SET)
            .await
            .unwrap_or(None);
        match key {
            Some(k) => dirty_keys.push(k),
            None => break,
        }
    }

    if dirty_keys.is_empty() {
        return Ok(0);
    }

    let mut user_ids = Vec::with_capacity(dirty_keys.len());
    let mut work_ids = Vec::with_capacity(dirty_keys.len());
    let mut chapter_ids: Vec<Option<Uuid>> = Vec::with_capacity(dirty_keys.len());
    let mut chapter_seqs = Vec::with_capacity(dirty_keys.len());
    let mut chapter_pcts = Vec::with_capacity(dirty_keys.len());
    let mut work_pcts = Vec::with_capacity(dirty_keys.len());
    let mut reading_states = Vec::with_capacity(dirty_keys.len());
    let mut last_read_ats = Vec::with_capacity(dirty_keys.len());

    for pair in &dirty_keys {
        let parts: Vec<&str> = pair.split(':').collect();
        if parts.len() != 2 {
            continue;
        }
        let u_id = match Uuid::parse_str(parts[0]) {
            Ok(id) => id,
            Err(_) => continue,
        };
        let w_id = match Uuid::parse_str(parts[1]) {
            Ok(id) => id,
            Err(_) => continue,
        };

        let rkey = redis_progress_key(&u_id, &w_id);
        let cached: std::collections::HashMap<String, String> =
            redis_conn.hgetall(&rkey).await.unwrap_or_default();

        if cached.is_empty() {
            continue;
        }

        let seq = cached
            .get("sequence")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(1);
        let chap_pct = cached
            .get("chapter_percent")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        let work_pct = cached
            .get("work_percent")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        let chap_id = cached
            .get("chapter_id")
            .and_then(|s| Uuid::parse_str(s).ok());
        let state_str = cached
            .get("reading_state")
            .map(|s| s.as_str())
            .unwrap_or("reading");
        let reading_state = match state_str {
            "caught_up_in_progress" => UserReadingState::CaughtUpInProgress,
            "completed" => UserReadingState::Completed,
            "caught_up_abandoned" => UserReadingState::CaughtUpAbandoned,
            _ => UserReadingState::Reading,
        };
        let updated_at_ts = cached
            .get("updated_at")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or_else(|| Utc::now().timestamp());
        let last_read_at = Utc
            .timestamp_opt(updated_at_ts, 0)
            .single()
            .unwrap_or_else(Utc::now);

        user_ids.push(u_id);
        work_ids.push(w_id);
        chapter_ids.push(chap_id);
        chapter_seqs.push(seq);
        chapter_pcts.push(chap_pct);
        work_pcts.push(work_pct);
        reading_states.push(reading_state);
        last_read_ats.push(last_read_at);
    }

    if user_ids.is_empty() {
        return Ok(0);
    }

    let count = user_ids.len();

    // Execute 1 multi-row batch query in PostgreSQL
    sqlx::query(
        r#"
        INSERT INTO user_work_progress (
            user_id, work_id, last_read_chapter_id, last_read_chapter_sequence,
            chapter_progress_percent, work_progress_percent, reading_state, last_read_at, updated_at
        )
        SELECT * FROM UNNEST(
            $1::uuid[],
            $2::uuid[],
            $3::uuid[],
            $4::int[],
            $5::float8[],
            $6::float8[],
            $7::user_reading_state[],
            $8::timestamptz[],
            $8::timestamptz[]
        )
        ON CONFLICT (user_id, work_id) DO UPDATE SET
            last_read_chapter_id = EXCLUDED.last_read_chapter_id,
            last_read_chapter_sequence = EXCLUDED.last_read_chapter_sequence,
            chapter_progress_percent = EXCLUDED.chapter_progress_percent,
            work_progress_percent = EXCLUDED.work_progress_percent,
            reading_state = EXCLUDED.reading_state,
            last_read_at = EXCLUDED.last_read_at,
            updated_at = EXCLUDED.updated_at
        "#,
    )
    .bind(&user_ids)
    .bind(&work_ids)
    .bind(&chapter_ids)
    .bind(&chapter_seqs)
    .bind(&chapter_pcts)
    .bind(&work_pcts)
    .bind(&reading_states)
    .bind(&last_read_ats)
    .execute(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(count)
}
