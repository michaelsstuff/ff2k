use crate::{
    extractors::{ApiAuth, SessionAuth},
    services::reading_progress_service,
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
        ReadingHistoryItem, UpdateReadingProgressRequest, UserReadingState, WorkProgressResponse,
    },
    AppError, AppResult,
};
use uuid::Uuid;

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ReadingHistoryListResponse {
    pub data: Vec<ReadingHistoryItem>,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct ReadingHistoryQuery {
    pub state: Option<UserReadingState>,
}

#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}/progress",
    tag = "Reading Progress",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    responses(
        (status = 200, description = "Work reading progress", body = WorkProgressResponse),
        (status = 404, description = "Work not found", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn get_work_progress(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
) -> AppResult<Json<WorkProgressResponse>> {
    let progress = reading_progress_service::get_work_reading_progress(
        &state,
        session_auth.user.as_ref(),
        work_id,
        1,
    )
    .await?;

    Ok(Json(progress))
}

#[allow(dead_code)]
pub async fn update_chapter_progress_api(
    State(state): State<AppState>,
    auth: ApiAuth,
    Path((work_id, seq)): Path<(Uuid, i32)>,
    Json(req): Json<UpdateReadingProgressRequest>,
) -> AppResult<Json<WorkProgressResponse>> {
    auth.require_scope("write:progress")?;

    let res = reading_progress_service::record_chapter_progress_buffered(
        &state, &auth.user, work_id, seq, req,
    )
    .await?;

    Ok(Json(res))
}

#[utoipa::path(
    put,
    path = "/api/v1/works/{work_id}/chapters/{seq}/progress",
    tag = "Reading Progress",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID"),
        ("seq" = i32, Path, description = "Chapter sequence number (1-based)")
    ),
    request_body = UpdateReadingProgressRequest,
    responses(
        (status = 200, description = "Updated work reading progress", body = WorkProgressResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Work or chapter not found", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn update_chapter_progress_session(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path((work_id, seq)): Path<(Uuid, i32)>,
    Json(req): Json<UpdateReadingProgressRequest>,
) -> AppResult<Json<WorkProgressResponse>> {
    let user = session_auth.require_user()?;

    let res =
        reading_progress_service::record_chapter_progress_buffered(&state, user, work_id, seq, req)
            .await?;

    Ok(Json(res))
}

#[utoipa::path(
    get,
    path = "/api/v1/users/me/reading-history",
    tag = "Reading Progress",
    params(
        ReadingHistoryQuery
    ),
    responses(
        (status = 200, description = "Current user's reading history", body = ReadingHistoryListResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn get_my_reading_history(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Query(query): Query<ReadingHistoryQuery>,
) -> AppResult<Json<ReadingHistoryListResponse>> {
    let user = session_auth.require_user()?;

    let items =
        reading_progress_service::get_user_reading_history(&state, user, query.state).await?;
    Ok(Json(ReadingHistoryListResponse { data: items }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/works/{work_id}/progress",
    tag = "Reading Progress",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    responses(
        (status = 204, description = "Work progress deleted"),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn delete_work_progress(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    reading_progress_service::delete_work_progress(&state, user.id, work_id).await?;
    Ok((StatusCode::NO_CONTENT, ()))
}

#[utoipa::path(
    delete,
    path = "/api/v1/users/me/reading-history",
    tag = "Reading Progress",
    responses(
        (status = 204, description = "Reading history cleared"),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn clear_reading_history(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    reading_progress_service::clear_user_reading_history(&state, user.id).await?;
    Ok((StatusCode::NO_CONTENT, ()))
}

#[utoipa::path(
    get,
    path = "/api/v1/users/{username}/reading-list",
    tag = "Reading Progress",
    params(
        ("username" = String, Path, description = "User's username")
    ),
    responses(
        (status = 200, description = "Public reading list", body = ReadingHistoryListResponse),
        (status = 403, description = "Reading list is private", body = shared::models::ApiErrorResponse),
        (status = 404, description = "User not found", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn get_public_reading_list(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(username): Path<String>,
) -> AppResult<Json<ReadingHistoryListResponse>> {
    let target_user =
        crate::services::user_service::get_user_by_username(&state, &username).await?;

    let is_owner = session_auth.user.as_ref().map(|u| u.id) == Some(target_user.id);
    if !target_user.reading_list_public && !is_owner {
        return Err(AppError::Forbidden(
            "This user's reading list is private".to_string(),
        ));
    }

    let items =
        reading_progress_service::get_user_reading_history(&state, &target_user, None).await?;
    Ok(Json(ReadingHistoryListResponse { data: items }))
}
