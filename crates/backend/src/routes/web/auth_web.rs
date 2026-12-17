use crate::{
    extractors::{EdgeGeo, SessionAuth},
    routes::web::seo::resolve_base_url,
    services::{
        auth_service::{self, RegisterOutcome, VerifyEmailOutcome},
        oauth_service::{self, OAuthCallbackOutcome, OAuthMode},
    },
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode, Uri},
    response::{Redirect, Response},
    Form,
};
use serde::Deserialize;
use shared::{
    crypto::mask_ip_to_subnet,
    models::{
        AuthProvider, AuthResponse, ForgotPasswordRequest, LoginRequest, OAuthCompleteRequest,
        RegisterRequest, ResendVerificationRequest, ResetPasswordRequest, VerifyEmailRequest,
    },
    AppError,
};

const OAUTH_BIND_COOKIE: &str = "ff2k_oauth_bind";
const OAUTH_PENDING_COOKIE: &str = "ff2k_oauth_pending";

#[derive(Deserialize, Default)]
pub struct AuthQuery {
    pub next: Option<String>,
    pub verified: Option<String>,
    pub reset: Option<String>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PendingVerifyQuery {
    pub email: Option<String>,
    pub resent: Option<String>,
    pub error: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct TokenQuery {
    pub token: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct OAuthStartQuery {
    pub next: Option<String>,
    pub mode: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct GoogleCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct AppleCallbackForm {
    pub code: Option<String>,
    pub state: Option<String>,
    pub user: Option<String>,
    pub error: Option<String>,
}

#[derive(Template)]
#[template(path = "auth/login.html")]
pub struct LoginTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub success_message: String,
    pub error_message: String,
    pub show_resend_verification: bool,
    pub resend_email: String,
    pub google_oauth_enabled: bool,
    pub apple_oauth_enabled: bool,
    pub next: Option<String>,
}

#[derive(Template)]
#[template(path = "auth/register.html")]
pub struct RegisterTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub country_code: String,
    pub prefill_username: String,
    pub prefill_email: String,
    pub prefill_dob: String,
    pub error_message: String,
    pub google_oauth_enabled: bool,
    pub apple_oauth_enabled: bool,
    pub next: Option<String>,
}

#[derive(Template)]
#[template(path = "auth/verify_pending.html")]
pub struct VerifyPendingTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub email_hint: String,
    pub success_message: String,
    pub error_message: String,
}

#[derive(Template)]
#[template(path = "auth/verify_email.html")]
pub struct VerifyEmailTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub token: String,
    pub username: String,
    pub target_email: String,
    pub is_email_change: bool,
    pub error_message: String,
}

#[derive(Template)]
#[template(path = "auth/forgot_password.html")]
pub struct ForgotPasswordTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub success_message: String,
    pub error_message: String,
}

#[derive(Template)]
#[template(path = "auth/reset_password.html")]
pub struct ResetPasswordTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub token: String,
    pub username: String,
    pub token_valid: bool,
    pub error_message: String,
}

#[derive(Template)]
#[template(path = "auth/oauth_complete.html")]
pub struct OAuthCompleteTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub provider_name: String,
    pub provider_email: String,
    pub country_code: String,
    pub prefill_username: String,
    pub prefill_dob: String,
    pub error_message: String,
}

fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for cookie in raw.split(';') {
        if let Some((k, v)) = cookie.trim().split_once('=') {
            if k == name {
                return Some(v.to_string());
            }
        }
    }
    None
}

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

fn append_session_cookies(headers: &mut HeaderMap, auth_res: &AuthResponse, is_https: bool) {
    let secure_attr = if is_https { "; Secure" } else { "" };
    let session_cookie_val = format!(
        "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax{}; Max-Age={}",
        auth_res.session_id,
        secure_attr,
        auth_service::SESSION_TTL_SECONDS
    );
    let theme_cookie_val = format!(
        "ff2k_theme={}; Path=/; SameSite=Lax; Max-Age={}",
        auth_res.theme_preference, 31536000
    );
    if let Ok(val) = HeaderValue::try_from(session_cookie_val) {
        headers.append(header::SET_COOKIE, val);
    }
    if let Ok(val) = HeaderValue::try_from(theme_cookie_val) {
        headers.append(header::SET_COOKIE, val);
    }
}

