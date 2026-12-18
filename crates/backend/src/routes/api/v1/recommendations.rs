use crate::{
    extractors::{AgeGateContext, ApiAuth, OptionalApiAuth},
    services::recommendation_service,
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use shared::{
    models::recommendation::{
        ForYouResponse, RecommendationEngineStatusDto, RecommendationMode, SubmitVibeVoteRequest,
        SubmitVibeVoteResponse, WorkRecommendationsResponse, WorkVibeSummary,
    },
    AppResult,
};
use uuid::Uuid;

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct WorkRecommendationsQuery {
    /// Fandom pivot mode: `same_fandom` (default), `with_crossovers`, or `crossovers_only`.
    pub mode: Option<String>,
    /// Maximum recommendations to return (1–20, default 6).
    pub limit: Option<i64>,
}

/// Get explainable "More Like This" recommendations for a work.
#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}/recommendations",
    tag = "Recommendations",
    params(
        ("work_id" = Uuid, Path, description = "Source work UUID"),
        WorkRecommendationsQuery
    ),
    responses(
        (status = 200, description = "Recommended similar works", body = WorkRecommendationsResponse),
        (status = 404, description = "Work not found")
    )
)]
pub async fn get_work_recommendations(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
    Query(query): Query<WorkRecommendationsQuery>,
    OptionalApiAuth(auth): OptionalApiAuth,
    age_gate: AgeGateContext,
) -> AppResult<Json<WorkRecommendationsResponse>> {
    let mode = RecommendationMode::from_str_loose(query.mode.as_deref());
    let limit = query.limit.unwrap_or(6);
    let viewer_id = auth.as_ref().map(|a| a.user.id);
    let is_adult = age_gate.is_adult_verified
        || auth
            .as_ref()
            .is_some_and(|a| a.user.is_age_verified && a.user.adult_content_enabled);

    let res = recommendation_service::get_similar_works(
        &state, work_id, mode, viewer_id, is_adult, limit, false,
    )
    .await?;

    Ok(Json(res))
}

/// Get public mood/pacing profile and aggregated anonymous reader tallies for a work.
#[utoipa::path(
    get,
    path = "/api/v1/works/{work_id}/vibe",
    tag = "Recommendations",
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    responses(
        (status = 200, description = "Public work vibe summary", body = WorkVibeSummary)
    )
)]
pub async fn get_work_vibe(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
    OptionalApiAuth(auth): OptionalApiAuth,
) -> AppResult<Json<WorkVibeSummary>> {
    let viewer_id = auth.as_ref().map(|a| a.user.id);
    let summary = recommendation_service::get_work_vibe_summary(&state, work_id, viewer_id).await?;
    Ok(Json(summary))
}

/// Submit an optional, cryptographically anonymous reader vibe impression (1 unique vote per reader per work).
#[utoipa::path(
    post,
    path = "/api/v1/works/{work_id}/vibe-vote",
    tag = "Recommendations",
    security(("bearer_auth" = [])),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID")
    ),
    request_body = SubmitVibeVoteRequest,
    responses(
        (status = 200, description = "Anonymous impression recorded or already submitted", body = SubmitVibeVoteResponse),
        (status = 400, description = "Validation error"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Missing write:recommendations scope")
    )
)]
pub async fn submit_vibe_vote(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
    auth: ApiAuth,
    Json(payload): Json<SubmitVibeVoteRequest>,
) -> AppResult<Json<SubmitVibeVoteResponse>> {
    auth.require_scope("write:recommendations")?;
    let res =
        recommendation_service::submit_anonymous_vibe_vote(&state, work_id, auth.user.id, payload)
            .await?;
    Ok(Json(res))
}

/// Dismiss a recommended work ("Not for me") so it no longer appears in personalized suggestions.
#[utoipa::path(
    post,
    path = "/api/v1/recommendations/{work_id}/dismiss",
    tag = "Recommendations",
    security(("bearer_auth" = [])),
    params(
        ("work_id" = Uuid, Path, description = "Work UUID to dismiss")
    ),
    responses(
        (status = 204, description = "Recommendation dismissed"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Missing write:recommendations scope")
    )
)]
pub async fn dismiss_recommendation(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
    auth: ApiAuth,
) -> AppResult<StatusCode> {
    auth.require_scope("write:recommendations")?;
    recommendation_service::dismiss_recommendation(&state, auth.user.id, work_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Get personalized multi-cluster "For You" shelves and stale-reading reminders.
#[utoipa::path(
    get,
    path = "/api/v1/recommendations/for-you",
    tag = "Recommendations",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Personalized taste shelves and stale reminders", body = ForYouResponse),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Missing read:recommendations scope")
    )
)]
pub async fn get_for_you_recommendations(
    State(state): State<AppState>,
    auth: ApiAuth,
    age_gate: AgeGateContext,
) -> AppResult<Json<ForYouResponse>> {
    auth.require_scope("read:recommendations")?;
    let is_adult = age_gate.is_adult_verified
        || (auth.user.is_age_verified && auth.user.adult_content_enabled);
    let res = recommendation_service::get_for_you_shelves(&state, auth.user.id, is_adult).await?;
    Ok(Json(res))
}

/// Get live public transparency status of the recommendation engine and Phase 3 PMI gate.
#[utoipa::path(
    get,
    path = "/api/v1/recommendations/status",
    tag = "Recommendations",
    responses(
        (status = 200, description = "Recommendation engine transparency status", body = RecommendationEngineStatusDto)
    )
)]
pub async fn get_recommendation_status(
    State(state): State<AppState>,
) -> AppResult<Json<RecommendationEngineStatusDto>> {
    let status = recommendation_service::get_engine_status(&state).await?;
    Ok(Json(status))
}
