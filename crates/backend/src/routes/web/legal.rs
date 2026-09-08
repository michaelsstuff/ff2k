use crate::extractors::SessionAuth;
use askama::Template;
use askama_axum::IntoResponse;

#[derive(Template)]
#[template(path = "legal/privacy.html")]
pub struct PrivacyTemplate {
    pub current_username: String,
    pub current_user_role: String,
}

#[derive(Template)]
#[template(path = "legal/tos.html")]
pub struct TosTemplate {
    pub current_username: String,
    pub current_user_role: String,
}

pub async fn privacy_handler(session_auth: SessionAuth) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    PrivacyTemplate {
        current_username,
        current_user_role,
    }
}

pub async fn tos_handler(session_auth: SessionAuth) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    TosTemplate {
        current_username,
        current_user_role,
    }
}