fn build_oauth_bind_cookie(value: &str, max_age: i64, is_https: bool) -> String {
    if is_https {
        // SameSite=None; Secure is required so Apple's cross-site POST (form_post) sends the cookie
        format!(
            "{}={}; Path=/auth; HttpOnly; SameSite=None; Secure; Max-Age={}",
            OAUTH_BIND_COOKIE, value, max_age
        )
    } else {
        format!(
            "{}={}; Path=/auth; HttpOnly; SameSite=Lax; Max-Age={}",
            OAUTH_BIND_COOKIE, value, max_age
        )
    }
}

fn build_oauth_pending_cookie(value: &str, max_age: i64, is_https: bool) -> String {
    let secure_attr = if is_https { "; Secure" } else { "" };
    format!(
        "{}={}; Path=/auth/oauth; HttpOnly; SameSite=Lax{}; Max-Age={}",
        OAUTH_PENDING_COOKIE, value, secure_attr, max_age
    )
}

fn resolve_redirect_url(next: Option<&str>) -> &str {
    if let Some(path) = next {
        if let Ok(uri) = path.parse::<Uri>() {
            if uri.scheme().is_none()
                && uri.host().is_none()
                && uri.path().starts_with('/')
                && !uri.path().starts_with("//")
                && !path.contains('\\')
            {
                return path;
            }
        }
    }
    "/"
}

pub async fn login_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Query(query): Query<AuthQuery>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if session_auth.user.is_some() {
        return Redirect::to(resolve_redirect_url(query.next.as_deref())).into_response();
    }

    let mut next_val = query.next;
    if next_val.is_none() {
        if let Some(referer) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) {
            if let Ok(uri) = referer.parse::<Uri>() {
                if uri.path() != "/login" && uri.path() != "/register" {
                    next_val = uri.path_and_query().map(|pq| pq.as_str().to_string());
                }
            }
        }
    }

    let success_message = if query.verified.is_some() {
        "Email verified! You can now sign in.".to_string()
    } else if query.reset.is_some() {
        "Your password has been updated. Please sign in with your new password.".to_string()
    } else {
        query.notice.unwrap_or_default()
    };

    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let current_theme = session_auth.theme().to_string();
    LoginTemplate {
        current_username,
        current_user_role,
        current_theme,
        success_message,
        error_message: query.error.unwrap_or_default(),
        show_resend_verification: false,
        resend_email: String::new(),
        google_oauth_enabled: state.config().google_oauth_enabled(),
        apple_oauth_enabled: state.config().apple_oauth_enabled(),
        next: next_val,
    }
    .into_response()
}

pub async fn login_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Query(query): Query<AuthQuery>,
    Form(req): Form<LoginRequest>,
) -> Response {
    let next_val = req.next.clone().or(query.next.clone());
    let redirect_url = resolve_redirect_url(next_val.as_deref());
    let submitted_login = req.email_or_username.clone();

    match auth_service::login_user(&state, req).await {
        Ok(auth_res) => {
            let mut headers = HeaderMap::new();
            append_session_cookies(&mut headers, &auth_res, state.config().is_https());
            let location_val = HeaderValue::try_from(redirect_url)
                .unwrap_or_else(|_| HeaderValue::from_static("/"));
            headers.insert(header::LOCATION, location_val);

            (StatusCode::SEE_OTHER, headers).into_response()
        }
        Err(e) => {
            let needs_verify = matches!(e, AppError::EmailVerificationRequired);
            let resend_email = if needs_verify && submitted_login.contains('@') {
                submitted_login
            } else {
                String::new()
            };
            let status = if needs_verify {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::UNAUTHORIZED
            };
            let template = LoginTemplate {
                current_username: String::new(),
                current_user_role: String::new(),
                current_theme: session_auth.theme().to_string(),
                success_message: String::new(),
                error_message: e.user_message(),
                show_resend_verification: needs_verify,
                resend_email,
                google_oauth_enabled: state.config().google_oauth_enabled(),
                apple_oauth_enabled: state.config().apple_oauth_enabled(),
                next: next_val,
            };
            (status, template).into_response()
        }
    }
}

