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
    pub title: String,
    pub status_code: u16,
    pub message: String,
}

pub fn render_html_error(status: StatusCode, message: String) -> Response {
    let template = ErrorPageTemplate {
        current_username: String::new(),
        current_user_role: String::new(),
        title: format!("Error {}", status.as_u16()),
        status_code: status.as_u16(),
        message,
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
