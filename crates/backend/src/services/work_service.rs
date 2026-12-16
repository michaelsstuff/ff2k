use crate::{services::tag_service, state::AppState};
use chrono::Utc;
use shared::{
    content::{calculate_word_count, sanitize_html},
    models::{
        Chapter, ChapterDetailsResponse, ContentRating, CreateChapterRequest, CreateWorkRequest,
        FandomTag, ScopedTagType, UpdateChapterRequest, UpdateWorkRequest, User, Work, WorkTag,
    },
    AppError, AppResult, BackgroundJob,
};
use sqlx::Row;
use uuid::Uuid;
use validator::Validate;

pub fn generate_slug_from_title(title: &str, id: Uuid) -> String {
    let base: String = title
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<&str>>()
        .join("-");

    if base.is_empty() {
        id.simple().to_string()[..8].to_string()
    } else {
        base
    }
}

#[derive(Debug, Clone)]
pub struct WorkFullMetadata {
    pub id: Uuid,
    pub title: String,
    pub slug: String,
    pub summary: String,
    pub authors_note: Option<String>,
    pub rating: ContentRating,
    pub language: String,
    pub word_count: i32,
    pub chapter_count: i32,
    pub likes_count: i32,
    pub views_count: i32,
    pub bayesian_score: f64,
    #[allow(dead_code)]
    pub status: shared::models::WorkStatus,
    pub completion_status: shared::models::CompletionStatus,
    #[allow(dead_code)]
    pub is_locked: bool,
    #[allow(dead_code)]
    pub cover_image_url: Option<String>,
    pub fandoms: Vec<FandomTag>,
    pub warnings: Vec<WorkTag>,
    pub categories: Vec<WorkTag>,
    pub relationships: Vec<String>,
    pub characters: Vec<String>,
    pub flavors: Vec<WorkTag>,
    pub authors: Vec<String>,
    #[allow(dead_code)]
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[allow(dead_code)]
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

pub async fn create_work(state: &AppState, user: &User, req: CreateWorkRequest) -> AppResult<Work> {
    req.validate()
        .map_err(|e| AppError::ValidationError(e.to_string()))?;

    if req.fandom_ids.is_empty() {
        return Err(AppError::ValidationError(
            "At least one fandom is required".to_string(),
        ));
    }

    if let Some(global_tags) = &req.global_tag_ids {
        if global_tags.len() > 10 {
            return Err(AppError::ValidationError(
                "A maximum of 10 global tags are permitted".to_string(),
            ));
        }
    }

    // Sanitize rich text fields
    let clean_summary = sanitize_html(&req.summary);
    let clean_authors_note = req.authors_note.as_deref().map(sanitize_html);

    let work_id = Uuid::new_v4();
    let mut slug = generate_slug_from_title(&req.title, work_id);

    let slug_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM works WHERE slug = $1)")
            .bind(&slug)
            .fetch_one(state.db())
            .await
            .unwrap_or(false);

    if slug_exists {
        slug = format!("{}-{}", slug, &work_id.simple().to_string()[..6]);
    }

    let language = req.language.unwrap_or_else(|| "en".to_string());
    let primary_fandom_id = req.fandom_ids[0];
    let completion_status = req.completion_status.unwrap_or_default();

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    // 1. Insert Work
    let work = sqlx::query_as::<_, Work>(
        r#"
        INSERT INTO works (id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status, is_locked)
        VALUES ($1, $2, $3, $4, $5, $6, $7, 0, 0, 0, 0, 0.0, 'draft', $8, FALSE)
        RETURNING id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status, is_locked, cover_image_url, minhash_signature, created_at, updated_at
        "#
    )
    .bind(work_id)
    .bind(&req.title)
    .bind(&slug)
    .bind(&clean_summary)
    .bind(&clean_authors_note)
    .bind(req.rating)
    .bind(&language)
    .bind(completion_status)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    // 2. Insert Author (Owner)
    sqlx::query(
        r#"
        INSERT INTO work_authors (work_id, user_id, is_owner, status)
        VALUES ($1, $2, TRUE, 'accepted')
        "#,
    )
    .bind(work_id)
    .bind(user.id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    // 3. Associate Fandoms
    for fandom_id in &req.fandom_ids {
        sqlx::query(
            "INSERT INTO work_fandoms (work_id, fandom_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(work_id)
        .bind(fandom_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }

    // 4. Associate Global Tags
    if let Some(global_tags) = &req.global_tag_ids {
        for tag_id in global_tags {
            sqlx::query(
                "INSERT INTO work_global_tags (work_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
            )
            .bind(work_id)
            .bind(tag_id)
            .execute(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?;
        }
    }

    tx.commit().await.map_err(AppError::DatabaseError)?;

    // 5. Resolve and associate Character & Relationship tags (with alias mapping)
    if let Some(char_tags) = &req.character_tags {
        let resolved_char_ids = tag_service::resolve_or_create_scoped_tags(
            state,
            primary_fandom_id,
            ScopedTagType::Character,
            char_tags,
        )
        .await?;

        for tag_id in resolved_char_ids {
            let _ = sqlx::query(
                "INSERT INTO work_scoped_tags (work_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
            )
            .bind(work_id)
            .bind(tag_id)
            .execute(state.db())
            .await;
        }
    }

    if let Some(rel_tags) = &req.relation_tags {
        let resolved_rel_ids = tag_service::resolve_or_create_scoped_tags(
            state,
            primary_fandom_id,
            ScopedTagType::Relation,
            rel_tags,
        )
        .await?;

        for tag_id in resolved_rel_ids {
            let _ = sqlx::query(
                "INSERT INTO work_scoped_tags (work_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
            )
            .bind(work_id)
            .bind(tag_id)
            .execute(state.db())
            .await;
        }
    }

    Ok(work)
}

pub async fn check_work_authorization(
    state: &AppState,
    work_id: Uuid,
    user_id: Uuid,
    require_owner: bool,
) -> AppResult<()> {
    let authorized: bool = if require_owner {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM work_authors WHERE work_id = $1 AND user_id = $2 AND is_owner = TRUE AND status = 'accepted')"
        )
        .bind(work_id)
        .bind(user_id)
        .fetch_one(state.db())
        .await
        .map_err(AppError::DatabaseError)?
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM work_authors WHERE work_id = $1 AND user_id = $2 AND status = 'accepted')"
        )
        .bind(work_id)
        .bind(user_id)
        .fetch_one(state.db())
        .await
        .map_err(AppError::DatabaseError)?
    };

