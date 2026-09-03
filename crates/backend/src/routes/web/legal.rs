use crate::extractors::SessionAuth;
use askama::Template;
use askama_axum::IntoResponse;

#[derive(Template)]
#[template(path = "legal/privacy.html")]
pub struct PrivacyTemplate {
    pub current_username: String,
}

#[derive(Template)]
#[template(path = "legal/tos.html")]
pub struct TosTemplate {
    pub current_username: String,
}

pub async fn privacy_handler(session_auth: SessionAuth) -> impl IntoResponse {
    let current_username = session_auth.user.map(|u| u.username).unwrap_or_default();
    PrivacyTemplate { current_username }
}

pub async fn tos_handler(session_auth: SessionAuth) -> impl IntoResponse {
    let current_username = session_auth.user.map(|u| u.username).unwrap_or_default();
    TosTemplate { current_username }
}