pub async fn register_page(
    State(state): State<AppState>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    Query(query): Query<AuthQuery>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if session_auth.user.is_some() {
        return Redirect::to(resolve_redirect_url(query.next.as_deref())).into_response();
    }

    let mut next_val = query.next;
    if next_val.is_none() {
        if let Some(referer) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) {
            if let Ok(uri) = referer.parse::<Uri>() {
                if uri.path() != "/login" && uri.path() != "/register" {
                    next_val = uri.path_and_query().map(|pq| pq.as_str().to_string());
                }
            }
        }
    }
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let current_theme = session_auth.theme().to_string();
    RegisterTemplate {
        current_username,
        current_user_role,
        current_theme,
        country_code: geo.country_code,
        prefill_username: String::new(),
        prefill_email: String::new(),
        prefill_dob: String::new(),
        error_message: String::new(),
        google_oauth_enabled: state.config().google_oauth_enabled(),
        apple_oauth_enabled: state.config().apple_oauth_enabled(),
        next: next_val,
    }
    .into_response()
}

pub async fn register_submit(
    State(state): State<AppState>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
    Form(req): Form<RegisterRequest>,
) -> Response {
    let country = geo.country_code.clone();
    let next_val = req.next.clone().or(query.next.clone());
    let redirect_url = resolve_redirect_url(next_val.as_deref());
    let base_url = resolve_base_url(&headers, &state.config().base_url);

    let prefill_username = req.username.clone();
    let prefill_email = req.email.clone();
    let prefill_dob = req.date_of_birth.to_string();
    let selected_country = req.country_code.clone().unwrap_or(country);

    match auth_service::register_user(&state, req, Some(selected_country.clone()), Some(&base_url))
        .await
    {
        Ok(RegisterOutcome::VerificationPending(pending)) => {
            let target = format!(
                "/verify-email/pending?email={}",
                urlencoding::encode(&pending.email)
            );
            Redirect::to(&target).into_response()
        }
        Ok(RegisterOutcome::VerifiedSession(auth_res)) => {
            let mut resp_headers = HeaderMap::new();
            append_session_cookies(&mut resp_headers, &auth_res, state.config().is_https());
            let location_val = HeaderValue::try_from(redirect_url)
                .unwrap_or_else(|_| HeaderValue::from_static("/"));
            resp_headers.insert(header::LOCATION, location_val);

            (StatusCode::SEE_OTHER, resp_headers).into_response()
        }
        Err(e) => {
            let template = RegisterTemplate {
                current_username: String::new(),
                current_user_role: String::new(),
                current_theme: session_auth.theme().to_string(),
                country_code: selected_country,
                prefill_username,
                prefill_email,
                prefill_dob,
                error_message: e.user_message(),
                google_oauth_enabled: state.config().google_oauth_enabled(),
                apple_oauth_enabled: state.config().apple_oauth_enabled(),
                next: next_val,
            };
            (StatusCode::UNPROCESSABLE_ENTITY, template).into_response()
        }
    }
}

pub async fn verify_pending_page(
    session_auth: SessionAuth,
    Query(query): Query<PendingVerifyQuery>,
) -> impl IntoResponse {
    let success_message = if query.resent.is_some() {
        "If an unverified account exists for that email, a fresh verification link has been sent."
            .to_string()
    } else {
        String::new()
    };

    VerifyPendingTemplate {
        current_username: session_auth.username(),
        current_user_role: session_auth.role_str(),
        current_theme: session_auth.theme().to_string(),
        email_hint: query.email.unwrap_or_default(),
        success_message,
        error_message: query.error.unwrap_or_default(),
    }
}

