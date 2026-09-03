use crate::{
    extractors::{AgeGateContext, SessionAuth},
    services::work_service,
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use shared::{
    models::{
        ContentRating, CreateChapterRequest, CreateWorkRequest, Work,
        WorkStatus,
    },
    AppError, AppResult,
};

use uuid::Uuid;


#[derive(Debug, Deserialize)]
pub struct ListWorksQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub fandom_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct WorkResponse {
    pub id: Uuid,
    pub title: String,
    pub summary: String,
    pub authors_note: Option<String>,
    pub rating: ContentRating,
    pub language: String,
    pub word_count: i32,
    pub chapter_count: i32,
    pub status: WorkStatus,
    pub is_locked: bool,
    pub cover_image_url: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<Work> for WorkResponse {
    fn from(w: Work) -> Self {
        Self {
            id: w.id,
            title: w.title,
            summary: w.summary,
            authors_note: w.authors_note,
            rating: w.rating,
            language: w.language,
            word_count: w.word_count,
            chapter_count: w.chapter_count,
            status: w.status,
            is_locked: w.is_locked,
            cover_image_url: w.cover_image_url,
            created_at: w.created_at,
            updated_at: w.updated_at,
        }
    }
}

pub async fn list_works(
    State(state): State<AppState>,
    Query(query): Query<ListWorksQuery>,
    age_ctx: AgeGateContext,
) -> AppResult<Json<Vec<WorkResponse>>> {
    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    let offset = query.offset.unwrap_or(0).max(0);

    // App Store compliance / Age-Gate & Fandom filtering
    let works: Vec<Work> = match (age_ctx.is_adult_verified, query.fandom_id) {
        (true, Some(fandom_id)) => {
            sqlx::query_as::<_, Work>(
                r#"
                SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating,
                       w.language, w.word_count, w.chapter_count, w.likes_count, w.status,
                       w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
                FROM works w
                JOIN work_fandoms wf ON w.id = wf.work_id
                WHERE w.status = 'published' AND wf.fandom_id = $3
                ORDER BY w.created_at DESC
                LIMIT $1 OFFSET $2
                "#,
            )
            .bind(limit)
            .bind(offset)
            .bind(fandom_id)
            .fetch_all(state.db())
            .await
            .map_err(AppError::DatabaseError)?
        }
        (false, Some(fandom_id)) => {
            sqlx::query_as::<_, Work>(
                r#"
                SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating,
                       w.language, w.word_count, w.chapter_count, w.likes_count, w.status,
                       w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
                FROM works w
                JOIN work_fandoms wf ON w.id = wf.work_id
                WHERE w.status = 'published' AND w.rating != 'explicit' AND wf.fandom_id = $3
                ORDER BY w.created_at DESC
                LIMIT $1 OFFSET $2
                "#,
            )
            .bind(limit)
            .bind(offset)
            .bind(fandom_id)
            .fetch_all(state.db())
            .await
            .map_err(AppError::DatabaseError)?
        }
        (true, None) => {
            sqlx::query_as::<_, Work>(
                r#"
                SELECT id, title, slug, summary, authors_note, rating,
                       language, word_count, chapter_count, likes_count, status,
                       is_locked, cover_image_url, minhash_signature, created_at, updated_at
                FROM works
                WHERE status = 'published'
                ORDER BY created_at DESC
                LIMIT $1 OFFSET $2
                "#,
            )
            .bind(limit)
            .bind(offset)
            .fetch_all(state.db())
            .await
            .map_err(AppError::DatabaseError)?
        }
        (false, None) => {
            sqlx::query_as::<_, Work>(
                r#"
                SELECT id, title, slug, summary, authors_note, rating,
                       language, word_count, chapter_count, likes_count, status,
                       is_locked, cover_image_url, minhash_signature, created_at, updated_at
                FROM works
                WHERE status = 'published' AND rating != 'explicit'
                ORDER BY created_at DESC
                LIMIT $1 OFFSET $2
                "#,
            )
            .bind(limit)
            .bind(offset)
            .fetch_all(state.db())
            .await
            .map_err(AppError::DatabaseError)?
        }
    };

    let response = works.into_iter().map(WorkResponse::from).collect();
    Ok(Json(response))
}


pub async fn get_work(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
    age_ctx: AgeGateContext,
) -> AppResult<impl IntoResponse> {
    let work: Work = sqlx::query_as::<_, Work>(
        r#"
        SELECT id, title, slug, summary, authors_note, rating,
               language, word_count, chapter_count, likes_count, status,
               is_locked, cover_image_url, minhash_signature, created_at, updated_at
        FROM works
        WHERE id = $1
        "#,
    )
    .bind(work_id)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound("Work not found".to_string()))?;

    // Check Age Verification if Mature or Explicit
    if work.rating.is_adult() {
        age_ctx.require_adult_access()?;
    }

    let mut headers = HeaderMap::new();
    if work.rating.is_adult() {
        headers.insert("Age", "18".parse().unwrap());
        headers.insert(
            "PICS-Label",
            r#"(pics-1.1 "http://www.icra.org/ratingsv02.html" l gen true for "http://ff2k" r (cz 1 lz 1 nz 1 oz 1 vz 1))"#
                .parse()
                .unwrap(),
        );
    }

    let response = WorkResponse::from(work);
    Ok((headers, Json(response)))
}

pub async fn create_work(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Json(req): Json<CreateWorkRequest>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    let work = work_service::create_work(&state, user, req).await?;
    Ok((StatusCode::CREATED, Json(WorkResponse::from(work))))
}

pub async fn create_chapter(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
    Json(req): Json<CreateChapterRequest>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    let chapter = work_service::create_chapter(&state, user, work_id, req).await?;
    Ok((StatusCode::CREATED, Json(chapter)))
}

pub async fn get_chapter(
    State(state): State<AppState>,
    Path((work_id, seq)): Path<(Uuid, i32)>,
    age_ctx: AgeGateContext,
) -> AppResult<impl IntoResponse> {
    let work: Work = sqlx::query_as::<_, Work>(
        r#"
        SELECT id, title, slug, summary, authors_note, rating,
               language, word_count, chapter_count, likes_count, status,
               is_locked, cover_image_url, minhash_signature, created_at, updated_at
        FROM works
        WHERE id = $1
        "#,
    )
    .bind(work_id)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound("Work not found".to_string()))?;

    if work.rating.is_adult() {
        age_ctx.require_adult_access()?;
    }

    let chapter = work_service::get_chapter_details(&state, work_id, seq).await?;

    let mut headers = HeaderMap::new();
    if work.rating.is_adult() {
        headers.insert("Age", "18".parse().unwrap());
        headers.insert(
            "PICS-Label",
            r#"(pics-1.1 "http://www.icra.org/ratingsv02.html" l gen true for "http://ff2k" r (cz 1 lz 1 nz 1 oz 1 vz 1))"#
                .parse()
                .unwrap(),
        );
    }

    Ok((headers, Json(chapter)))
}

pub async fn like_work_api(
    State(state): State<AppState>,
    auth: crate::extractors::ApiAuth,
    Path(work_id): Path<Uuid>,
) -> AppResult<impl IntoResponse> {
    auth.require_scope("write:likes")?;
    let (likes_count, liked) = crate::services::likes_service::record_api_work_like(&state, work_id, &auth.user).await?;
    Ok((
        StatusCode::OK,
        Json(serde_json::json!({
            "work_id": work_id,
            "likes_count": likes_count,
            "user_id": auth.user.id,
            "liked": liked
        })),
    ))
}



