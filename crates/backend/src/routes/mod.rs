pub mod api;
pub mod web;

use crate::state::AppState;
use axum::{
    extract::Path,
    http::{header, StatusCode},
    response::{IntoResponse, Redirect},
    routing::get,
    Json, Router,
};
use std::sync::Arc;
use utoipa::OpenApi;

async fn serve_swagger_ui(
    path: Option<Path<String>>,
    config: Arc<utoipa_swagger_ui::Config<'static>>,
) -> impl IntoResponse {
    let tail = path.as_ref().map(|Path(p)| p.as_str()).unwrap_or("");
    match utoipa_swagger_ui::serve(tail, config) {
        Ok(Some(file)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, file.content_type)],
            file.bytes,
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

pub fn create_router(state: AppState) -> Router {
    let openapi = Arc::new(api::ApiDoc::openapi());
    let swagger_config = Arc::new(utoipa_swagger_ui::Config::from("/api-docs/openapi.json"));
    let swagger_root_config = Arc::clone(&swagger_config);

    Router::new()
        .route(
            "/api-docs/openapi.json",
            get(move || {
                let openapi = Arc::clone(&openapi);
                async move { Json(openapi) }
            }),
        )
        .route("/docs", get(|| async { Redirect::to("/docs/") }))
        .route(
            "/docs/",
            get(move || {
                let config = Arc::clone(&swagger_root_config);
                async move { serve_swagger_ui(None, config).await }
            }),
        )
        .route(
            "/docs/*rest",
            get(move |path: Path<String>| {
                let config = Arc::clone(&swagger_config);
                async move { serve_swagger_ui(Some(path), config).await }
            }),
        )
        .route("/api/docs", get(|| async { Redirect::permanent("/docs") }))
        .nest("/api", api::router())
        .merge(web::router())
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_swagger_ui_routes_serve_assets_and_redirect() {
        let swagger_config = Arc::new(utoipa_swagger_ui::Config::from("/api-docs/openapi.json"));
        let root_config = Arc::clone(&swagger_config);

        let app = Router::new()
            .route("/docs", get(|| async { Redirect::to("/docs/") }))
            .route(
                "/docs/",
                get(move || {
                    let config = Arc::clone(&root_config);
                    async move { serve_swagger_ui(None, config).await }
                }),
            )
            .route(
                "/docs/*rest",
                get(move |path: Path<String>| {
                    let config = Arc::clone(&swagger_config);
                    async move { serve_swagger_ui(Some(path), config).await }
                }),
            );

        let redirect_resp = app
            .clone()
            .oneshot(Request::builder().uri("/docs").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(redirect_resp.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            redirect_resp.headers().get(header::LOCATION).unwrap(),
            "/docs/"
        );

        let index_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/docs/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(index_resp.status(), StatusCode::OK);

        let init_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/docs/swagger-initializer.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(init_resp.status(), StatusCode::OK);
        let init_body = axum::body::to_bytes(init_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(
            std::str::from_utf8(&init_body)
                .unwrap()
                .contains("/api-docs/openapi.json"),
            "swagger-initializer.js should point to /api-docs/openapi.json"
        );

        let missing_resp = app
            .oneshot(
                Request::builder()
                    .uri("/docs/does-not-exist.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);
    }
}
