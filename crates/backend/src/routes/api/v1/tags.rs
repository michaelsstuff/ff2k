use crate::state::AppState;
use axum::{
    extract::{Path, State},
    Json,
};
use serde::Serialize;
use shared::{
    models::{Fandom, GlobalTag, ScopedTag},
    AppError, AppResult,
};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct TagTaxonomyResponse {
    pub global_tags: Vec<GlobalTag>,
    pub fandoms: Vec<Fandom>,
}

pub async fn list_taxonomy(State(state): State<AppState>) -> AppResult<Json<TagTaxonomyResponse>> {
    let global_tags: Vec<GlobalTag> = sqlx::query_as::<_, GlobalTag>(
        "SELECT id, tag_type, name, slug, description, created_at FROM global_tags ORDER BY name ASC"
    )
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let fandoms: Vec<Fandom> = sqlx::query_as::<_, Fandom>(
        "SELECT id, name, slug, parent_fandom_id, description, created_at FROM fandoms ORDER BY name ASC"
    )
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(TagTaxonomyResponse {
        global_tags,
        fandoms,
    }))
}

pub async fn list_fandom_scoped_tags(
    State(state): State<AppState>,
    Path(fandom_id): Path<Uuid>,
) -> AppResult<Json<Vec<ScopedTag>>> {
    let tags: Vec<ScopedTag> = sqlx::query_as::<_, ScopedTag>(
        r#"
        SELECT id, fandom_id, tag_type, canonical_name, slug,
               is_canonical, canonical_tag_id, created_at
        FROM scoped_tags
        WHERE fandom_id = $1 AND is_canonical = TRUE
        ORDER BY canonical_name ASC
        "#,
    )
    .bind(fandom_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(tags))
}

