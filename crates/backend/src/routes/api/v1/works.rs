use crate::{
    extractors::{AgeGateContext, SessionAuth},
    services::work_service,
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use shared::{
    models::{
        CompletionStatus, ContentRating, CreateChapterRequest, CreateWorkRequest, Work, WorkStatus,
    },
    AppError, AppResult,
};

use uuid::Uuid;

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct ListWorksQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub fandom_id: Option<Uuid>,
    pub sort: Option<shared::models::WorkSortOrder>,
    pub q: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct WorkResponse {
    pub id: Uuid,
    pub title: String,
    pub summary: String,
    pub authors_note: Option<String>,
    pub rating: ContentRating,
    pub language: String,
    pub word_count: i32,
    pub chapter_count: i32,
    pub likes_count: i32,
    pub views_count: i32,
    pub bayesian_score: f64,
    pub status: WorkStatus,
    pub completion_status: CompletionStatus,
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
            likes_count: w.likes_count,
            views_count: w.views_count,
            bayesian_score: w.bayesian_score,
            status: w.status,
            completion_status: w.completion_status,
            is_locked: w.is_locked,
            cover_image_url: w.cover_image_url,
            created_at: w.created_at,
            updated_at: w.updated_at,
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ExportQueuedResponse {
    pub status: &'static str,
    pub format: String,
    pub work_id: Uuid,
    pub message: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct WorkExportStatusResponse {
    pub work_id: Uuid,
    pub epub_available: bool,
    pub pdf_available: bool,
}

pub async fn list_works(
    State(state): State<AppState>,
    Query(query): Query<ListWorksQuery>,
    age_ctx: AgeGateContext,
) -> AppResult<Json<Vec<WorkResponse>>> {
    let works = work_service::list_published_works(
        &state,
        work_service::ListWorksFilter {
            fandom_id: query.fandom_id,
            fandom_slug: None,
            query: query.q,
            sort: query.sort,
            is_adult_verified: age_ctx.is_adult_verified,
            limit: query.limit.unwrap_or(20),
            offset: query.offset.unwrap_or(0),
        },
    )
    .await?;

    let response = works.into_iter().map(WorkResponse::from).collect();
    Ok(Json(response))
}

pub async fn get_work(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
    age_ctx: AgeGateContext,
) -> AppResult<impl IntoResponse> {
    let work = work_service::fetch_work_by_id(&state, work_id).await?;

    // Check Age Verification if Mature or Explicit
    if work.rating.is_adult() {
        age_ctx.require_adult_access()?;
    }

    let response = WorkResponse::from(work);
    Ok(Json(response))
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
    let work = work_service::fetch_work_by_id(&state, work_id).await?;

    if work.rating.is_adult() {
        age_ctx.require_adult_access()?;
    }

    let chapter = work_service::get_chapter_details(&state, work_id, seq).await?;

    Ok(Json(chapter))
}

pub async fn like_work_api(
    State(state): State<AppState>,
    auth: crate::extractors::ApiAuth,
    Path(work_id): Path<Uuid>,
) -> AppResult<impl IntoResponse> {
    auth.require_scope("write:likes")?;
    let (likes_count, liked) =
        crate::services::likes_service::record_user_like(&state, work_id, auth.user.id).await?;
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

#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}/export/status",
    tag = "works",
    responses(
        (status = 200, description = "Export availability status", body = WorkExportStatusResponse),
        (status = 404, description = "Work not found")
    ),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    )
)]
pub async fn get_work_export_status(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
) -> AppResult<Json<WorkExportStatusResponse>> {
    let status = crate::services::export_service::get_work_export_status(&state, work_id).await?;

    Ok(Json(WorkExportStatusResponse {
        work_id,
        epub_available: status.epub_available,
        pdf_available: status.pdf_available,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/works/{work_id}/export/{format}",
    tag = "works",
    responses(
        (status = 202, description = "Export compilation job queued", body = ExportQueuedResponse),
        (status = 400, description = "Unsupported format"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Age verification required"),
        (status = 429, description = "Daily generation quota reached")
    ),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID"),
        ("format" = String, Path, description = "Export format (epub or pdf)")
    ),
    security(
        ("session" = [])
    )
)]
pub async fn queue_work_export_api(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
    Path((work_id, format)): Path<(Uuid, String)>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    let work = work_service::fetch_work_by_id(&state, work_id).await?;
    if work.status != WorkStatus::Published {
        return Err(AppError::NotFound(
            "Work not found or not published".to_string(),
        ));
    }

    if work.rating.is_adult() {
        age_ctx.require_adult_access()?;
    }

    let export_fmt = crate::services::export_service::ExportFormat::parse(&format)?;
    crate::services::export_service::queue_export(&state, user.id, work_id, export_fmt).await?;

    Ok((
        StatusCode::ACCEPTED,
        Json(ExportQueuedResponse {
            status: "queued",
            format: format.to_lowercase(),
            work_id,
            message: format!(
                "Compilation job queued for {} export",
                format.to_uppercase()
            ),
        }),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}/export/epub",
    tag = "works",
    responses(
        (status = 200, description = "EPUB binary file download", content_type = "application/epub+zip"),
        (status = 202, description = "Export not ready yet; compilation job queued", body = ExportQueuedResponse),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Age verification required"),
        (status = 404, description = "Work not found")
    ),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    security(
        ("session" = [])
    )
)]
pub async fn download_epub_api(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
    Path(work_id): Path<Uuid>,
) -> AppResult<axum::response::Response> {
    let user = session_auth.require_user()?;
    let work = work_service::fetch_work_by_id(&state, work_id).await?;
    if work.status != WorkStatus::Published {
        return Err(AppError::NotFound(
            "Work not found or not published".to_string(),
        ));
    }

    if work.rating.is_adult() {
        age_ctx.require_adult_access()?;
    }

    match crate::services::export_service::request_export(
        &state,
        user.id,
        work_id,
        &work.slug,
        crate::services::export_service::ExportFormat::Epub,
    )
    .await?
    {
        crate::services::export_service::ExportResult::Ready {
            bytes,
            content_type,
            filename,
        } => Ok((
            [
                (axum::http::header::CONTENT_TYPE, content_type),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    &format!("attachment; filename=\"{}\"", filename),
                ),
                (axum::http::header::CACHE_CONTROL, "private, no-cache"),
            ],
            axum::body::Body::from(bytes),
        )
            .into_response()),
        crate::services::export_service::ExportResult::Queued => Ok((
            StatusCode::ACCEPTED,
            Json(ExportQueuedResponse {
                status: "queued",
                format: "epub".to_string(),
                work_id,
                message: "EPUB export not found in cache. Compilation job queued.".to_string(),
            }),
        )
            .into_response()),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}/export/pdf",
    tag = "works",
    responses(
        (status = 200, description = "PDF binary file download", content_type = "application/pdf"),
        (status = 202, description = "Export not ready yet; compilation job queued", body = ExportQueuedResponse),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Age verification required"),
        (status = 404, description = "Work not found")
    ),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    security(
        ("session" = [])
    )
)]
pub async fn download_pdf_api(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
    Path(work_id): Path<Uuid>,
) -> AppResult<axum::response::Response> {
    let user = session_auth.require_user()?;
    let work = work_service::fetch_work_by_id(&state, work_id).await?;
    if work.status != WorkStatus::Published {
        return Err(AppError::NotFound(
            "Work not found or not published".to_string(),
        ));
    }

    if work.rating.is_adult() {
        age_ctx.require_adult_access()?;
    }

    match crate::services::export_service::request_export(
        &state,
        user.id,
        work_id,
        &work.slug,
        crate::services::export_service::ExportFormat::Pdf,
    )
    .await?
    {
        crate::services::export_service::ExportResult::Ready {
            bytes,
            content_type,
            filename,
        } => Ok((
            [
                (axum::http::header::CONTENT_TYPE, content_type),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    &format!("attachment; filename=\"{}\"", filename),
                ),
                (axum::http::header::CACHE_CONTROL, "private, no-cache"),
            ],
            axum::body::Body::from(bytes),
        )
            .into_response()),
        crate::services::export_service::ExportResult::Queued => Ok((
            StatusCode::ACCEPTED,
            Json(ExportQueuedResponse {
                status: "queued",
                format: "pdf".to_string(),
                work_id,
                message: "PDF export not found in cache. Compilation job queued.".to_string(),
            }),
        )
            .into_response()),
    }
}
