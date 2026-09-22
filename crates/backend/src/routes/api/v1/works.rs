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
        ChapterDetailsResponse, CompletionStatus, ContentRating, CreateChapterRequest,
        CreateWorkRequest, FandomTag, WorkStatus, WorkTag,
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
    pub fandoms: Vec<FandomTag>,
    pub warnings: Vec<WorkTag>,
}

impl From<work_service::WorkFullMetadata> for WorkResponse {
    fn from(m: work_service::WorkFullMetadata) -> Self {
        Self {
            id: m.id,
            title: m.title,
            summary: m.summary,
            authors_note: m.authors_note,
            rating: m.rating,
            language: m.language,
            word_count: m.word_count,
            chapter_count: m.chapter_count,
            likes_count: m.likes_count,
            views_count: m.views_count,
            bayesian_score: m.bayesian_score,
            status: m.status,
            completion_status: m.completion_status,
            is_locked: m.is_locked,
            cover_image_url: m.cover_image_url,
            created_at: m.created_at,
            updated_at: m.updated_at,
            fandoms: m.fandoms,
            warnings: m.warnings,
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct WorkListResponse {
    pub data: Vec<WorkResponse>,
    pub limit: i64,
    pub offset: i64,
    pub total: i64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ExportQueuedResponse {
    pub status: &'static str,
    pub format: String,
    pub work_id: Uuid,
    pub message: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ExportReadyResponse {
    pub status: &'static str,
    pub download_url: String,
    pub expires_in_seconds: u64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ExportStatusQueuedResponse {
    pub status: &'static str,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct WorkExportStatusResponse {
    pub work_id: Uuid,
    pub epub_available: bool,
    pub pdf_available: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LikeWorkResponse {
    pub work_id: Uuid,
    pub likes_count: i32,
    pub user_id: Uuid,
    pub liked: bool,
}

#[utoipa::path(
    get,
    path = "/api/v1/works",
    tag = "Works",
    params(
        ListWorksQuery
    ),
    responses(
        (status = 200, description = "List published works", body = WorkListResponse)
    )
)]
pub async fn list_works(
    State(state): State<AppState>,
    Query(query): Query<ListWorksQuery>,
    age_ctx: AgeGateContext,
) -> AppResult<Json<WorkListResponse>> {
    let limit = query.limit.unwrap_or(20);
    let offset = query.offset.unwrap_or(0);
    let filter = work_service::ListWorksFilter {
        fandom_id: query.fandom_id,
        fandom_slug: None,
        query: query.q,
        sort: query.sort,
        is_adult_verified: age_ctx.is_adult_verified,
        limit,
        offset,
    };

    let total = work_service::count_published_works(&state, &filter).await?;
    let works = work_service::list_published_works_full(&state, filter).await?;
    let response = works.into_iter().map(WorkResponse::from).collect();
    Ok(Json(WorkListResponse {
        data: response,
        limit,
        offset,
        total,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}",
    tag = "Works",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    responses(
        (status = 200, description = "Work details", body = WorkResponse),
        (status = 403, description = "Adult content age verification required", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Work not found", body = shared::models::ApiErrorResponse)
    )
)]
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

    let meta = work_service::fetch_work_full_metadata(&state, work).await?;
    let response = WorkResponse::from(meta);
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/api/v1/works",
    tag = "Works",
    request_body = CreateWorkRequest,
    responses(
        (status = 201, description = "Work created successfully", body = WorkResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn create_work(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Json(req): Json<CreateWorkRequest>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    let work = work_service::create_work(&state, user, req).await?;
    let meta = work_service::fetch_work_full_metadata(&state, work).await?;
    Ok((StatusCode::CREATED, Json(WorkResponse::from(meta))))
}

#[utoipa::path(
    post,
    path = "/api/v1/works/{work_id}/chapters",
    tag = "Works",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    request_body = CreateChapterRequest,
    responses(
        (status = 201, description = "Chapter created successfully", body = ChapterDetailsResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Forbidden - not author of this work", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Work not found", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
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

#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}/chapters/{seq}",
    tag = "Works",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID"),
        ("seq" = i32, Path, description = "Chapter sequence number (1-based)")
    ),
    responses(
        (status = 200, description = "Chapter details", body = ChapterDetailsResponse),
        (status = 403, description = "Adult content age verification required", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Work or chapter not found", body = shared::models::ApiErrorResponse)
    )
)]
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

#[utoipa::path(
    post,
    path = "/api/v1/works/{work_id}/like",
    tag = "Works",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    responses(
        (status = 200, description = "Work liked or unliked", body = LikeWorkResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Missing write:likes scope", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Work not found", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("bearer_auth" = []),
        ("session_cookie" = [])
    )
)]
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
    tag = "Works",
    responses(
        (status = 200, description = "Export availability status", body = WorkExportStatusResponse),
        (status = 404, description = "Work not found", body = shared::models::ApiErrorResponse)
    ),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    )
)]
pub async fn get_work_export_status(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
) -> AppResult<Json<WorkExportStatusResponse>> {
    let status = shared::services::export_service::get_work_export_status(
        state.db(),
        state.storage(),
        work_id,
    )
    .await?;

    Ok(Json(WorkExportStatusResponse {
        work_id,
        epub_available: status.epub_available,
        pdf_available: status.pdf_available,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/works/{work_id}/export/{format}",
    tag = "Works",
    responses(
        (status = 202, description = "Export compilation job queued", body = ExportQueuedResponse),
        (status = 400, description = "Unsupported format", body = shared::models::ApiErrorResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Age verification required", body = shared::models::ApiErrorResponse),
        (status = 429, description = "Daily generation quota reached", body = shared::models::ApiErrorResponse)
    ),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID"),
        ("format" = String, Path, description = "Export format (epub or pdf)")
    ),
    security(
        ("session_cookie" = [])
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

    let export_fmt = shared::services::export_service::ExportFormat::parse(&format)?;
    shared::services::export_service::queue_export(
        state.redis(),
        state.dispatcher(),
        user.id,
        work_id,
        export_fmt,
    )
    .await?;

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
    tag = "Works",
    responses(
        (status = 200, description = "EPUB presigned download URL", body = ExportReadyResponse),
        (status = 202, description = "Export not ready yet; compilation job queued", body = ExportStatusQueuedResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Age verification required", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Work not found", body = shared::models::ApiErrorResponse)
    ),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    security(
        ("session_cookie" = [])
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

    match shared::services::export_service::request_export(
        state.db(),
        state.storage(),
        state.redis(),
        state.dispatcher(),
        user.id,
        work_id,
        &work.slug,
        shared::services::export_service::ExportFormat::Epub,
    )
    .await?
    {
        shared::services::export_service::ExportStatus::Ready {
            download_url,
            expires_in_seconds,
        } => Ok((
            StatusCode::OK,
            Json(ExportReadyResponse {
                status: "ready",
                download_url,
                expires_in_seconds,
            }),
        )
            .into_response()),
        shared::services::export_service::ExportStatus::Queued => Ok((
            StatusCode::ACCEPTED,
            Json(ExportStatusQueuedResponse { status: "queued" }),
        )
            .into_response()),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}/export/pdf",
    tag = "Works",
    responses(
        (status = 200, description = "PDF presigned download URL", body = ExportReadyResponse),
        (status = 202, description = "Export not ready yet; compilation job queued", body = ExportStatusQueuedResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Age verification required", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Work not found", body = shared::models::ApiErrorResponse)
    ),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    security(
        ("session_cookie" = [])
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

    match shared::services::export_service::request_export(
        state.db(),
        state.storage(),
        state.redis(),
        state.dispatcher(),
        user.id,
        work_id,
        &work.slug,
        shared::services::export_service::ExportFormat::Pdf,
    )
    .await?
    {
        shared::services::export_service::ExportStatus::Ready {
            download_url,
            expires_in_seconds,
        } => Ok((
            StatusCode::OK,
            Json(ExportReadyResponse {
                status: "ready",
                download_url,
                expires_in_seconds,
            }),
        )
            .into_response()),
        shared::services::export_service::ExportStatus::Queued => Ok((
            StatusCode::ACCEPTED,
            Json(ExportStatusQueuedResponse { status: "queued" }),
        )
            .into_response()),
    }
}
