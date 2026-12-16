use crate::{
    extractors::{AgeGateContext, SessionAuth},
    services::{recommendation_service, work_service},
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::extract::{Query, State};
use serde::Deserialize;
use shared::models::{
    calculate_reading_time_minutes, format_reading_time,
    recommendation::{ForYouShelf, StaleReadingReminder},
    FandomTag, WorkSortOrder, WorkTag,
};
use uuid::Uuid;

#[derive(Debug, Deserialize, Default)]
pub struct HomeQuery {
    pub sort: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CardTagChip {
    pub label: String,
    pub href: String,
    pub css_class: &'static str,
    pub description: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CardWarningChip {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub is_neutral: bool,
}

#[derive(Debug, Clone)]
pub struct WorkViewItem {
    #[allow(dead_code)]
    pub id: Uuid,
    pub title: String,
    pub slug: String,
    pub summary: String,
    pub rating: String,
    pub rating_short: &'static str,
    pub rating_class: String,
    pub completion_status_label: String,
    pub completion_status_class: String,
    pub language: String,
    pub word_count: i32,
    pub word_count_formatted: String,
    pub reading_time_formatted: String,
    pub chapter_count: i32,
    pub likes_count: i32,
    pub likes_count_formatted: String,
    pub views_count: i32,
    pub views_count_formatted: String,
    pub updated_at_label: String,
    #[allow(dead_code)]
    pub bayesian_score: f64,
    pub fandoms: Vec<FandomTag>,
    pub authors: Vec<String>,
    pub author_links: Vec<(String, String)>,
    pub warnings: Vec<WorkTag>,
    pub warning_chips: Vec<CardWarningChip>,
    pub categories: Vec<WorkTag>,
    pub relationships: Vec<String>,
    pub characters: Vec<String>,
    pub flavors: Vec<WorkTag>,
    /// Pre-ordered secondary tags (Relationships -> Characters -> Categories -> Flavors)
    /// for bounded card display with "+N more" expansion.
    pub secondary_tags: Vec<CardTagChip>,
}

pub fn format_number_commas(n: i32) -> String {
    let is_neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if is_neg {
        out.push('-');
    }
    out.chars().rev().collect()
}

pub fn is_neutral_warning_tag(name: &str, slug: &str) -> bool {
    let lower_name = name.to_lowercase();
    let lower_slug = slug.to_lowercase();
    lower_name.contains("no archive warnings")
        || lower_name.contains("chose not to use")
        || lower_slug.contains("no-archive-warnings")
        || lower_slug.contains("chose-not-to-use")
}

impl From<work_service::WorkFullMetadata> for WorkViewItem {
    fn from(meta: work_service::WorkFullMetadata) -> Self {
        let rating_short = match meta.rating {
            shared::models::ContentRating::General => "G",
            shared::models::ContentRating::Teen => "T",
            shared::models::ContentRating::Mature => "M",
            shared::models::ContentRating::Explicit => "E",
        };
        let reading_mins = calculate_reading_time_minutes(meta.word_count, 200);
        let reading_time_formatted = format_reading_time(reading_mins);
        let updated_at_label = meta.updated_at.format("%b %-d, %Y").to_string();

        let warning_chips: Vec<CardWarningChip> = meta
            .warnings
            .iter()
            .map(|w| CardWarningChip {
                is_neutral: is_neutral_warning_tag(&w.name, &w.slug),
                name: w.name.clone(),
                slug: w.slug.clone(),
                description: w.description.clone(),
            })
            .collect();

        let mut secondary_tags = Vec::with_capacity(
            meta.relationships.len()
                + meta.characters.len()
                + meta.categories.len()
                + meta.flavors.len(),
        );
        for rel in &meta.relationships {
            secondary_tags.push(CardTagChip {
                label: rel.clone(),
                href: format!("/search?inc_scoped={}", urlencoding::encode(rel)),
                css_class: "badge-relation",
                description: Some("Relationship".to_string()),
            });
        }
        for ch in &meta.characters {
            secondary_tags.push(CardTagChip {
                label: ch.clone(),
                href: format!("/search?inc_scoped={}", urlencoding::encode(ch)),
                css_class: "badge-character",
                description: Some("Character".to_string()),
            });
        }
        for cat in &meta.categories {
            secondary_tags.push(CardTagChip {
                label: cat.name.clone(),
                href: format!("/search?inc_tag={}", urlencoding::encode(&cat.slug)),
                css_class: "badge-category",
                description: cat.description.clone(),
            });
        }
        for flav in &meta.flavors {
            secondary_tags.push(CardTagChip {
                label: flav.name.clone(),
                href: format!("/search?inc_tag={}", urlencoding::encode(&flav.slug)),
                css_class: "badge-flavor",
                description: flav.description.clone(),
            });
        }

        let author_links: Vec<(String, String)> = meta
            .authors
            .iter()
            .map(|a| {
                (
                    a.clone(),
                    format!("/search?author={}", urlencoding::encode(a)),
                )
            })
            .collect();

        Self {
            id: meta.id,
            title: meta.title,
            slug: meta.slug,
            summary: meta.summary,
            rating: meta.rating.display_name().to_string(),
            rating_short,
            rating_class: meta.rating.css_class().to_string(),
            completion_status_label: meta.completion_status.label().to_string(),
            completion_status_class: meta.completion_status.badge_class().to_string(),
            language: meta.language,
            word_count: meta.word_count,
            word_count_formatted: format_number_commas(meta.word_count),
            reading_time_formatted,
            chapter_count: meta.chapter_count,
            likes_count: meta.likes_count,
            likes_count_formatted: format_number_commas(meta.likes_count),
            views_count: meta.views_count,
            views_count_formatted: format_number_commas(meta.views_count),
            updated_at_label,
            bayesian_score: meta.bayesian_score,
            fandoms: meta.fandoms,
            authors: meta.authors,
            author_links,
            warnings: meta.warnings,
            warning_chips,
            categories: meta.categories,
            relationships: meta.relationships,
            characters: meta.characters,
            flavors: meta.flavors,
            secondary_tags,
        }
    }
}

#[derive(Template)]
#[template(path = "index.html")]
pub struct IndexTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub is_logged_in: bool,
    pub is_for_you: bool,
    pub current_sort: String,
    pub current_sort_label: String,
    pub works: Vec<WorkViewItem>,
    pub for_you_shelves: Vec<ForYouShelf>,
    pub stale_reminders: Vec<StaleReadingReminder>,
}

pub async fn index_handler(
    State(state): State<AppState>,
    Query(query): Query<HomeQuery>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let current_theme = session_auth.theme().to_string();
    let is_logged_in = session_auth.user.is_some();

    let sort_raw = query.sort.as_deref().map(|s| s.trim().to_ascii_lowercase());
    let is_for_you = sort_raw.as_deref() == Some("for_you") && is_logged_in;

    if is_for_you {
        let user_id = session_auth.user.as_ref().map(|u| u.id);
        let for_you = if let Some(uid) = user_id {
            recommendation_service::get_for_you_shelves(&state, uid, age_ctx.is_adult_verified)
                .await
                .unwrap_or(shared::models::recommendation::ForYouResponse {
                    stale_reminders: Vec::new(),
                    shelves: Vec::new(),
                })
        } else {
            shared::models::recommendation::ForYouResponse {
                stale_reminders: Vec::new(),
                shelves: Vec::new(),
            }
        };

        return IndexTemplate {
            current_username,
            current_user_role,
            current_theme,
            is_logged_in,
            is_for_you: true,
            current_sort: "for_you".to_string(),
            current_sort_label: "For You".to_string(),
            works: Vec::new(),
            for_you_shelves: for_you.shelves,
            stale_reminders: for_you.stale_reminders,
        };
    }

    let sort = match sort_raw.as_deref() {
        Some("highest_rated") | Some("bayesian") => WorkSortOrder::HighestRated,
        Some("most_popular") | Some("likes") => WorkSortOrder::MostPopular,
        Some("most_read") | Some("views") => WorkSortOrder::MostRead,
        _ => WorkSortOrder::DateUpdated,
    };

    let works = work_service::list_published_works(
        &state,
        work_service::ListWorksFilter {
            sort: Some(sort),
            is_adult_verified: age_ctx.is_adult_verified,
            limit: 20,
            offset: 0,
            ..Default::default()
        },
    )
    .await
    .unwrap_or_default();

    let hydrated = work_service::fetch_works_full_metadata_batch(&state, works)
        .await
        .unwrap_or_default();
    let work_items: Vec<WorkViewItem> = hydrated.into_iter().map(WorkViewItem::from).collect();

    IndexTemplate {
        current_username,
        current_user_role,
        current_theme,
        is_logged_in,
        is_for_you: false,
        current_sort: sort.as_str().to_string(),
        current_sort_label: sort.display_label().to_string(),
        works: work_items,
        for_you_shelves: Vec::new(),
        stale_reminders: Vec::new(),
    }
}
