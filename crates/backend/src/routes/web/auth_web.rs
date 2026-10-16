use crate::{
    extractors::{EdgeGeo, SessionAuth},
    services::auth_service,
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue, Uri},
    response::Response,
    Form,
};
use serde::Deserialize;
use shared::models::{LoginRequest, RegisterRequest};

#[derive(Deserialize)]
pub struct AuthQuery {
    pub next: Option<String>,
}

#[derive(Template)]
#[template(path = "auth/login.html")]
pub struct LoginTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub error_message: String,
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
    pub next: Option<String>,
}

pub async fn login_page(
    session_auth: SessionAuth,
    Query(query): Query<AuthQuery>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if session_auth.user.is_some() {
        return axum::response::Redirect::to(resolve_redirect_url(query.next.as_deref()))
            .into_response();
    }

    let mut next_val = query.next;
    if next_val.is_none() {
        if let Some(referer) = headers
            .get(axum::http::header::REFERER)
            .and_then(|v| v.to_str().ok())
        {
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
    LoginTemplate {
        current_username,
        current_user_role,
        current_theme,
        error_message: String::new(),
        next: next_val,
    }
    .into_response()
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
    "/works"
}

pub async fn login_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Query(query): Query<AuthQuery>,
    Form(req): Form<LoginRequest>,
) -> Response {
    let next_val = req.next.clone().or(query.next.clone());
    let redirect_url = resolve_redirect_url(next_val.as_deref());

    match auth_service::login_user(&state, req).await {
        Ok(auth_res) => {
            let session_cookie_val = format!(
                "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
                auth_res.session_id,
                60 * 60 * 24 * 30
            );
            let theme_cookie_val = format!(
                "ff2k_theme={}; Path=/; SameSite=Lax; Max-Age={}",
                auth_res.theme_preference, 31536000
            );

            let mut headers = HeaderMap::new();
            if let Ok(val) = HeaderValue::try_from(session_cookie_val) {
                headers.append(header::SET_COOKIE, val);
            }
            if let Ok(val) = HeaderValue::try_from(theme_cookie_val) {
                headers.append(header::SET_COOKIE, val);
            }
            let location_val = HeaderValue::try_from(redirect_url)
                .unwrap_or_else(|_| HeaderValue::from_static("/works"));
            headers.insert(header::LOCATION, location_val);

            (axum::http::StatusCode::SEE_OTHER, headers).into_response()
        }
        Err(e) => {
            let template = LoginTemplate {
                current_username: String::new(),
                current_user_role: String::new(),
                current_theme: session_auth.theme().to_string(),
                error_message: e.user_message(),
                next: next_val,
            };
            (axum::http::StatusCode::UNAUTHORIZED, template).into_response()
        }
    }
}

pub async fn register_page(
    geo: EdgeGeo,
    session_auth: SessionAuth,
    Query(query): Query<AuthQuery>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if session_auth.user.is_some() {
        return axum::response::Redirect::to(resolve_redirect_url(query.next.as_deref()))
            .into_response();
    }

    let mut next_val = query.next;
    if next_val.is_none() {
        if let Some(referer) = headers
            .get(axum::http::header::REFERER)
            .and_then(|v| v.to_str().ok())
        {
            if let Ok(uri) = referer.parse::<axum::http::Uri>() {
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
        next: next_val,
    }
    .into_response()
}

pub async fn register_submit(
    State(state): State<AppState>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    Query(query): Query<AuthQuery>,
    Form(req): Form<RegisterRequest>,
) -> Response {
    let country = geo.country_code.clone();
    let next_val = req.next.clone().or(query.next.clone());
    let redirect_url = resolve_redirect_url(next_val.as_deref());

    let prefill_username = req.username.clone();
    let prefill_email = req.email.clone();
    let prefill_dob = req.date_of_birth.to_string();
    let selected_country = req.country_code.clone().unwrap_or(country);

    match auth_service::register_user(&state, req, Some(selected_country.clone())).await {
        Ok(auth_res) => {
            let session_cookie_val = format!(
                "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
                auth_res.session_id,
                60 * 60 * 24 * 30
            );
            let theme_cookie_val = format!(
                "ff2k_theme={}; Path=/; SameSite=Lax; Max-Age={}",
                auth_res.theme_preference, 31536000
            );

            let mut headers = HeaderMap::new();
            if let Ok(val) = HeaderValue::try_from(session_cookie_val) {
                headers.append(header::SET_COOKIE, val);
            }
            if let Ok(val) = HeaderValue::try_from(theme_cookie_val) {
                headers.append(header::SET_COOKIE, val);
            }
            let location_val = HeaderValue::try_from(redirect_url)
                .unwrap_or_else(|_| HeaderValue::from_static("/works"));
            headers.insert(header::LOCATION, location_val);

            (axum::http::StatusCode::SEE_OTHER, headers).into_response()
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
                next: next_val,
            };
            (axum::http::StatusCode::UNPROCESSABLE_ENTITY, template).into_response()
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

    (axum::http::StatusCode::SEE_OTHER, headers).into_response()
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
        assert_eq!(resolve_redirect_url(Some("/works")), "/works");
        assert_eq!(resolve_redirect_url(Some("https://evil.com")), "/works");
        assert_eq!(resolve_redirect_url(Some("//evil.com")), "/works");
        assert_eq!(resolve_redirect_url(Some("///evil.com")), "/works");
        assert_eq!(resolve_redirect_url(Some("/\\evil.com")), "/works");
        assert_eq!(resolve_redirect_url(Some("/path\\sub")), "/works");
        assert_eq!(resolve_redirect_url(Some("foo/bar")), "/works");
        assert_eq!(resolve_redirect_url(Some("")), "/works");
        assert_eq!(resolve_redirect_url(Some("javascript:alert(1)")), "/works");
        assert_eq!(resolve_redirect_url(None), "/works");
    }
}
