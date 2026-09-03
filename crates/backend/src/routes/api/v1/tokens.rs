use crate::{extractors::SessionAuth, services::token_service, state::AppState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use shared::{
    models::{CreatePatRequest, PatListItem},
    AppResult,
};
use uuid::Uuid;

pub async fn create_personal_access_token(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Json(req): Json<CreatePatRequest>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    let res = token_service::create_token(&state, user, req).await?;
    Ok((StatusCode::CREATED, Json(res)))
}

pub async fn list_personal_access_tokens(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<Json<Vec<PatListItem>>> {
    let user = session_auth.require_user()?;
    let list = token_service::list_tokens(&state, user.id).await?;
    Ok(Json(list))
}

pub async fn revoke_personal_access_token(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(token_id): Path<Uuid>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    token_service::revoke_token(&state, user.id, token_id).await?;
    Ok(Json(
        serde_json::json!({ "message": "API token revoked successfully" }),
    ))
}
