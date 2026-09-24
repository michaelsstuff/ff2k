use crate::{
    extractors::{EdgeGeo, SessionAuth},
    services::auth_service,
    state::AppState,
};
use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
    Json,
};
use shared::{
    models::{AuthResponse, LoginRequest, RegisterRequest},
    AppError, AppResult,
};

#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    tag = "Auth",
    request_body = RegisterRequest,
    responses(
        (status = 201, description = "User registered successfully", body = AuthResponse),
        (status = 400, description = "Validation error or username/email already taken", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn register(
    State(state): State<AppState>,
    geo: EdgeGeo,
    Json(req): Json<RegisterRequest>,
) -> AppResult<impl IntoResponse> {
    let auth_res = auth_service::register_user(&state, req, Some(geo.country_code)).await?;

    let cookie_val = format!(
        "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
        auth_res.session_id,
        60 * 60 * 24 * 30
    );

    let mut headers = HeaderMap::new();
    let cookie_header = HeaderValue::try_from(cookie_val)
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    headers.insert(header::SET_COOKIE, cookie_header);

    Ok((StatusCode::CREATED, headers, Json(auth_res)))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "Auth",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Logged in successfully", body = AuthResponse),
        (status = 401, description = "Invalid credentials", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> AppResult<impl IntoResponse> {
    let auth_res = auth_service::login_user(&state, req).await?;

    let cookie_val = format!(
        "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
        auth_res.session_id,
        60 * 60 * 24 * 30
    );

    let mut headers = HeaderMap::new();
    let cookie_header = HeaderValue::try_from(cookie_val)
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    headers.insert(header::SET_COOKIE, cookie_header);

    Ok((StatusCode::OK, headers, Json(auth_res)))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    tag = "Auth",
    responses(
        (status = 200, description = "Logged out successfully")
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn logout(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<impl IntoResponse> {
    if let Some(session_id) = &session_auth.session_id {
        let _ = auth_service::logout_user(&state, session_id).await;
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        HeaderValue::from_static("ff2k_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
    );

    Ok((
        headers,
        Json(serde_json::json!({ "message": "Successfully logged out" })),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/orphan",
    tag = "Auth",
    responses(
        (status = 200, description = "Account successfully orphaned and pseudonymized"),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn orphan_account(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    auth_service::orphan_user_account(&state, user).await?;

    if let Some(session_id) = &session_auth.session_id {
        let _ = auth_service::logout_user(&state, session_id).await;
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        HeaderValue::from_static("ff2k_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
    );

    Ok((
        headers,
        Json(serde_json::json!({ "message": "Account successfully orphaned and pseudonymized" })),
    ))
}

#[utoipa::path(
    delete,
    path = "/api/v1/auth/account",
    tag = "Auth",
    responses(
        (status = 200, description = "Account permanently deleted"),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = [])
    )
)]
pub async fn hard_delete_account(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    auth_service::hard_delete_user_account(&state, user).await?;

    if let Some(session_id) = &session_auth.session_id {
        let _ = auth_service::logout_user(&state, session_id).await;
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        HeaderValue::from_static("ff2k_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
    );

    Ok((
        headers,
        Json(serde_json::json!({ "message": "Account permanently deleted" })),
    ))
}