pub async fn verify_email_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Query(query): Query<TokenQuery>,
) -> impl IntoResponse {
    let raw_token = query.token.unwrap_or_default();
    if raw_token.trim().is_empty() {
        return VerifyEmailTemplate {
            current_username: session_auth.username(),
            current_user_role: session_auth.role_str(),
            current_theme: session_auth.theme().to_string(),
            token: String::new(),
            username: String::new(),
            target_email: String::new(),
            is_email_change: false,
            error_message: "Missing verification token.".to_string(),
        };
    }

    match auth_service::preview_action_token(
        &state,
        &raw_token,
        &["email_verification", "email_change"],
    )
    .await
    {
        Ok(preview) => VerifyEmailTemplate {
            current_username: session_auth.username(),
            current_user_role: session_auth.role_str(),
            current_theme: session_auth.theme().to_string(),
            token: raw_token,
            username: preview.username,
            target_email: preview.target_email,
            is_email_change: preview.purpose == "email_change",
            error_message: String::new(),
        },
        Err(e) => VerifyEmailTemplate {
            current_username: session_auth.username(),
            current_user_role: session_auth.role_str(),
            current_theme: session_auth.theme().to_string(),
            token: String::new(),
            username: String::new(),
            target_email: String::new(),
            is_email_change: false,
            error_message: e.user_message(),
        },
    }
}

pub async fn verify_email_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Form(form): Form<VerifyEmailRequest>,
) -> Response {
    match auth_service::consume_email_verification_token(&state, &form.token).await {
        Ok(VerifyEmailOutcome::AccountVerified(auth_res)) => {
            let mut headers = HeaderMap::new();
            append_session_cookies(&mut headers, &auth_res, state.config().is_https());
            headers.insert(header::LOCATION, HeaderValue::from_static("/"));
            (StatusCode::SEE_OTHER, headers).into_response()
        }
        Ok(VerifyEmailOutcome::EmailChanged { .. }) => {
            Redirect::to("/profile?tab=settings&email_changed=1").into_response()
        }
        Err(e) => {
            let tpl = VerifyEmailTemplate {
                current_username: session_auth.username(),
                current_user_role: session_auth.role_str(),
                current_theme: session_auth.theme().to_string(),
                token: String::new(),
                username: String::new(),
                target_email: String::new(),
                is_email_change: false,
                error_message: e.user_message(),
            };
            (StatusCode::BAD_REQUEST, tpl).into_response()
        }
    }
}

pub async fn resend_verification_submit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<ResendVerificationRequest>,
) -> Response {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let subnet = extract_client_subnet(&headers);
    let encoded_email = urlencoding::encode(form.email.trim());

    match auth_service::resend_verification_email(
        &state,
        &form.email,
        subnet.as_deref(),
        Some(&base_url),
    )
    .await
    {
        Ok(()) => Redirect::to(&format!(
            "/verify-email/pending?email={}&resent=1",
            encoded_email
        ))
        .into_response(),
        Err(e) => Redirect::to(&format!(
            "/verify-email/pending?email={}&error={}",
            encoded_email,
            urlencoding::encode(&e.user_message())
        ))
        .into_response(),
    }
}

pub async fn forgot_password_page(session_auth: SessionAuth) -> impl IntoResponse {
    ForgotPasswordTemplate {
        current_username: session_auth.username(),
        current_user_role: session_auth.role_str(),
        current_theme: session_auth.theme().to_string(),
        success_message: String::new(),
        error_message: String::new(),
    }
}

pub async fn forgot_password_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    headers: HeaderMap,
    Form(form): Form<ForgotPasswordRequest>,
) -> Response {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let subnet = extract_client_subnet(&headers);

    match auth_service::request_password_reset(
        &state,
        &form.email,
        subnet.as_deref(),
        Some(&base_url),
    )
    .await
    {
        Ok(()) => ForgotPasswordTemplate {
            current_username: session_auth.username(),
            current_user_role: session_auth.role_str(),
            current_theme: session_auth.theme().to_string(),
            success_message:
                "If a verified account matches that email, a password reset link has been sent."
                    .to_string(),
            error_message: String::new(),
        }
        .into_response(),
        Err(e) => (
            e.status_code(),
            ForgotPasswordTemplate {
                current_username: session_auth.username(),
                current_user_role: session_auth.role_str(),
                current_theme: session_auth.theme().to_string(),
                success_message: String::new(),
                error_message: e.user_message(),
            },
        )
            .into_response(),
    }
}

