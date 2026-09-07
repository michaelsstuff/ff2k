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
use serde::Deserialize;
use shared::{
    models::{
        ReadingHistoryItem, UpdateReadingProgressRequest, User, UserReadingState,
        WorkProgressResponse,
    },
    AppError, AppResult,
};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct ReadingHistoryQuery {
    pub state: Option<UserReadingState>,
}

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

pub async fn get_my_reading_history(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Query(query): Query<ReadingHistoryQuery>,
) -> AppResult<Json<Vec<ReadingHistoryItem>>> {
    let user = session_auth.require_user()?;

    let items =
        reading_progress_service::get_user_reading_history(&state, user, query.state).await?;
    Ok(Json(items))
}

pub async fn delete_work_progress(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    reading_progress_service::delete_work_progress(&state, user.id, work_id).await?;
    Ok((StatusCode::NO_CONTENT, ()))
}

pub async fn clear_reading_history(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    reading_progress_service::clear_user_reading_history(&state, user.id).await?;
    Ok((StatusCode::NO_CONTENT, ()))
}

pub async fn get_public_reading_list(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(username): Path<String>,
) -> AppResult<Json<Vec<ReadingHistoryItem>>> {
    let target_user: User = sqlx::query_as::<_, User>(
        "SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, created_at, updated_at FROM users WHERE LOWER(username) = LOWER($1)"
    )
    .bind(&username)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    let is_owner = session_auth.user.as_ref().map(|u| u.id) == Some(target_user.id);
    if !target_user.reading_list_public && !is_owner {
        return Err(AppError::Forbidden(
            "This user's reading list is private".to_string(),
        ));
    }

    let items =
        reading_progress_service::get_user_reading_history(&state, &target_user, None).await?;
    Ok(Json(items))
}
