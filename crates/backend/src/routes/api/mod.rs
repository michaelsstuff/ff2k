pub mod v1;

use crate::state::AppState;
use axum::Router;
use shared::models::{
    AuthResponse, ChapterDetailsResponse, CreateChapterRequest, CreatePatRequest,
    CreateWorkRequest, LoginRequest, PatCreatedResponse, PatListItem, ReadingHistoryItem,
    ReadingTimeEstimate, RegisterRequest, UpdatePreferencesRequest, UpdateReadingProgressRequest,
    UserReadingState, WorkProgressResponse,
};

use utoipa::OpenApi;

#[derive(OpenApi)]
#[openapi(
    paths(),
    components(schemas(
        RegisterRequest,
        LoginRequest,
        AuthResponse,
        CreatePatRequest,
        PatCreatedResponse,
        PatListItem,
        UpdatePreferencesRequest,
        CreateWorkRequest,
        CreateChapterRequest,
        ChapterDetailsResponse,
        UserReadingState,
        ReadingTimeEstimate,
        WorkProgressResponse,
        ReadingHistoryItem,
        UpdateReadingProgressRequest
    )),

    tags(
        (name = "ff2k", description = "High-performance fanfiction platform REST API")
    ),
    info(
        title = "FF2K Developer API",
        version = "1.0.0",
        description = "Open API for reading works, tags, fandoms, managing user profiles and personal access tokens."
    )
)]
pub struct ApiDoc;

pub fn router() -> Router<AppState> {
    Router::new().nest("/v1", v1::router())
}
