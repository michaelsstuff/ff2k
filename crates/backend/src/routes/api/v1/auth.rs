use crate::{
    extractors::{EdgeGeo, SessionAuth},
    routes::web::seo::resolve_base_url,
    services::auth_service::{self, RegisterOutcome, VerifyEmailOutcome},
    state::AppState,
};
use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
    Json,
};
use shared::{
    crypto::mask_ip_to_subnet,
    models::{
        AuthResponse, ForgotPasswordRequest, LoginRequest, RegisterPendingResponse,
        RegisterRequest, ResendVerificationRequest, ResetPasswordRequest, VerifyEmailRequest,
    },
    AppError, AppResult,
};

fn extract_client_subnet(headers: &HeaderMap) -> Option<String> {
    let raw_ip = headers
        .get("cf-connecting-ip")
        .or_else(|| headers.get("x-forwarded-for"))
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(mask_ip_to_subnet(raw_ip))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    tag = "Auth",
    request_body = RegisterRequest,
    responses(
        (status = 202, description = "User registered; email verification required before sign-in", body = RegisterPendingResponse),
        (status = 201, description = "User registered and logged in (when email verification is disabled)", body = AuthResponse),
        (status = 400, description = "Validation error or username/email already taken", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn register(
    State(state): State<AppState>,
    geo: EdgeGeo,
    req_headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> AppResult<impl IntoResponse> {
    let base_url = resolve_base_url(&req_headers, &state.config().base_url);
    match auth_service::register_user(&state, req, Some(geo.country_code), Some(&base_url)).await? {
        RegisterOutcome::VerificationPending(pending) => Ok((
            StatusCode::ACCEPTED,
            HeaderMap::new(),
            Json(serde_json::to_value(pending).unwrap()),
        )
            .into_response()),
        RegisterOutcome::VerifiedSession(auth_res) => {
            let secure_attr = if state.config().is_https() {
                "; Secure"
            } else {
                ""
            };
            let cookie_val = format!(
                "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax{}; Max-Age={}",
                auth_res.session_id,
                secure_attr,
                auth_service::SESSION_TTL_SECONDS
            );

            let mut headers = HeaderMap::new();
            let cookie_header = HeaderValue::try_from(cookie_val)
                .map_err(|e| AppError::InternalServerError(e.to_string()))?;
            headers.insert(header::SET_COOKIE, cookie_header);

            Ok((StatusCode::CREATED, headers, Json(auth_res)).into_response())
        }
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/verify-email",
    tag = "Auth",
    request_body = VerifyEmailRequest,
    responses(
        (status = 200, description = "Email verified successfully", body = AuthResponse),
        (status = 400, description = "Invalid or expired verification token", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn verify_email(
    State(state): State<AppState>,
    Json(req): Json<VerifyEmailRequest>,
) -> AppResult<impl IntoResponse> {
    match auth_service::consume_email_verification_token(&state, &req.token).await? {
        VerifyEmailOutcome::AccountVerified(auth_res) => {
            let secure_attr = if state.config().is_https() {
                "; Secure"
            } else {
                ""
            };
            let cookie_val = format!(
                "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax{}; Max-Age={}",
                auth_res.session_id,
                secure_attr,
                auth_service::SESSION_TTL_SECONDS
            );
            let mut headers = HeaderMap::new();
            let cookie_header = HeaderValue::try_from(cookie_val)
                .map_err(|e| AppError::InternalServerError(e.to_string()))?;
            headers.insert(header::SET_COOKIE, cookie_header);
            Ok((StatusCode::OK, headers, Json(auth_res)).into_response())
        }
        VerifyEmailOutcome::EmailChanged { new_email, .. } => Ok((
            StatusCode::OK,
            Json(serde_json::json!({
                "message": "Email address updated and verified.",
                "email": new_email
            })),
        )
            .into_response()),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/resend-verification",
    tag = "Auth",
    request_body = ResendVerificationRequest,
    responses(
        (status = 200, description = "Verification email queued if account exists and is unverified"),
        (status = 429, description = "Rate limit exceeded", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn resend_verification(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(req): Json<ResendVerificationRequest>,
) -> AppResult<impl IntoResponse> {
    let base_url = resolve_base_url(&req_headers, &state.config().base_url);
    let subnet = extract_client_subnet(&req_headers);
    auth_service::resend_verification_email(&state, &req.email, subnet.as_deref(), Some(&base_url))
        .await?;
    Ok((
        StatusCode::OK,
        Json(serde_json::json!({
            "message": "If an unverified account exists for that email, a new verification link has been sent."
        })),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/forgot-password",
    tag = "Auth",
    request_body = ForgotPasswordRequest,
    responses(
        (status = 200, description = "Password reset link queued if verified account exists"),
        (status = 429, description = "Rate limit exceeded", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn forgot_password(
    State(state): State<AppState>,
    req_headers: HeaderMap,
    Json(req): Json<ForgotPasswordRequest>,
) -> AppResult<impl IntoResponse> {
    let base_url = resolve_base_url(&req_headers, &state.config().base_url);
    let subnet = extract_client_subnet(&req_headers);
    auth_service::request_password_reset(&state, &req.email, subnet.as_deref(), Some(&base_url))
        .await?;
    Ok((
        StatusCode::OK,
        Json(serde_json::json!({
            "message": "If a verified account matches that email, a password reset link has been sent."
        })),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/reset-password",
    tag = "Auth",
    request_body = ResetPasswordRequest,
    responses(
        (status = 200, description = "Password updated and all active sessions revoked"),
        (status = 400, description = "Invalid or expired reset token", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Invalid password", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn reset_password(
    State(state): State<AppState>,
    Json(req): Json<ResetPasswordRequest>,
) -> AppResult<impl IntoResponse> {
    auth_service::reset_password_with_token(&state, &req.token, &req.new_password).await?;
    Ok((
        StatusCode::OK,
        Json(serde_json::json!({
            "message": "Password has been reset. Please sign in with your new password."
        })),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "Auth",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Logged in successfully", body = AuthResponse),
        (status = 401, description = "Invalid credentials", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Email verification required or account suspended", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> AppResult<impl IntoResponse> {
    let auth_res = auth_service::login_user(&state, req).await?;

    let secure_attr = if state.config().is_https() {
        "; Secure"
    } else {
        ""
    };
    let cookie_val = format!(
        "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax{}; Max-Age={}",
        auth_res.session_id,
        secure_attr,
        auth_service::SESSION_TTL_SECONDS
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
