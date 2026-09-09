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

    let fandoms = crate::services::tag_service::list_all_fandoms(&state)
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
    let fandom = match crate::services::tag_service::get_fandom_by_slug(&state, &slug_or_id).await {
        Ok(f) => f,
        Err(_) => {
            return render_html_error(
                StatusCode::NOT_FOUND,
                format!("Fandom '{}' not found", slug_or_id),
            )
        }
    };

    // Query published works in this fandom
    let works = crate::services::work_service::list_published_works(
        &state,
        crate::services::work_service::ListWorksFilter {
            fandom_id: Some(fandom.id),
            fandom_slug: None,
            query: None,
            sort: None,
            is_adult_verified: age_ctx.is_adult_verified,
            limit: 50,
            offset: 0,
        },
    )
    .await
    .unwrap_or_default();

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
    let characters =
        crate::services::tag_service::list_fandom_canonical_characters(&state, fandom.id, 20)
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