pub async fn reset_password_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Query(query): Query<TokenQuery>,
) -> impl IntoResponse {
    let raw_token = query.token.unwrap_or_default();
    if raw_token.trim().is_empty() {
        return ResetPasswordTemplate {
            current_username: session_auth.username(),
            current_user_role: session_auth.role_str(),
            current_theme: session_auth.theme().to_string(),
            token: String::new(),
            username: String::new(),
            token_valid: false,
            error_message: "Missing password reset token.".to_string(),
        };
    }

    match auth_service::preview_action_token(&state, &raw_token, &["password_reset"]).await {
        Ok(preview) => ResetPasswordTemplate {
            current_username: session_auth.username(),
            current_user_role: session_auth.role_str(),
            current_theme: session_auth.theme().to_string(),
            token: raw_token,
            username: preview.username,
            token_valid: true,
            error_message: String::new(),
        },
        Err(e) => ResetPasswordTemplate {
            current_username: session_auth.username(),
            current_user_role: session_auth.role_str(),
            current_theme: session_auth.theme().to_string(),
            token: String::new(),
            username: String::new(),
            token_valid: false,
            error_message: e.user_message(),
        },
    }
}

pub async fn reset_password_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Form(form): Form<ResetPasswordRequest>,
) -> Response {
    match auth_service::reset_password_with_token(&state, &form.token, &form.new_password).await {
        Ok(()) => Redirect::to("/login?reset=1").into_response(),
        Err(e) => {
            let preview =
                auth_service::preview_action_token(&state, &form.token, &["password_reset"])
                    .await
                    .ok();
            let tpl = ResetPasswordTemplate {
                current_username: session_auth.username(),
                current_user_role: session_auth.role_str(),
                current_theme: session_auth.theme().to_string(),
                token: form.token,
                username: preview
                    .as_ref()
                    .map(|p| p.username.clone())
                    .unwrap_or_default(),
                token_valid: preview.is_some(),
                error_message: e.user_message(),
            };
            (e.status_code(), tpl).into_response()
        }
    }
}

async fn start_oauth_redirect(
    state: &AppState,
    provider: AuthProvider,
    session_auth: SessionAuth,
    headers: HeaderMap,
    query: OAuthStartQuery,
) -> Response {
    let mode = if query.mode.as_deref() == Some("link") {
        match session_auth.user {
            Some(user) => OAuthMode::Link(user.id),
            None => return Redirect::to("/login?next=/profile%3Ftab%3Dsettings").into_response(),
        }
    } else {
        OAuthMode::Login
    };

    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let safe_next = query
        .next
        .as_deref()
        .map(|n| resolve_redirect_url(Some(n)).to_string());

    match oauth_service::start_oauth_flow(state, provider, mode, safe_next, &base_url).await {
        Ok(start) => {
            let mut resp_headers = HeaderMap::new();
            let is_https = base_url.starts_with("https://") || state.config().is_https();
            let bind_cookie =
                build_oauth_bind_cookie(&start.browser_binding_cookie_value, 600, is_https);
            if let Ok(val) = HeaderValue::try_from(bind_cookie) {
                resp_headers.append(header::SET_COOKIE, val);
            }
            if let Ok(loc) = HeaderValue::try_from(start.authorize_url) {
                resp_headers.insert(header::LOCATION, loc);
            }
            (StatusCode::SEE_OTHER, resp_headers).into_response()
        }
        Err(e) => Redirect::to(&format!(
            "/login?error={}",
            urlencoding::encode(&e.user_message())
        ))
        .into_response(),
    }
}

pub async fn oauth_google_start(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    headers: HeaderMap,
    Query(query): Query<OAuthStartQuery>,
) -> Response {
    start_oauth_redirect(&state, AuthProvider::Google, session_auth, headers, query).await
}

pub async fn oauth_apple_start(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    headers: HeaderMap,
    Query(query): Query<OAuthStartQuery>,
) -> Response {
    start_oauth_redirect(&state, AuthProvider::Apple, session_auth, headers, query).await
}

