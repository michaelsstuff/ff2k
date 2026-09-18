use askama::Template;
use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};

#[derive(Template)]
#[template(path = "error.html")]
pub struct ErrorPageTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub title: String,
    pub status_code: u16,
    pub message: String,
    pub action_url: Option<String>,
    pub action_label: Option<String>,
}

pub fn render_html_error(status: StatusCode, message: String) -> Response {
    let template = ErrorPageTemplate {
        current_username: String::new(),
        current_user_role: String::new(),
        current_theme: "auto".to_string(),
        title: format!("Error {}", status.as_u16()),
        status_code: status.as_u16(),
        message,
        action_url: None,
        action_label: None,
    };

    match template.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Internal error rendering error page: {}", e),
        )
            .into_response(),
    }
}

pub fn render_html_error_with_action(
    status: StatusCode,
    message: String,
    action_url: String,
    action_label: String,
    current_username: String,
    current_user_role: String,
) -> Response {
    let template = ErrorPageTemplate {
        current_username,
        current_user_role,
        current_theme: "auto".to_string(),
        title: format!("Error {}", status.as_u16()),
        status_code: status.as_u16(),
        message,
        action_url: Some(action_url),
        action_label: Some(action_label),
    };

    match template.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Internal error rendering error page: {}", e),
        )
            .into_response(),
    }
}
