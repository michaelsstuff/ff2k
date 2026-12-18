use crate::{extractors::ApiAuth, services::report_service, state::AppState};
use axum::{extract::State, http::StatusCode, Json};
use shared::{
    models::{CreateUserReportRequest, UserReportListResponse, UserReportResponse},
    AppResult,
};

#[utoipa::path(
    post,
    path = "/api/v1/reports",
    tag = "Moderation",
    request_body = CreateUserReportRequest,
    responses(
        (status = 201, description = "Report submitted and helpdesk ticket queued", body = UserReportResponse),
        (status = 400, description = "Bad request (e.g. self-report)", body = shared::models::ApiErrorResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Missing write:reports scope", body = shared::models::ApiErrorResponse),
        (status = 404, description = "Target entity not found", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Validation error or duplicate open report", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("bearer_auth" = [])
    )
)]
pub async fn submit_user_report(
    State(state): State<AppState>,
    auth: ApiAuth,
    Json(req): Json<CreateUserReportRequest>,
) -> AppResult<(StatusCode, Json<UserReportResponse>)> {
    auth.require_scope("write:reports")?;
    let report = report_service::create_user_report(&state, &auth.user, req).await?;
    Ok((StatusCode::CREATED, Json(UserReportResponse::from(report))))
}

#[utoipa::path(
    get,
    path = "/api/v1/reports/me",
    tag = "Moderation",
    responses(
        (status = 200, description = "List of reports submitted by the current user", body = UserReportListResponse),
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Missing read:reports scope", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("bearer_auth" = [])
    )
)]
pub async fn list_my_reports(
    State(state): State<AppState>,
    auth: ApiAuth,
) -> AppResult<Json<UserReportListResponse>> {
    auth.require_scope("read:reports")?;
    let reports = report_service::list_user_reports(&state, auth.user.id).await?;
    let items = reports.into_iter().map(UserReportResponse::from).collect();
    Ok(Json(UserReportListResponse { items }))
}