fn finish_oauth_callback(
    result: Result<OAuthCallbackOutcome, AppError>,
    is_https: bool,
) -> Response {
    let mut headers = HeaderMap::new();
    // Always clear temporary OAuth CSRF bind cookie
    if let Ok(clear_bind) = HeaderValue::try_from(build_oauth_bind_cookie("", 0, is_https)) {
        headers.append(header::SET_COOKIE, clear_bind);
    }

    match result {
        Ok(OAuthCallbackOutcome::LoggedIn {
            auth,
            redirect_to,
            notice: _,
        }) => {
            append_session_cookies(&mut headers, &auth, is_https);
            let safe_target = resolve_redirect_url(Some(&redirect_to));
            let loc = HeaderValue::try_from(safe_target)
                .unwrap_or_else(|_| HeaderValue::from_static("/"));
            headers.insert(header::LOCATION, loc);
            (StatusCode::SEE_OTHER, headers).into_response()
        }
        Ok(OAuthCallbackOutcome::Linked { provider }) => {
            let target = format!("/profile?tab=settings&linked={}", provider.as_str());
            let loc = HeaderValue::try_from(target)
                .unwrap_or_else(|_| HeaderValue::from_static("/profile?tab=settings"));
            headers.insert(header::LOCATION, loc);
            (StatusCode::SEE_OTHER, headers).into_response()
        }
        Ok(OAuthCallbackOutcome::NeedsCompletion { pending_token }) => {
            if let Ok(pending_cookie) =
                HeaderValue::try_from(build_oauth_pending_cookie(&pending_token, 900, is_https))
            {
                headers.append(header::SET_COOKIE, pending_cookie);
            }
            headers.insert(
                header::LOCATION,
                HeaderValue::from_static("/auth/oauth/complete"),
            );
            (StatusCode::SEE_OTHER, headers).into_response()
        }
        Err(e) => {
            let target = format!("/login?error={}", urlencoding::encode(&e.user_message()));
            let loc = HeaderValue::try_from(target)
                .unwrap_or_else(|_| HeaderValue::from_static("/login"));
            headers.insert(header::LOCATION, loc);
            (StatusCode::SEE_OTHER, headers).into_response()
        }
    }
}

pub async fn oauth_google_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GoogleCallbackQuery>,
) -> Response {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let is_https = base_url.starts_with("https://") || state.config().is_https();

    if let Some(err) = query.error {
        return finish_oauth_callback(
            Err(AppError::Unauthorized(format!(
                "Google Sign-In was cancelled ({}).",
                err
            ))),
            is_https,
        );
    }

    let (Some(code), Some(state_token)) = (query.code, query.state) else {
        return finish_oauth_callback(
            Err(AppError::BadRequest(
                "Incomplete Google callback parameters.".to_string(),
            )),
            is_https,
        );
    };

    let bind_cookie = extract_cookie(&headers, OAUTH_BIND_COOKIE);
    let result =
        oauth_service::handle_google_callback(&state, &code, &state_token, bind_cookie.as_deref())
            .await;

    finish_oauth_callback(result, is_https)
}

pub async fn oauth_apple_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<AppleCallbackForm>,
) -> Response {
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let is_https = base_url.starts_with("https://") || state.config().is_https();

    if let Some(err) = form.error {
        return finish_oauth_callback(
            Err(AppError::Unauthorized(format!(
                "Apple Sign-In was cancelled ({}).",
                err
            ))),
            is_https,
        );
    }

    let (Some(code), Some(state_token)) = (form.code, form.state) else {
        return finish_oauth_callback(
            Err(AppError::BadRequest(
                "Incomplete Apple callback parameters.".to_string(),
            )),
            is_https,
        );
    };

    let bind_cookie = extract_cookie(&headers, OAUTH_BIND_COOKIE);
    let result = oauth_service::handle_apple_callback(
        &state,
        &code,
        &state_token,
        form.user.as_deref(),
        bind_cookie.as_deref(),
    )
    .await;

    finish_oauth_callback(result, is_https)
}

pub async fn oauth_complete_page(
    State(state): State<AppState>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    headers: HeaderMap,
) -> Response {
    let Some(pending_token) = extract_cookie(&headers, OAUTH_PENDING_COOKIE) else {
        return Redirect::to("/login?error=Sign-up+session+expired.+Please+start+again.")
            .into_response();
    };

    match oauth_service::get_pending_oauth_registration(&state, &pending_token).await {
        Ok(pending) => OAuthCompleteTemplate {
            current_username: session_auth.username(),
            current_user_role: session_auth.role_str(),
            current_theme: session_auth.theme().to_string(),
            provider_name: pending.provider.display_name().to_string(),
            provider_email: pending.email.unwrap_or_default(),
            country_code: geo.country_code,
            prefill_username: pending.suggested_username,
            prefill_dob: String::new(),
            error_message: String::new(),
        }
        .into_response(),
        Err(e) => Redirect::to(&format!(
            "/login?error={}",
            urlencoding::encode(&e.user_message())
        ))
        .into_response(),
    }
}

