use crate::{
    extractors::{EdgeGeo, SessionAuth},
    services::work_service,
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::extract::State;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct WorkViewItem {
    #[allow(dead_code)]
    pub id: Uuid,
    pub title: String,
    pub slug: String,
    pub summary: String,
    pub rating: String,
    pub rating_class: String,
    pub completion_status_label: String,
    pub completion_status_class: String,
    pub language: String,
    pub word_count: i32,
    pub chapter_count: i32,
    pub likes_count: i32,
    pub views_count: i32,
    #[allow(dead_code)]
    pub bayesian_score: f64,
    pub fandoms: Vec<(String, String)>,
    pub authors: Vec<String>,
    pub warnings: Vec<(String, Option<String>)>,
    pub categories: Vec<(String, Option<String>)>,
    pub relationships: Vec<String>,
    pub characters: Vec<String>,
    pub flavors: Vec<(String, Option<String>)>,
}

impl From<work_service::WorkFullMetadata> for WorkViewItem {
    fn from(meta: work_service::WorkFullMetadata) -> Self {
        Self {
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
        }
    }
}

#[derive(Template)]
#[template(path = "index.html")]
pub struct IndexTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub country_code: String,
    pub works: Vec<WorkViewItem>,
}

pub async fn index_handler(
    State(state): State<AppState>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let current_theme = session_auth.theme().to_string();

    let works = work_service::list_published_works(
        &state,
        work_service::ListWorksFilter {
            fandom_id: None,
            fandom_slug: None,
            query: None,
            sort: None,
            is_adult_verified: false,
            limit: 20,
            offset: 0,
        },
    )
    .await
    .unwrap_or_default();

    let mut work_items = Vec::with_capacity(works.len());
    for w in works {
        let meta = work_service::fetch_work_full_metadata(&state, w)
            .await
            .unwrap();
        work_items.push(WorkViewItem::from(meta));
    }

    IndexTemplate {
        current_username,
        current_user_role,
        current_theme,
        country_code: geo.country_code,
        works: work_items,
    }
}
