use crate::{
    extractors::{EdgeGeo, SessionAuth},
    services::auth_service,
    state::AppState,
};
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use shared::{
    models::{LoginRequest, RegisterRequest},
    AppResult,
};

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
    headers.insert(header::SET_COOKIE, cookie_val.parse().unwrap());

    Ok((StatusCode::CREATED, headers, Json(auth_res)))
}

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
    headers.insert(header::SET_COOKIE, cookie_val.parse().unwrap());

    Ok((StatusCode::OK, headers, Json(auth_res)))
}

pub async fn logout(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<impl IntoResponse> {
    if let Some(session_id) = &session_auth.session_id {
        let _ = auth_service::logout_user(&state, session_id).await;
    }

    let cookie_val = "ff2k_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0";
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, cookie_val.parse().unwrap());

    Ok((
        headers,
        Json(serde_json::json!({ "message": "Successfully logged out" })),
    ))
}

pub async fn orphan_account(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    auth_service::orphan_user_account(&state, user).await?;

    if let Some(session_id) = &session_auth.session_id {
        let _ = auth_service::logout_user(&state, session_id).await;
    }

    let cookie_val = "ff2k_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0";
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, cookie_val.parse().unwrap());

    Ok((
        headers,
        Json(serde_json::json!({ "message": "Account successfully orphaned and pseudonymized" })),
    ))
}

pub async fn hard_delete_account(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> AppResult<impl IntoResponse> {
    let user = session_auth.require_user()?;
    auth_service::hard_delete_user_account(&state, user).await?;

    if let Some(session_id) = &session_auth.session_id {
        let _ = auth_service::logout_user(&state, session_id).await;
    }

    let cookie_val = "ff2k_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0";
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, cookie_val.parse().unwrap());

    Ok((
        headers,
        Json(serde_json::json!({ "message": "Account permanently deleted" })),
    ))
}
