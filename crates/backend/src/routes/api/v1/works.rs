use crate::{
    extractors::{AgeGateContext, EdgeGeo, OptionalApiAuth, SessionAuth},
    services::work_service,
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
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
    pub slug: String,
    pub authors: Vec<String>,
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
            slug: m.slug,
            authors: m.authors,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<Uuid>,
    pub liked: bool,
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct RecordViewApiRequest {
    pub token: String,
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct LikeWorkApiRequest {
    pub token: Option<String>,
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
        query: query.q,
        sort: query.sort,
        is_adult_verified: age_ctx.is_adult_verified,
        limit,
        offset,
        ..Default::default()
    };

    let search_res = crate::services::search_service::search_works(&state, &filter).await?;
    let works = work_service::fetch_works_full_metadata_batch(&state, search_res.works).await?;
    let response = works.into_iter().map(WorkResponse::from).collect();
    Ok(Json(WorkListResponse {
        data: response,
        limit,
        offset,
        total: search_res.total,
    }))
}

fn attach_api_rating_header(mut response: Response, rating: ContentRating) -> Response {
    if let Some(val) = rating.filter_rating_value() {
        if let Ok(header_val) = header::HeaderValue::from_str(val) {
            response
                .headers_mut()
                .insert(header::HeaderName::from_static("rating"), header_val);
        }
    }
    response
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
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> AppResult<Response> {
    let work = work_service::fetch_work_by_id(&state, work_id).await?;
    work_service::ensure_work_publicly_readable(&state, &work, session_auth.user.as_ref()).await?;
    let rating = work.rating;

    // Check Age Verification if Mature or Explicit
    if rating.is_adult() && !age_ctx.is_adult_verified {
        return Ok(attach_api_rating_header(
            AppError::AgeVerificationRequired.into_response(),
            rating,
        ));
    }

    let meta = work_service::fetch_work_full_metadata(&state, work).await?;
    let response = WorkResponse::from(meta);
    Ok(attach_api_rating_header(
        Json(response).into_response(),
        rating,
    ))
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
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
    geo: EdgeGeo,
) -> AppResult<Response> {
    let work = work_service::fetch_work_by_id(&state, work_id).await?;
    work_service::ensure_work_publicly_readable(&state, &work, session_auth.user.as_ref()).await?;
    let rating = work.rating;

    if rating.is_adult() && !age_ctx.is_adult_verified {
        return Ok(attach_api_rating_header(
            AppError::AgeVerificationRequired.into_response(),
            rating,
        ));
    }

    let mut chapter = work_service::get_published_chapter_details(&state, work_id, seq).await?;
    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let subnet = shared::crypto::mask_ip_to_subnet(&client_ip);
    let token =
        shared::crypto::sign_engagement_token(&work.id, &subnet, &state.config().edge_hmac_secret);
    chapter.engagement_token = Some(token);

    Ok(attach_api_rating_header(
        Json(chapter).into_response(),
        rating,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/works/{work_id}/view",
    tag = "Works",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    request_body = RecordViewApiRequest,
    responses(
        (status = 200, description = "View recorded", body = serde_json::Value),
        (status = 400, description = "Invalid or expired token", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn record_work_view_api(
    State(state): State<AppState>,
    geo: EdgeGeo,
    Path(work_id): Path<Uuid>,
    Json(payload): Json<RecordViewApiRequest>,
) -> AppResult<impl IntoResponse> {
    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let recorded = crate::services::views_service::record_work_view(
        &state,
        work_id,
        &client_ip,
        Some(&payload.token),
    )
    .await?;

    Ok((
        StatusCode::OK,
        Json(serde_json::json!({
            "work_id": work_id,
            "status": "recorded",
            "is_new": recorded
        })),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/works/{work_id}/like",
    tag = "Works",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    request_body(content = Option<LikeWorkApiRequest>, description = "Optional engagement token for guest likes"),
    responses(
        (status = 200, description = "Work liked or unliked", body = LikeWorkResponse),
        (status = 400, description = "Missing or invalid token", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Missing write:likes scope", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Work not found", body = shared::models::ApiErrorResponse)
    ),
    security(
        (),
        ("bearer_auth" = []),
        ("session_cookie" = [])
    )
)]
pub async fn like_work_api(
    State(state): State<AppState>,
    opt_auth: OptionalApiAuth,
    session_auth: SessionAuth,
    geo: EdgeGeo,
    Path(work_id): Path<Uuid>,
    payload: Option<Json<LikeWorkApiRequest>>,
) -> AppResult<impl IntoResponse> {
    let user_opt = if let Some(ref auth) = opt_auth.0 {
        auth.require_scope("write:likes")?;
        Some(&auth.user)
    } else {
        session_auth.user.as_ref()
    };

    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let token = payload.as_ref().and_then(|p| p.token.as_deref());

    let (likes_count, liked) = crate::services::likes_service::record_work_like(
        &state, work_id, user_opt, &client_ip, token,
    )
    .await?;

    Ok((
        StatusCode::OK,
        Json(LikeWorkResponse {
            work_id,
            likes_count,
            user_id: user_opt.map(|u| u.id),
            liked,
        }),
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

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return Ok(attach_api_rating_header(
            AppError::AgeVerificationRequired.into_response(),
            work.rating,
        ));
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
        } => Ok(attach_api_rating_header(
            (
                StatusCode::OK,
                Json(ExportReadyResponse {
                    status: "ready",
                    download_url,
                    expires_in_seconds,
                }),
            )
                .into_response(),
            work.rating,
        )),
        shared::services::export_service::ExportStatus::Queued => Ok(attach_api_rating_header(
            (
                StatusCode::ACCEPTED,
                Json(ExportStatusQueuedResponse { status: "queued" }),
            )
                .into_response(),
            work.rating,
        )),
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

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return Ok(attach_api_rating_header(
            AppError::AgeVerificationRequired.into_response(),
            work.rating,
        ));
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
        } => Ok(attach_api_rating_header(
            (
                StatusCode::OK,
                Json(ExportReadyResponse {
                    status: "ready",
                    download_url,
                    expires_in_seconds,
                }),
            )
                .into_response(),
            work.rating,
        )),
        shared::services::export_service::ExportStatus::Queued => Ok(attach_api_rating_header(
            (
                StatusCode::ACCEPTED,
                Json(ExportStatusQueuedResponse { status: "queued" }),
            )
                .into_response(),
            work.rating,
        )),
    }
}
