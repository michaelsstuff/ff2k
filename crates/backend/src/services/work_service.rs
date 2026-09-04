use crate::{services::tag_service, state::AppState};
use chrono::Utc;
use shared::{
    content::{calculate_word_count, sanitize_html},
    models::{
        Chapter, ChapterDetailsResponse, ContentRating, CreateChapterRequest, CreateWorkRequest,
        ScopedTagType, User, Work,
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
    #[allow(dead_code)]
    pub status: shared::models::WorkStatus,
    pub completion_status: shared::models::CompletionStatus,
    #[allow(dead_code)]
    pub is_locked: bool,
    #[allow(dead_code)]
    pub cover_image_url: Option<String>,
    pub fandoms: Vec<(String, String)>,
    pub warnings: Vec<String>,
    pub categories: Vec<String>,
    pub relationships: Vec<String>,
    pub characters: Vec<String>,
    pub flavors: Vec<String>,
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
        INSERT INTO works (id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, status, completion_status, is_locked)
        VALUES ($1, $2, $3, $4, $5, $6, $7, 0, 0, 0, 'draft', $8, FALSE)
        RETURNING id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, status, completion_status, is_locked, cover_image_url, minhash_signature, created_at, updated_at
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
    })
}

pub async fn fetch_work_by_slug(state: &AppState, slug: &str) -> AppResult<Work> {
    let work = sqlx::query_as::<_, Work>(
        r#"
        SELECT id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, status, completion_status,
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

    let fandoms: Vec<(String, String)> = fandom_rows
        .into_iter()
        .map(|r| {
            (
                r.try_get("name").unwrap_or_default(),
                r.try_get("slug").unwrap_or_default(),
            )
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
        "SELECT gt.tag_type, gt.name FROM work_global_tags wgt JOIN global_tags gt ON wgt.tag_id = gt.id WHERE wgt.work_id = $1 ORDER BY gt.name ASC"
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
        match tag_type {
            shared::models::GlobalTagType::Warning => warnings.push(name),
            shared::models::GlobalTagType::Category => categories.push(name),
            shared::models::GlobalTagType::Flavor => flavors.push(name),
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
