use crate::extractors::SessionAuth;
use askama::Template;
use askama_axum::IntoResponse;

#[derive(Template)]
#[template(path = "legal/privacy.html")]
pub struct PrivacyTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
}

#[derive(Template)]
#[template(path = "legal/tos.html")]
pub struct TosTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
}

pub async fn privacy_handler(session_auth: SessionAuth) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let current_theme = session_auth.theme().to_string();
    PrivacyTemplate {
        current_username,
        current_user_role,
        current_theme,
    }
}

pub async fn tos_handler(session_auth: SessionAuth) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let current_theme = session_auth.theme().to_string();
    TosTemplate {
        current_username,
        current_user_role,
        current_theme,
    }
}
