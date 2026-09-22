use crate::{services::tag_service, state::AppState};
use axum::{
    extract::{Path, State},
    Json,
};
use serde::Serialize;
use shared::{
    models::{Fandom, GlobalTag, ScopedTag},
    AppResult,
};
use uuid::Uuid;

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct TagTaxonomyResponse {
    pub global_tags: Vec<GlobalTag>,
    pub fandoms: Vec<Fandom>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ScopedTagListResponse {
    pub data: Vec<ScopedTag>,
}

#[utoipa::path(
    get,
    path = "/api/v1/tags/taxonomy",
    tag = "Tags",
    responses(
        (status = 200, description = "Global tags taxonomy and fandom list", body = TagTaxonomyResponse)
    )
)]
pub async fn list_taxonomy(State(state): State<AppState>) -> AppResult<Json<TagTaxonomyResponse>> {
    let global_tags = tag_service::list_all_global_tags(&state).await?;
    let fandoms = tag_service::list_all_fandoms(&state).await?;

    Ok(Json(TagTaxonomyResponse {
        global_tags,
        fandoms,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/tags/fandoms/{fandom_id}/scoped",
    tag = "Tags",
    params(
        ("fandom_id" = Uuid, Path, description = "Fandom UUID")
    ),
    responses(
        (status = 200, description = "Scoped tags for fandom", body = ScopedTagListResponse),
        (status = 404, description = "Fandom not found", body = shared::models::ApiErrorResponse)
    )
)]
pub async fn list_fandom_scoped_tags(
    State(state): State<AppState>,
    Path(fandom_id): Path<Uuid>,
) -> AppResult<Json<ScopedTagListResponse>> {
    let tags = tag_service::list_fandom_scoped_tags(&state, fandom_id).await?;
    Ok(Json(ScopedTagListResponse { data: tags }))
}
