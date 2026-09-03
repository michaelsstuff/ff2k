pub mod api;
pub mod web;

use crate::state::AppState;
use axum::{response::Redirect, routing::get, Router};
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

pub fn create_router(state: AppState) -> Router {
    Router::new()
        .merge(SwaggerUi::new("/docs").url("/api-docs/openapi.json", api::ApiDoc::openapi()))
        .route("/api/docs", get(|| async { Redirect::permanent("/docs") }))
        .nest("/api", api::router())
        .merge(web::router())
        .with_state(state)
}


