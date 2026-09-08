use crate::{
    extractors::{EdgeGeo, SessionAuth},
    services::auth_service,
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::State,
    http::{header, HeaderMap},
    response::Response,
    Form,
};
use shared::models::{LoginRequest, RegisterRequest};

#[derive(Template)]
#[template(path = "auth/login.html")]
pub struct LoginTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub error_message: String,
}

#[derive(Template)]
#[template(path = "auth/register.html")]
pub struct RegisterTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub country_code: String,
    pub error_message: String,
}

pub async fn login_page(session_auth: SessionAuth) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    LoginTemplate {
        current_username,
        current_user_role,
        error_message: String::new(),
    }
}

pub async fn login_submit(
    State(state): State<AppState>,
    Form(req): Form<LoginRequest>,
) -> Response {
    match auth_service::login_user(&state, req).await {
        Ok(auth_res) => {
            let cookie_val = format!(
                "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
                auth_res.session_id,
                60 * 60 * 24 * 30
            );

            let mut headers = HeaderMap::new();
            headers.insert(header::SET_COOKIE, cookie_val.parse().unwrap());
            headers.insert(header::LOCATION, "/works".parse().unwrap());

            (axum::http::StatusCode::SEE_OTHER, headers).into_response()
        }
        Err(e) => {
            let template = LoginTemplate {
                current_username: String::new(),
                current_user_role: String::new(),
                error_message: e.to_string(),
            };
            template.into_response()
        }
    }
}

pub async fn register_page(geo: EdgeGeo, session_auth: SessionAuth) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    RegisterTemplate {
        current_username,
        current_user_role,
        country_code: geo.country_code,
        error_message: String::new(),
    }
}

pub async fn register_submit(
    State(state): State<AppState>,
    geo: EdgeGeo,
    Form(req): Form<RegisterRequest>,
) -> Response {
    let country = geo.country_code.clone();
    match auth_service::register_user(&state, req, Some(country.clone())).await {
        Ok(auth_res) => {
            let cookie_val = format!(
                "ff2k_session={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
                auth_res.session_id,
                60 * 60 * 24 * 30
            );

            let mut headers = HeaderMap::new();
            headers.insert(header::SET_COOKIE, cookie_val.parse().unwrap());
            headers.insert(header::LOCATION, "/works".parse().unwrap());

            (axum::http::StatusCode::SEE_OTHER, headers).into_response()
        }
        Err(e) => {
            let template = RegisterTemplate {
                current_username: String::new(),
                current_user_role: String::new(),
                country_code: country,
                error_message: e.to_string(),
            };
            template.into_response()
        }
    }
}

pub async fn logout_page(State(state): State<AppState>, session_auth: SessionAuth) -> Response {
    if let Some(session_id) = &session_auth.session_id {
        let _ = auth_service::logout_user(&state, session_id).await;
    }

    let cookie_val = "ff2k_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0";
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, cookie_val.parse().unwrap());
    headers.insert(header::LOCATION, "/".parse().unwrap());

    (axum::http::StatusCode::SEE_OTHER, headers).into_response()
}
