use crate::{
    services::tag_service::{self, TagSearchItem},
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct TagSearchQuery {
    pub q: Option<String>,
    pub kind: Option<String>,
    /// Optional comma-separated fandom slugs to narrow scoped tag results
    pub fandoms: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct TagSearchResponse {
    pub data: Vec<TagSearchItem>,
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

#[utoipa::path(
    get,
    path = "/api/v1/tags/search",
    tag = "Tags",
    params(TagSearchQuery),
    responses(
        (status = 200, description = "Matching fandoms, global tags, and scoped tags (with canonical alias resolution)", body = TagSearchResponse)
    )
)]
pub async fn search_tags(
    State(state): State<AppState>,
    Query(query): Query<TagSearchQuery>,
) -> AppResult<Json<TagSearchResponse>> {
    let fandom_slugs: Vec<String> = query
        .fandoms
        .as_deref()
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let items = tag_service::search_tags(
        &state,
        query.q.as_deref().unwrap_or(""),
        query.kind.as_deref(),
        &fandom_slugs,
        query.limit.unwrap_or(20),
    )
    .await?;

    Ok(Json(TagSearchResponse { data: items }))
}
