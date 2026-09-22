use crate::{extractors::SessionAuth, services::token_service, state::AppState};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::Serialize;
use shared::{
    models::{CreatePatRequest, PatCreatedResponse, PatListItem},
    AppResult,
};
use uuid::Uuid;

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PatListResponse {
    pub data: Vec<PatListItem>,
}

#[utoipa::path(
    post,
    path = "/api/v1/tokens",
    tag = "Tokens",
    request_body = CreatePatRequest,
    responses(
        (status = 201, description = "Personal access token created", body = PatCreatedResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn create_personal_access_token(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Json(req): Json<CreatePatRequest>,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    let res = token_service::create_token(&state, user, req).await?;
    Ok((StatusCode::CREATED, Json(res)))
}

#[utoipa::path(
    get,
    path = "/api/v1/tokens",
    tag = "Tokens",
    responses(
        (status = 200, description = "List of user's personal access tokens", body = PatListResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn list_personal_access_tokens(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<Json<PatListResponse>> {
    let user = session_auth.require_user()?;
    let list = token_service::list_tokens(&state, user.id).await?;
    Ok(Json(PatListResponse { data: list }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/tokens/{token_id}",
    tag = "Tokens",
    params(
        ("token_id" = Uuid, Path, description = "Token UUID to revoke")
    ),
    responses(
        (status = 200, description = "API token revoked successfully"),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Token not found", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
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