    if !authorized {
        return Err(AppError::Forbidden(
            "You do not have permission to manage this work".to_string(),
        ));
    }
    Ok(())
}

pub async fn update_work(
    state: &AppState,
    user: &User,
    work_id: Uuid,
    req: UpdateWorkRequest,
) -> AppResult<Work> {
    req.validate()
        .map_err(|e| AppError::ValidationError(e.to_string()))?;

    check_work_authorization(state, work_id, user.id, false).await?;

    if req.fandom_ids.is_empty() {
        return Err(AppError::ValidationError(
            "At least one fandom is required".to_string(),
        ));
    }

    if let Some(global_tags) = &req.global_tag_ids {
        if global_tags.len() > 10 {
            return Err(AppError::ValidationError(
                "A maximum of 10 global tags are permitted".to_string(),
            ));
        }
    }

    let clean_summary = sanitize_html(&req.summary);
    let clean_authors_note = req.authors_note.as_deref().map(sanitize_html);
    let language = req.language.unwrap_or_else(|| "en".to_string());
    let primary_fandom_id = req.fandom_ids[0];

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let work = sqlx::query_as::<_, Work>(
        r#"
        UPDATE works
        SET title = $1,
            summary = $2,
            authors_note = $3,
            rating = $4,
            completion_status = $5,
            status = COALESCE($6, status),
            language = $7,
            updated_at = NOW()
        WHERE id = $8
        RETURNING id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status, is_locked, cover_image_url, minhash_signature, created_at, updated_at
        "#
    )
    .bind(&req.title)
    .bind(&clean_summary)
    .bind(&clean_authors_note)
    .bind(req.rating)
    .bind(req.completion_status)
    .bind(req.status)
    .bind(&language)
    .bind(work_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    // Update Fandoms
    sqlx::query("DELETE FROM work_fandoms WHERE work_id = $1")
        .bind(work_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    for fandom_id in &req.fandom_ids {
        sqlx::query(
            "INSERT INTO work_fandoms (work_id, fandom_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(work_id)
        .bind(fandom_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }

    // Update Global Tags
    sqlx::query("DELETE FROM work_global_tags WHERE work_id = $1")
        .bind(work_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    if let Some(global_tags) = &req.global_tag_ids {
        for tag_id in global_tags {
            sqlx::query(
                "INSERT INTO work_global_tags (work_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
            )
            .bind(work_id)
            .bind(tag_id)
            .execute(&mut *tx)
            .await
            .map_err(AppError::DatabaseError)?;
        }
    }

    // Update Scoped Tags
    sqlx::query("DELETE FROM work_scoped_tags WHERE work_id = $1")
        .bind(work_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;

    if let Some(char_tags) = &req.character_tags {
        let resolved_char_ids = tag_service::resolve_or_create_scoped_tags(
            state,
            primary_fandom_id,
            ScopedTagType::Character,
            char_tags,
        )
        .await?;

        for tag_id in resolved_char_ids {
            let _ = sqlx::query(
                "INSERT INTO work_scoped_tags (work_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
            )
            .bind(work_id)
            .bind(tag_id)
            .execute(state.db())
            .await;
        }
    }

    if let Some(rel_tags) = &req.relation_tags {
        let resolved_rel_ids = tag_service::resolve_or_create_scoped_tags(
            state,
            primary_fandom_id,
            ScopedTagType::Relation,
            rel_tags,
        )
        .await?;

        for tag_id in resolved_rel_ids {
            let _ = sqlx::query(
                "INSERT INTO work_scoped_tags (work_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
            )
            .bind(work_id)
            .bind(tag_id)
            .execute(state.db())
            .await;
        }
    }

    let _ = state.storage().delete_work_exports(work_id).await;
    let _ = sqlx::query(
        "UPDATE works SET export_status = 'stale', export_failure_reason = NULL WHERE id = $1 AND export_status = 'failed'",
    )
    .bind(work_id)
    .execute(state.db())
    .await;

    Ok(work)
}

pub async fn delete_work(state: &AppState, user: &User, work_id: Uuid) -> AppResult<()> {
    check_work_authorization(state, work_id, user.id, true).await?;

    // Foreign keys cascade in DB for chapters, work_authors, work_fandoms, etc.
    sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

    let _ = state.storage().delete_work_exports(work_id).await;

    Ok(())
}

pub async fn create_chapter(
    state: &AppState,
    user: &User,
    work_id: Uuid,
    req: CreateChapterRequest,
) -> AppResult<ChapterDetailsResponse> {
    req.validate()
        .map_err(|e| AppError::ValidationError(e.to_string()))?;

    // 1. Check ownership / collaboration permission
    let is_authorized: bool = sqlx::query_scalar(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM work_authors
            WHERE work_id = $1 AND user_id = $2 AND status = 'accepted'
        )
        "#,
    )
    .bind(work_id)
    .bind(user.id)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    if !is_authorized {
        return Err(AppError::Forbidden(
            "You do not have permission to add chapters to this work".to_string(),
        ));
    }

    // 2. Sanitize HTML content & compute word count
    let clean_html = sanitize_html(&req.content);
    let word_count = calculate_word_count(&clean_html);
    let clean_note_before = req.authors_note_before.as_deref().map(sanitize_html);
    let clean_note_after = req.authors_note_after.as_deref().map(sanitize_html);

    // 3. Determine sequence number
    let next_seq: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence_number), 0) + 1 FROM chapters WHERE work_id = $1",
    )
    .bind(work_id)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let chapter_id = Uuid::new_v4();

    // 4. Upload HTML Blob to S3 / MinIO
    let s3_path = state
        .storage()
        .upload_chapter_html(work_id, chapter_id, clean_html.clone())
        .await?;

    let is_published = req.publish.unwrap_or(true);
    let published_at = if is_published { Some(Utc::now()) } else { None };

    // 5. Database transaction
    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let chapter = sqlx::query_as::<_, Chapter>(
        r#"
        INSERT INTO chapters (id, work_id, sequence_number, title, s3_blob_path, word_count, authors_note_before, authors_note_after, published_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id, work_id, sequence_number, title, s3_blob_path, word_count, authors_note_before, authors_note_after, published_at, created_at, updated_at
        "#
    )
    .bind(chapter_id)
    .bind(work_id)
    .bind(next_seq)
    .bind(&req.title)
    .bind(&s3_path)
    .bind(word_count)
    .bind(&clean_note_before)
    .bind(&clean_note_after)
    .bind(published_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    // Update Work counters & status
    sqlx::query(
        r#"
        UPDATE works
        SET word_count = word_count + $1,
            chapter_count = chapter_count + 1,
            status = CASE WHEN status = 'draft' AND $2 = TRUE THEN 'published'::work_status ELSE status END,
            completion_status = CASE WHEN completion_status = 'abandoned' AND $2 = TRUE THEN 'in_progress'::completion_status ELSE completion_status END,
            updated_at = NOW()
        WHERE id = $3
        "#
    )
    .bind(word_count)
    .bind(is_published)
    .bind(work_id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;

    // 6. Dispatch background jobs
    let _ = state
        .dispatcher()
        .dispatch(BackgroundJob::FingerprintWork {
            work_id,
            chapter_id,
        })
        .await;

    if is_published {
        let _ = state
            .dispatcher()
            .dispatch(BackgroundJob::NotifySubscribers {
                work_id,
                chapter_title: req.title.clone(),
                chapter_sequence: next_seq,
            })
            .await;
    }

    let _ = state.storage().delete_work_exports(work_id).await;
    let _ = sqlx::query(
        "UPDATE works SET export_status = 'stale', export_failure_reason = NULL WHERE id = $1 AND export_status = 'failed'",
    )
    .bind(work_id)
    .execute(state.db())
    .await;

    Ok(ChapterDetailsResponse {
        id: chapter.id,
        work_id: chapter.work_id,
        sequence_number: chapter.sequence_number,
        title: chapter.title,
        content_html: clean_html,
        word_count: chapter.word_count,
        authors_note_before: chapter.authors_note_before,
        authors_note_after: chapter.authors_note_after,
        published_at: chapter.published_at,
        created_at: chapter.created_at,
        updated_at: chapter.updated_at,
        engagement_token: None,
    })
}

pub async fn get_chapter_details(
    state: &AppState,
    work_id: Uuid,
    sequence_number: i32,
) -> AppResult<ChapterDetailsResponse> {
    let chapter = sqlx::query_as::<_, Chapter>(
        r#"
        SELECT id, work_id, sequence_number, title, s3_blob_path, word_count,
               authors_note_before, authors_note_after, published_at, created_at, updated_at
        FROM chapters
        WHERE work_id = $1 AND sequence_number = $2 AND is_quarantined = FALSE
        "#,
    )
    .bind(work_id)
    .bind(sequence_number)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| {
        AppError::NotFound(format!(
            "Chapter {} not found for work {}",
            sequence_number, work_id
        ))
    })?;

    // Load HTML blob from S3 / MinIO
    let content_html = state
        .storage()
        .fetch_chapter_html(&chapter.s3_blob_path)
        .await?;

    Ok(ChapterDetailsResponse {
        id: chapter.id,
        work_id: chapter.work_id,
        sequence_number: chapter.sequence_number,
        title: chapter.title,
        content_html,
        word_count: chapter.word_count,
        authors_note_before: chapter.authors_note_before,
        authors_note_after: chapter.authors_note_after,
        published_at: chapter.published_at,
        created_at: chapter.created_at,
        updated_at: chapter.updated_at,
        engagement_token: None,
    })
}

pub async fn update_chapter(
    state: &AppState,
    user: &User,
    work_id: Uuid,
    sequence_number: i32,
    req: UpdateChapterRequest,
) -> AppResult<ChapterDetailsResponse> {
    req.validate()
        .map_err(|e| AppError::ValidationError(e.to_string()))?;

    check_work_authorization(state, work_id, user.id, false).await?;

    let existing = sqlx::query_as::<_, Chapter>(
        r#"
        SELECT id, work_id, sequence_number, title, s3_blob_path, word_count,
               authors_note_before, authors_note_after, published_at, created_at, updated_at
        FROM chapters
        WHERE work_id = $1 AND sequence_number = $2
        "#,
    )
    .bind(work_id)
    .bind(sequence_number)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| {
        AppError::NotFound(format!(
            "Chapter {} not found for work {}",
            sequence_number, work_id
        ))
    })?;

    let clean_html = sanitize_html(&req.content);
    let new_word_count = calculate_word_count(&clean_html);
    let word_count_diff = new_word_count - existing.word_count;
    let clean_note_before = req.authors_note_before.as_deref().map(sanitize_html);
    let clean_note_after = req.authors_note_after.as_deref().map(sanitize_html);

    let is_newly_published = req.publish == Some(true) && existing.published_at.is_none();
    let published_at = match req.publish {
        Some(true) => existing.published_at.or_else(|| Some(Utc::now())),
        Some(false) => None,
        None => existing.published_at,
    };

    // Re-upload HTML blob to S3
    state
        .storage()
        .upload_chapter_html(work_id, existing.id, clean_html.clone())
        .await?;

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let updated_chapter = sqlx::query_as::<_, Chapter>(
        r#"
        UPDATE chapters
        SET title = $1,
            word_count = $2,
            authors_note_before = $3,
            authors_note_after = $4,
            published_at = $5,
            updated_at = NOW()
        WHERE id = $6
        RETURNING id, work_id, sequence_number, title, s3_blob_path, word_count, authors_note_before, authors_note_after, published_at, created_at, updated_at
        "#
    )
    .bind(&req.title)
    .bind(new_word_count)
    .bind(&clean_note_before)
    .bind(&clean_note_after)
    .bind(published_at)
    .bind(existing.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    sqlx::query(
        r#"
        UPDATE works
        SET word_count = GREATEST(word_count + $1, 0),
            updated_at = NOW()
        WHERE id = $2
        "#,
    )
    .bind(word_count_diff)
    .bind(work_id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;

    let _ = state
        .dispatcher()
        .dispatch(BackgroundJob::FingerprintWork {
            work_id,
            chapter_id: existing.id,
        })
        .await;

    if is_newly_published {
        let _ = state
            .dispatcher()
            .dispatch(BackgroundJob::NotifySubscribers {
                work_id,
                chapter_title: req.title.clone(),
                chapter_sequence: sequence_number,
            })
            .await;
    }

    let _ = state.storage().delete_work_exports(work_id).await;
    let _ = sqlx::query(
        "UPDATE works SET export_status = 'stale', export_failure_reason = NULL WHERE id = $1 AND export_status = 'failed'",
    )
    .bind(work_id)
    .execute(state.db())
    .await;

    Ok(ChapterDetailsResponse {
        id: updated_chapter.id,
        work_id: updated_chapter.work_id,
        sequence_number: updated_chapter.sequence_number,
        title: updated_chapter.title,
        content_html: clean_html,
        word_count: updated_chapter.word_count,
        authors_note_before: updated_chapter.authors_note_before,
        authors_note_after: updated_chapter.authors_note_after,
        published_at: updated_chapter.published_at,
        created_at: updated_chapter.created_at,
        updated_at: updated_chapter.updated_at,
        engagement_token: None,
    })
}

pub async fn delete_chapter(
    state: &AppState,
    user: &User,
    work_id: Uuid,
    sequence_number: i32,
) -> AppResult<()> {
    check_work_authorization(state, work_id, user.id, false).await?;

    let existing = sqlx::query_as::<_, Chapter>(
        "SELECT id, work_id, sequence_number, title, s3_blob_path, word_count, authors_note_before, authors_note_after, published_at, created_at, updated_at FROM chapters WHERE work_id = $1 AND sequence_number = $2"
    )
    .bind(work_id)
    .bind(sequence_number)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound(format!("Chapter {} not found for work {}", sequence_number, work_id)))?;

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    sqlx::query("DELETE FROM chapters WHERE id = $1")
        .bind(existing.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    sqlx::query(
        "UPDATE chapters SET sequence_number = sequence_number - 1 WHERE work_id = $1 AND sequence_number > $2"
    )
    .bind(work_id)
    .bind(sequence_number)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    sqlx::query(
        r#"
        UPDATE works
        SET chapter_count = GREATEST(chapter_count - 1, 0),
            word_count = GREATEST(word_count - $1, 0),
            updated_at = NOW()
        WHERE id = $2
        "#,
    )
    .bind(existing.word_count)
    .bind(work_id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;

    let _ = state.storage().delete_work_exports(work_id).await;
    let _ = sqlx::query(
        "UPDATE works SET export_status = 'stale', export_failure_reason = NULL WHERE id = $1 AND export_status = 'failed'",
    )
    .bind(work_id)
    .execute(state.db())
    .await;

    Ok(())
}

pub async fn fetch_work_author_chapters(
    state: &AppState,
    work_id: Uuid,
) -> AppResult<Vec<Chapter>> {
    let chapters = sqlx::query_as::<_, Chapter>(
        r#"
        SELECT id, work_id, sequence_number, title, s3_blob_path, word_count,
               authors_note_before, authors_note_after, published_at, created_at, updated_at
        FROM chapters
        WHERE work_id = $1
        ORDER BY sequence_number ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(chapters)
}
pub async fn fetch_published_chapters(state: &AppState, work_id: Uuid) -> AppResult<Vec<Chapter>> {
    let chapters = sqlx::query_as::<_, Chapter>(
        r#"
        SELECT id, work_id, sequence_number, title, s3_blob_path, word_count,
               authors_note_before, authors_note_after, published_at, created_at, updated_at
        FROM chapters
        WHERE work_id = $1 AND published_at IS NOT NULL
        ORDER BY sequence_number ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(chapters)
}

pub async fn fetch_work_tag_ids(
    state: &AppState,
    work_id: Uuid,
) -> AppResult<(Vec<Uuid>, Vec<Uuid>)> {
    let fandom_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT fandom_id FROM work_fandoms WHERE work_id = $1")
            .bind(work_id)
            .fetch_all(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

    let global_tag_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT tag_id FROM work_global_tags WHERE work_id = $1")
            .bind(work_id)
            .fetch_all(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

    Ok((fandom_ids, global_tag_ids))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TagMatchMode {
    #[default]
    All,
    Any,
}

impl TagMatchMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            TagMatchMode::All => "all",
            TagMatchMode::Any => "any",
        }
    }

    pub fn parse_or(value: Option<&str>, default: Self) -> Self {
        match value.map(|s| s.trim().to_lowercase()).as_deref() {
            Some("all") | Some("and") => TagMatchMode::All,
            Some("any") | Some("or") => TagMatchMode::Any,
            _ => default,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListWorksFilter {
    pub fandom_id: Option<Uuid>,
    pub fandom_slug: Option<String>,
    pub include_fandoms: Vec<String>,
    pub exclude_fandoms: Vec<String>,
    pub fandom_mode: TagMatchMode,
    pub include_scoped_tags: Vec<String>,
    pub exclude_scoped_tags: Vec<String>,
    pub scoped_tag_mode: TagMatchMode,
    pub include_global_tags: Vec<String>,
    pub exclude_global_tags: Vec<String>,
    pub global_tag_mode: TagMatchMode,
    pub include_ratings: Vec<ContentRating>,
    pub exclude_ratings: Vec<ContentRating>,
    pub include_statuses: Vec<shared::models::CompletionStatus>,
    pub min_words: Option<i32>,
    pub max_words: Option<i32>,
    pub language: Option<String>,
    pub author: Option<String>,
    pub query: Option<String>,
    pub sort: Option<shared::models::WorkSortOrder>,
    pub is_adult_verified: bool,
    pub limit: i64,
    pub offset: i64,
}

impl Default for ListWorksFilter {
    fn default() -> Self {
        Self {
            fandom_id: None,
            fandom_slug: None,
            include_fandoms: Vec::new(),
            exclude_fandoms: Vec::new(),
            fandom_mode: TagMatchMode::Any,
            include_scoped_tags: Vec::new(),
            exclude_scoped_tags: Vec::new(),
            scoped_tag_mode: TagMatchMode::All,
            include_global_tags: Vec::new(),
            exclude_global_tags: Vec::new(),
            global_tag_mode: TagMatchMode::All,
            include_ratings: Vec::new(),
            exclude_ratings: Vec::new(),
            include_statuses: Vec::new(),
            min_words: None,
            max_words: None,
            language: None,
            author: None,
            query: None,
            sort: None,
            is_adult_verified: false,
            limit: 20,
            offset: 0,
        }
    }
}

fn rating_db_str(r: ContentRating) -> &'static str {
    match r {
        ContentRating::General => "general",
        ContentRating::Teen => "teen",
        ContentRating::Mature => "mature",
        ContentRating::Explicit => "explicit",
    }
}

fn status_db_str(s: shared::models::CompletionStatus) -> &'static str {
    match s {
        shared::models::CompletionStatus::InProgress => "in_progress",
        shared::models::CompletionStatus::Complete => "complete",
        shared::models::CompletionStatus::Abandoned => "abandoned",
    }
}

fn append_work_filter_clauses(
    builder: &mut sqlx::QueryBuilder<'_, sqlx::Postgres>,
    filter: &ListWorksFilter,
) {
    builder.push(" WHERE w.status = 'published' ");

    if !filter.is_adult_verified {
        builder.push(" AND w.rating != 'explicit' ");
    }

    if let Some(fandom_id) = filter.fandom_id {
        builder
            .push(" AND EXISTS (SELECT 1 FROM work_fandoms wf WHERE wf.work_id = w.id AND wf.fandom_id = ")
            .push_bind(fandom_id)
            .push(") ");
    }

    // Merge legacy single fandom_slug with include_fandoms
    let mut inc_fandoms: Vec<String> = filter
        .include_fandoms
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(slug) = filter
        .fandom_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !inc_fandoms.iter().any(|s| s.eq_ignore_ascii_case(slug)) {
            inc_fandoms.push(slug.to_string());
        }
    }

    if !inc_fandoms.is_empty() {
        match filter.fandom_mode {
            TagMatchMode::Any => {
                builder
                    .push(" AND EXISTS (SELECT 1 FROM work_fandoms wf JOIN fandoms f ON f.id = wf.fandom_id WHERE wf.work_id = w.id AND f.slug = ANY(")
                    .push_bind(inc_fandoms)
                    .push(")) ");
            }
            TagMatchMode::All => {
                for slug in inc_fandoms {
                    builder
                        .push(" AND EXISTS (SELECT 1 FROM work_fandoms wf JOIN fandoms f ON f.id = wf.fandom_id WHERE wf.work_id = w.id AND f.slug = ")
                        .push_bind(slug)
                        .push(") ");
                }
            }
        }
    }

    let exc_fandoms: Vec<String> = filter
        .exclude_fandoms
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !exc_fandoms.is_empty() {
        builder
            .push(" AND NOT EXISTS (SELECT 1 FROM work_fandoms wf JOIN fandoms f ON f.id = wf.fandom_id WHERE wf.work_id = w.id AND f.slug = ANY(")
            .push_bind(exc_fandoms)
            .push(")) ");
    }

    // Global tags (Warnings, Categories, Flavors/Tropes)
    let inc_global: Vec<String> = filter
        .include_global_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !inc_global.is_empty() {
        match filter.global_tag_mode {
            TagMatchMode::Any => {
                builder
                    .push(" AND EXISTS (SELECT 1 FROM work_global_tags wgt JOIN global_tags gt ON gt.id = wgt.tag_id WHERE wgt.work_id = w.id AND gt.slug = ANY(")
                    .push_bind(inc_global)
                    .push(")) ");
            }
            TagMatchMode::All => {
                for slug in inc_global {
                    builder
                        .push(" AND EXISTS (SELECT 1 FROM work_global_tags wgt JOIN global_tags gt ON gt.id = wgt.tag_id WHERE wgt.work_id = w.id AND gt.slug = ")
                        .push_bind(slug)
                        .push(") ");
                }
            }
        }
    }

    let exc_global: Vec<String> = filter
        .exclude_global_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !exc_global.is_empty() {
        builder
            .push(" AND NOT EXISTS (SELECT 1 FROM work_global_tags wgt JOIN global_tags gt ON gt.id = wgt.tag_id WHERE wgt.work_id = w.id AND gt.slug = ANY(")
            .push_bind(exc_global)
            .push(")) ");
    }

    // Scoped tags (Relationships & Characters) with transparent canonical alias resolution
    let inc_scoped: Vec<String> = filter
        .include_scoped_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !inc_scoped.is_empty() {
        match filter.scoped_tag_mode {
            TagMatchMode::Any => {
                let lower_names: Vec<String> =
                    inc_scoped.iter().map(|s| s.to_lowercase()).collect();
                let norm_names: Vec<String> = inc_scoped
                    .iter()
                    .map(|s| tag_service::normalize_tag_string(s))
                    .collect();
                builder
                    .push(" AND EXISTS (SELECT 1 FROM work_scoped_tags wst JOIN scoped_tags st ON st.id = wst.tag_id WHERE wst.work_id = w.id AND (LOWER(st.canonical_name) = ANY(")
                    .push_bind(lower_names)
                    .push(") OR EXISTS (SELECT 1 FROM tag_aliases ta WHERE ta.scoped_tag_id = st.id AND ta.normalized_alias = ANY(")
                    .push_bind(norm_names)
                    .push(")))) ");
            }
            TagMatchMode::All => {
                for raw in inc_scoped {
                    let lower = raw.to_lowercase();
                    let norm = tag_service::normalize_tag_string(&raw);
                    builder
                        .push(" AND EXISTS (SELECT 1 FROM work_scoped_tags wst JOIN scoped_tags st ON st.id = wst.tag_id WHERE wst.work_id = w.id AND (LOWER(st.canonical_name) = ")
                        .push_bind(lower)
                        .push(" OR EXISTS (SELECT 1 FROM tag_aliases ta WHERE ta.scoped_tag_id = st.id AND ta.normalized_alias = ")
                        .push_bind(norm)
                        .push("))) ");
                }
            }
        }
    }

    let exc_scoped: Vec<String> = filter
        .exclude_scoped_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !exc_scoped.is_empty() {
        let lower_names: Vec<String> = exc_scoped.iter().map(|s| s.to_lowercase()).collect();
        let norm_names: Vec<String> = exc_scoped
            .iter()
            .map(|s| tag_service::normalize_tag_string(s))
            .collect();
        builder
            .push(" AND NOT EXISTS (SELECT 1 FROM work_scoped_tags wst JOIN scoped_tags st ON st.id = wst.tag_id WHERE wst.work_id = w.id AND (LOWER(st.canonical_name) = ANY(")
            .push_bind(lower_names)
            .push(") OR EXISTS (SELECT 1 FROM tag_aliases ta WHERE ta.scoped_tag_id = st.id AND ta.normalized_alias = ANY(")
            .push_bind(norm_names)
            .push(")))) ");
    }

    // Ratings (Include / Exclude)
    if !filter.include_ratings.is_empty() {
        let ratings: Vec<String> = filter
            .include_ratings
            .iter()
            .map(|r| rating_db_str(*r).to_string())
            .collect();
        builder
            .push(" AND w.rating::text = ANY(")
            .push_bind(ratings)
            .push(") ");
    }
    if !filter.exclude_ratings.is_empty() {
        let ratings: Vec<String> = filter
            .exclude_ratings
            .iter()
            .map(|r| rating_db_str(*r).to_string())
            .collect();
        builder
            .push(" AND NOT (w.rating::text = ANY(")
            .push_bind(ratings)
            .push(")) ");
    }

    // Completion statuses
    if !filter.include_statuses.is_empty() {
        let statuses: Vec<String> = filter
            .include_statuses
            .iter()
            .map(|s| status_db_str(*s).to_string())
            .collect();
        builder
            .push(" AND w.completion_status::text = ANY(")
            .push_bind(statuses)
            .push(") ");
    }

    // Word count bounds
    if let Some(min_w) = filter.min_words {
        builder.push(" AND w.word_count >= ").push_bind(min_w);
    }
    if let Some(max_w) = filter.max_words {
        builder.push(" AND w.word_count <= ").push_bind(max_w);
    }

    // Language
    if let Some(lang) = filter
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        builder
            .push(" AND LOWER(w.language) = LOWER(")
            .push_bind(lang.to_string())
            .push(") ");
    }

    // Author filter
    if let Some(author) = filter
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pattern = format!("%{}%", author);
        builder
            .push(" AND EXISTS (SELECT 1 FROM work_authors wa JOIN users u ON u.id = wa.user_id WHERE wa.work_id = w.id AND u.username ILIKE ")
            .push_bind(pattern)
            .push(") ");
    }

    // Keyword search (title, summary, or author username)
    if let Some(q) = filter.query.as_deref() {
        let q_clean = q.trim();
        if !q_clean.is_empty() {
            let pattern = format!("%{}%", q_clean);
            builder
                .push(" AND (w.title ILIKE ")
                .push_bind(pattern.clone())
                .push(" OR w.summary ILIKE ")
                .push_bind(pattern.clone())
                .push(" OR EXISTS (SELECT 1 FROM work_authors wa JOIN users u ON u.id = wa.user_id WHERE wa.work_id = w.id AND u.username ILIKE ")
                .push_bind(pattern)
                .push(")) ");
        }
    }
}

pub async fn list_published_works(
    state: &AppState,
    filter: ListWorksFilter,
) -> AppResult<Vec<Work>> {
    let limit = filter.limit.clamp(1, 100);
    let offset = filter.offset.max(0);

    let mut builder = sqlx::QueryBuilder::<sqlx::Postgres>::new(
        r#"
        SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating,
               w.language, w.word_count, w.chapter_count, w.likes_count, w.views_count, w.bayesian_score, w.status, w.completion_status,
               w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
        FROM works w
        "#,
    );

    append_work_filter_clauses(&mut builder, &filter);

    let sort = filter.sort.unwrap_or_default();
    match sort {
        shared::models::WorkSortOrder::DateUpdated => {
            builder.push(" ORDER BY w.updated_at DESC ");
        }
        shared::models::WorkSortOrder::HighestRated => {
            builder.push(" ORDER BY w.bayesian_score DESC, w.updated_at DESC ");
        }
        shared::models::WorkSortOrder::MostPopular => {
            builder.push(" ORDER BY w.likes_count DESC, w.updated_at DESC ");
        }
        shared::models::WorkSortOrder::MostRead => {
            builder.push(" ORDER BY w.views_count DESC, w.updated_at DESC ");
        }
    }

    builder
        .push(" LIMIT ")
        .push_bind(limit)
        .push(" OFFSET ")
        .push_bind(offset);

    let works: Vec<Work> = builder
        .build_query_as::<Work>()
        .fetch_all(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

    Ok(works)
}

pub async fn count_published_works(state: &AppState, filter: &ListWorksFilter) -> AppResult<i64> {
    let mut builder = sqlx::QueryBuilder::<sqlx::Postgres>::new("SELECT COUNT(*) FROM works w");

    append_work_filter_clauses(&mut builder, filter);

    let count: i64 = builder
        .build_query_scalar()
        .fetch_one(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

    Ok(count)
}

pub async fn list_distinct_published_languages(state: &AppState) -> AppResult<Vec<String>> {
    sqlx::query_scalar(
        "SELECT DISTINCT language FROM works WHERE status = 'published' ORDER BY language ASC",
    )
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)
}

pub async fn list_published_works_full(
    state: &AppState,
    filter: ListWorksFilter,
) -> AppResult<Vec<WorkFullMetadata>> {
    let works = list_published_works(state, filter).await?;
    let mut results = Vec::with_capacity(works.len());
    for w in works {
        results.push(fetch_work_full_metadata(state, w).await?);
    }
    Ok(results)
}

pub async fn fetch_work_by_id(state: &AppState, work_id: Uuid) -> AppResult<Work> {
    let work = sqlx::query_as::<_, Work>(
        r#"
        SELECT id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status,
               is_locked, cover_image_url, minhash_signature, created_at, updated_at
        FROM works
        WHERE id = $1
        "#
    )
    .bind(work_id)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound(format!("Work '{}' not found", work_id)))?;

    Ok(work)
}

pub async fn fetch_work_by_slug(state: &AppState, slug: &str) -> AppResult<Work> {
    let work = sqlx::query_as::<_, Work>(
        r#"
        SELECT id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status,
               is_locked, cover_image_url, minhash_signature, created_at, updated_at
        FROM works
        WHERE slug = $1
        "#
    )
    .bind(slug)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound(format!("Work '{}' not found", slug)))?;

    Ok(work)
}

pub async fn fetch_work_full_metadata(state: &AppState, work: Work) -> AppResult<WorkFullMetadata> {
    // 1. Fandoms
    let fandom_rows = sqlx::query(
        "SELECT f.name, f.slug FROM work_fandoms wf JOIN fandoms f ON wf.fandom_id = f.id WHERE wf.work_id = $1 ORDER BY f.name ASC"
    )
    .bind(work.id)
    .fetch_all(state.db())
    .await
    .unwrap_or_default();

    let fandoms: Vec<FandomTag> = fandom_rows
        .into_iter()
        .map(|r| FandomTag {
            name: r.try_get("name").unwrap_or_default(),
            slug: r.try_get("slug").unwrap_or_default(),
        })
        .collect();

    // 2. Authors
    let author_rows: Vec<String> = sqlx::query_scalar(
        "SELECT u.username FROM work_authors wa JOIN users u ON wa.user_id = u.id WHERE wa.work_id = $1 ORDER BY wa.is_owner DESC, u.username ASC"
    )
    .bind(work.id)
    .fetch_all(state.db())
    .await
    .unwrap_or_default();

    // 3. Global tags (Warnings, Categories, Flavors)
    let global_tags = sqlx::query(
        "SELECT gt.tag_type, gt.name, gt.slug, gt.description FROM work_global_tags wgt JOIN global_tags gt ON wgt.tag_id = gt.id WHERE wgt.work_id = $1 ORDER BY gt.name ASC"
    )
    .bind(work.id)
    .fetch_all(state.db())
    .await
    .unwrap_or_default();

    let mut warnings = Vec::new();
    let mut categories = Vec::new();
    let mut flavors = Vec::new();

    for row in global_tags {
        let tag_type: shared::models::GlobalTagType = row
            .try_get("tag_type")
            .unwrap_or(shared::models::GlobalTagType::Category);
        let name: String = row.try_get("name").unwrap_or_default();
        let slug: String = row.try_get("slug").unwrap_or_default();
        let description: Option<String> = row.try_get("description").unwrap_or(None);
        let tag = WorkTag {
            name,
            slug,
            description,
        };

        match tag_type {
            shared::models::GlobalTagType::Warning => warnings.push(tag),
            shared::models::GlobalTagType::Category => categories.push(tag),
            shared::models::GlobalTagType::Flavor => flavors.push(tag),
        }
    }

    // 4. Scoped tags (Characters, Relationships)
    let scoped_tags = sqlx::query(
        "SELECT st.tag_type, st.canonical_name FROM work_scoped_tags wst JOIN scoped_tags st ON wst.tag_id = st.id WHERE wst.work_id = $1 ORDER BY st.canonical_name ASC"
    )
    .bind(work.id)
    .fetch_all(state.db())
    .await
    .unwrap_or_default();

    let mut characters = Vec::new();
    let mut relationships = Vec::new();

    for row in scoped_tags {
        let tag_type: shared::models::ScopedTagType = row
            .try_get("tag_type")
            .unwrap_or(shared::models::ScopedTagType::Character);
        let name: String = row.try_get("canonical_name").unwrap_or_default();
        match tag_type {
            shared::models::ScopedTagType::Character => characters.push(name),
            shared::models::ScopedTagType::Relation => relationships.push(name),
        }
    }

    Ok(WorkFullMetadata {
        id: work.id,
        title: work.title,
        slug: work.slug,
        summary: work.summary,
        authors_note: work.authors_note,
        rating: work.rating,
        language: work.language,
        word_count: work.word_count,
        chapter_count: work.chapter_count,
        likes_count: work.likes_count,
        views_count: work.views_count,
        bayesian_score: work.bayesian_score,
        status: work.status,
        completion_status: work.completion_status,
        is_locked: work.is_locked,
        cover_image_url: work.cover_image_url,
        fandoms,
        warnings,
        categories,
        relationships,
        characters,
        flavors,
        authors: author_rows,
        created_at: work.created_at,
        updated_at: work.updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_slug_from_title() {
        let dummy_id = Uuid::parse_str("12345678-1234-1234-1234-123456789abc").unwrap();

        // Standard alphanumeric title
        assert_eq!(
            generate_slug_from_title("The Lord of the Rings", dummy_id),
            "the-lord-of-the-rings"
        );

        // Punctuation and special characters
        assert_eq!(
            generate_slug_from_title("Hello, World! (A Story)", dummy_id),
            "hello-world-a-story"
        );

        // Multiple consecutive hyphens or spaces collapsed
        assert_eq!(
            generate_slug_from_title("   multiple   ---  spaces   ", dummy_id),
            "multiple-spaces"
        );

        // Pure punctuation or empty falls back to first 8 chars of UUID
        assert_eq!(generate_slug_from_title("!@#$%^&*()", dummy_id), "12345678");
        assert_eq!(generate_slug_from_title("", dummy_id), "12345678");
    }
}