pub async fn oauth_complete_submit(
    State(state): State<AppState>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    headers: HeaderMap,
    Form(req): Form<OAuthCompleteRequest>,
) -> Response {
    let Some(pending_token) = extract_cookie(&headers, OAUTH_PENDING_COOKIE) else {
        return Redirect::to("/login?error=Sign-up+session+expired.+Please+start+again.")
            .into_response();
    };

    let prefill_username = req.username.clone();
    let prefill_dob = req.date_of_birth.to_string();
    let selected_country = req.country_code.clone().unwrap_or(geo.country_code);
    let base_url = resolve_base_url(&headers, &state.config().base_url);
    let is_https = base_url.starts_with("https://") || state.config().is_https();

    match oauth_service::complete_oauth_registration(
        &state,
        &pending_token,
        req,
        Some(selected_country.clone()),
    )
    .await
    {
        Ok((auth_res, next_opt)) => {
            let mut resp_headers = HeaderMap::new();
            append_session_cookies(&mut resp_headers, &auth_res, is_https);
            if let Ok(clear_pending) =
                HeaderValue::try_from(build_oauth_pending_cookie("", 0, is_https))
            {
                resp_headers.append(header::SET_COOKIE, clear_pending);
            }
            let target = resolve_redirect_url(next_opt.as_deref());
            let loc =
                HeaderValue::try_from(target).unwrap_or_else(|_| HeaderValue::from_static("/"));
            resp_headers.insert(header::LOCATION, loc);
            (StatusCode::SEE_OTHER, resp_headers).into_response()
        }
        Err(e) => {
            let pending = oauth_service::get_pending_oauth_registration(&state, &pending_token)
                .await
                .ok();
            let Some(pending) = pending else {
                return Redirect::to(&format!(
                    "/login?error={}",
                    urlencoding::encode(&e.user_message())
                ))
                .into_response();
            };

            let tpl = OAuthCompleteTemplate {
                current_username: session_auth.username(),
                current_user_role: session_auth.role_str(),
                current_theme: session_auth.theme().to_string(),
                provider_name: pending.provider.display_name().to_string(),
                provider_email: pending.email.unwrap_or_default(),
                country_code: selected_country,
                prefill_username,
                prefill_dob,
                error_message: e.user_message(),
            };
            (StatusCode::UNPROCESSABLE_ENTITY, tpl).into_response()
        }
    }
}

pub async fn logout_page(State(state): State<AppState>, session_auth: SessionAuth) -> Response {
    if let Some(session_id) = &session_auth.session_id {
        let _ = auth_service::logout_user(&state, session_id).await;
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        HeaderValue::from_static("ff2k_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
    );
    headers.insert(header::LOCATION, HeaderValue::from_static("/"));

    (StatusCode::SEE_OTHER, headers).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_redirect_url() {
        assert_eq!(
            resolve_redirect_url(Some("/works/starlight-horizon")),
            "/works/starlight-horizon"
        );
        assert_eq!(
            resolve_redirect_url(Some("/works/starlight-horizon?chapter=2")),
            "/works/starlight-horizon?chapter=2"
        );
        assert_eq!(resolve_redirect_url(Some("/search")), "/search");
        assert_eq!(resolve_redirect_url(Some("https://evil.com")), "/");
        assert_eq!(resolve_redirect_url(Some("//evil.com")), "/");
        assert_eq!(resolve_redirect_url(Some("///evil.com")), "/");
        assert_eq!(resolve_redirect_url(Some("/\\evil.com")), "/");
        assert_eq!(resolve_redirect_url(Some("/path\\sub")), "/");
        assert_eq!(resolve_redirect_url(Some("foo/bar")), "/");
        assert_eq!(resolve_redirect_url(Some("")), "/");
        assert_eq!(resolve_redirect_url(Some("javascript:alert(1)")), "/");
        assert_eq!(resolve_redirect_url(None), "/");
    }
}
