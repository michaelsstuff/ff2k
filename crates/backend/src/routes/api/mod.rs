pub mod v1;

use crate::{
    routes::api::v1::works::{
        __path_download_epub_api, __path_download_pdf_api, __path_get_work_export_status,
        __path_queue_work_export_api, ExportQueuedResponse, ExportReadyResponse,
        ExportStatusQueuedResponse, WorkExportStatusResponse,
    },
    state::AppState,
};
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
    paths(
        get_work_export_status,
        queue_work_export_api,
        download_epub_api,
        download_pdf_api
    ),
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
        UpdateReadingProgressRequest,
        WorkExportStatusResponse,
        ExportQueuedResponse,
        ExportReadyResponse,
        ExportStatusQueuedResponse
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
