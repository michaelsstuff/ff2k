use crate::{
    error::render_html_error,
    extractors::{AgeGateContext, SessionAuth},
    routes::web::home::WorkViewItem,
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use shared::models::{Fandom, Work};
use uuid::Uuid;

pub struct FandomViewItem {
    #[allow(dead_code)]
    pub id: Uuid,
    pub name: String,
    #[allow(dead_code)]
    pub slug: String,
    pub description: String,
}

#[derive(Template)]
#[template(path = "fandoms/list.html")]
pub struct FandomsListTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub fandoms: Vec<FandomViewItem>,
}

#[derive(Template)]
#[template(path = "fandoms/detail.html")]
pub struct FandomDetailTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub fandom: FandomViewItem,
    pub characters: Vec<String>,
    pub works: Vec<WorkViewItem>,
}

pub async fn list_fandoms_web(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();

    let fandoms: Vec<Fandom> = sqlx::query_as::<_, Fandom>(
        "SELECT id, name, slug, parent_fandom_id, description, created_at FROM fandoms ORDER BY name ASC"
    )
    .fetch_all(state.db())
    .await
    .unwrap_or_default();

    let fandom_items = fandoms
        .into_iter()
        .map(|f| FandomViewItem {
            id: f.id,
            name: f.name,
            slug: f.slug,
            description: f.description.unwrap_or_default(),
        })
        .collect();

    FandomsListTemplate {
        current_username,
        current_user_role,
        fandoms: fandom_items,
    }
}

pub async fn get_fandom_web(
    State(state): State<AppState>,
    Path(slug_or_id): Path<String>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();

    // Query fandom strictly by human-readable slug
    let fandom: Option<Fandom> = sqlx::query_as::<_, Fandom>(
        "SELECT id, name, slug, parent_fandom_id, description, created_at FROM fandoms WHERE slug = $1"
    )
    .bind(&slug_or_id)
    .fetch_optional(state.db())
    .await
    .unwrap_or(None);

    let fandom = match fandom {
        Some(f) => f,
        None => {
            return render_html_error(
                StatusCode::NOT_FOUND,
                format!("Fandom '{}' not found", slug_or_id),
            )
        }
    };

    // Query published works in this fandom
    let works: Vec<Work> = if age_ctx.is_adult_verified {
        sqlx::query_as::<_, Work>(
            r#"
            SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating, w.language, w.word_count, w.chapter_count,
                   w.likes_count, w.views_count, w.bayesian_score, w.status, w.completion_status, w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
            FROM works w
            JOIN work_fandoms wf ON w.id = wf.work_id
            WHERE wf.fandom_id = $1 AND w.status = 'published'
            ORDER BY w.created_at DESC
            LIMIT 50
            "#
        )
        .bind(fandom.id)
        .fetch_all(state.db())
        .await
        .unwrap_or_default()
    } else {
        sqlx::query_as::<_, Work>(
            r#"
            SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating, w.language, w.word_count, w.chapter_count,
                   w.likes_count, w.views_count, w.bayesian_score, w.status, w.completion_status, w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
            FROM works w
            JOIN work_fandoms wf ON w.id = wf.work_id
            WHERE wf.fandom_id = $1 AND w.status = 'published' AND w.rating != 'explicit'
            ORDER BY w.created_at DESC
            LIMIT 50
            "#
        )
        .bind(fandom.id)
        .fetch_all(state.db())
        .await
        .unwrap_or_default()
    };

    let mut work_items = Vec::with_capacity(works.len());
    for w in works {
        if let Ok(meta) = crate::services::work_service::fetch_work_full_metadata(&state, w).await {
            work_items.push(WorkViewItem {
                id: meta.id,
                title: meta.title,
                slug: meta.slug,
                summary: meta.summary,
                rating: meta.rating.display_name().to_string(),
                rating_class: meta.rating.css_class().to_string(),
                completion_status_label: meta.completion_status.label().to_string(),
                completion_status_class: meta.completion_status.badge_class().to_string(),
                language: meta.language,
                word_count: meta.word_count,
                chapter_count: meta.chapter_count,
                likes_count: meta.likes_count,
                views_count: meta.views_count,
                bayesian_score: meta.bayesian_score,
                fandoms: meta.fandoms,
                authors: meta.authors,
                warnings: meta.warnings,
                categories: meta.categories,
                relationships: meta.relationships,
                characters: meta.characters,
                flavors: meta.flavors,
            });
        }
    }

    // Query character tags in this fandom
    let characters: Vec<String> = sqlx::query_scalar(
        "SELECT canonical_name FROM scoped_tags WHERE fandom_id = $1 AND tag_type = 'character' AND is_canonical = TRUE ORDER BY canonical_name ASC LIMIT 20"
    )
    .bind(fandom.id)
    .fetch_all(state.db())
    .await
    .unwrap_or_default();

    let template = FandomDetailTemplate {
        current_username,
        current_user_role,
        fandom: FandomViewItem {
            id: fandom.id,
            name: fandom.name,
            slug: fandom.slug,
            description: fandom.description.unwrap_or_default(),
        },
        characters,
        works: work_items,
    };

    template.into_response()
}
