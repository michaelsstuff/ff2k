use crate::{
    error::render_html_error,
    extractors::{AgeGateContext, EdgeGeo, SessionAuth},
    routes::web::home::{format_number_commas, WorkViewItem},
    services::{
        reading_progress_service, search_service, tag_service,
        work_service::{self, TagMatchMode, WorkFullMetadata},
    },
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, Query, RawQuery, State},
    http::{header, StatusCode},
    response::{Redirect, Response},
};
use serde::{Deserialize, Serialize};
use shared::{
    models::{
        calculate_reading_time_minutes, format_reading_time, CompletionStatus, ContentRating,
        GlobalTagType, WorkProgressResponse, WorkSortOrder,
    },
    AppError,
};
use std::collections::HashMap;
use std::str::FromStr;
use uuid::Uuid;

const WORKS_PAGE_SIZE: i64 = 20;

#[derive(Debug, Deserialize)]
pub struct WorkDetailQuery {
    pub export_queued: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WorksBrowseState {
    pub q: String,
    pub sort: WorkSortOrder,
    pub page: i64,
    pub inc_fandom: Vec<String>,
    pub exc_fandom: Vec<String>,
    pub fandom_mode: TagMatchMode,
    pub inc_scoped: Vec<String>,
    pub exc_scoped: Vec<String>,
    pub scoped_mode: TagMatchMode,
    pub inc_tag: Vec<String>,
    pub exc_tag: Vec<String>,
    pub tag_mode: TagMatchMode,
    pub rating: Vec<String>,
    pub exc_rating: Vec<String>,
    pub status: Vec<String>,
    pub min_words: Option<i32>,
    pub max_words: Option<i32>,
    pub lang: String,
    pub author: String,
}

impl Default for WorksBrowseState {
    fn default() -> Self {
        Self {
            q: String::new(),
            sort: WorkSortOrder::DateUpdated,
            page: 1,
            inc_fandom: Vec::new(),
            exc_fandom: Vec::new(),
            fandom_mode: TagMatchMode::Any,
            inc_scoped: Vec::new(),
            exc_scoped: Vec::new(),
            scoped_mode: TagMatchMode::All,
            inc_tag: Vec::new(),
            exc_tag: Vec::new(),
            tag_mode: TagMatchMode::All,
            rating: Vec::new(),
            exc_rating: Vec::new(),
            status: Vec::new(),
            min_words: None,
            max_words: None,
            lang: String::new(),
            author: String::new(),
        }
    }
}

fn push_unique(target: &mut Vec<String>, value: &str) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return;
    }
    if !target
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(trimmed))
    {
        target.push(trimmed.to_string());
    }
}

fn parse_rating_token(s: &str) -> Option<ContentRating> {
    match s.trim().to_lowercase().as_str() {
        "general" | "g" => Some(ContentRating::General),
        "teen" | "t" => Some(ContentRating::Teen),
        "mature" | "m" => Some(ContentRating::Mature),
        "explicit" | "e" => Some(ContentRating::Explicit),
        _ => None,
    }
}

fn canonical_rating_key(r: ContentRating) -> &'static str {
    match r {
        ContentRating::General => "general",
        ContentRating::Teen => "teen",
        ContentRating::Mature => "mature",
        ContentRating::Explicit => "explicit",
    }
}

fn rating_display_label(key: &str) -> &'static str {
    match key {
        "general" => "General",
        "teen" => "Teen & Up",
        "mature" => "Mature",
        "explicit" => "Explicit (18+)",
        _ => "Unknown",
    }
}

fn parse_status_token(s: &str) -> Option<CompletionStatus> {
    match s.trim().to_lowercase().as_str() {
        "complete" | "completed" => Some(CompletionStatus::Complete),
        "in_progress" | "in-progress" => Some(CompletionStatus::InProgress),
        "abandoned" => Some(CompletionStatus::Abandoned),
        _ => None,
    }
}

fn canonical_status_key(s: CompletionStatus) -> &'static str {
    match s {
        CompletionStatus::Complete => "complete",
        CompletionStatus::InProgress => "in_progress",
        CompletionStatus::Abandoned => "abandoned",
    }
}

fn status_display_label(key: &str) -> &'static str {
    match key {
        "complete" => "Complete",
        "in_progress" => "In Progress",
        "abandoned" => "Abandoned",
        _ => "Unknown",
    }
}

fn decode_query_component(raw: &str) -> String {
    let with_spaces = raw.replace('+', " ");
    urlencoding::decode(&with_spaces)
        .map(|s| s.into_owned())
        .unwrap_or(with_spaces)
}

impl WorksBrowseState {
    pub fn from_raw_query(raw: Option<&str>) -> Self {
        let mut state = Self::default();
        let Some(qs) = raw else {
            return state;
        };
        let mut sort_explicit = false;

        for pair in qs.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_k, raw_v) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            let key = decode_query_component(raw_k);
            let val = decode_query_component(raw_v);
            let trimmed = val.trim();

            match key.as_str() {
                "q" => state.q = trimmed.to_string(),
                "sort" => {
                    if !trimmed.is_empty() {
                        let Ok(parsed) = WorkSortOrder::from_str(trimmed);
                        state.sort = parsed;
                        sort_explicit = true;
                    }
                }
                "page" => {
                    if let Ok(p) = trimmed.parse::<i64>() {
                        state.page = p.max(1);
                    }
                }
                "fandom" | "inc_fandom" => {
                    for item in trimmed.split(',') {
                        push_unique(&mut state.inc_fandom, item);
                    }
                }
                "exc_fandom" => {
                    for item in trimmed.split(',') {
                        push_unique(&mut state.exc_fandom, item);
                    }
                }
                "fandom_mode" => {
                    state.fandom_mode = TagMatchMode::parse_or(Some(trimmed), TagMatchMode::Any);
                }
                "inc_scoped" => {
                    push_unique(&mut state.inc_scoped, trimmed);
                }
                "exc_scoped" => {
                    push_unique(&mut state.exc_scoped, trimmed);
                }
                "scoped_mode" => {
                    state.scoped_mode = TagMatchMode::parse_or(Some(trimmed), TagMatchMode::All);
                }
                "inc_tag" => {
                    for item in trimmed.split(',') {
                        push_unique(&mut state.inc_tag, item);
                    }
                }
                "exc_tag" => {
                    for item in trimmed.split(',') {
                        push_unique(&mut state.exc_tag, item);
                    }
                }
                "tag_mode" => {
                    state.tag_mode = TagMatchMode::parse_or(Some(trimmed), TagMatchMode::All);
                }
                "rating" => {
                    for item in trimmed.split(',') {
                        if let Some(r) = parse_rating_token(item) {
                            push_unique(&mut state.rating, canonical_rating_key(r));
                        }
                    }
                }
                "exc_rating" => {
                    for item in trimmed.split(',') {
                        if let Some(r) = parse_rating_token(item) {
                            push_unique(&mut state.exc_rating, canonical_rating_key(r));
                        }
                    }
                }
                "status" => {
                    for item in trimmed.split(',') {
                        if let Some(s) = parse_status_token(item) {
                            push_unique(&mut state.status, canonical_status_key(s));
                        }
                    }
                }
                "min_words" => {
                    if let Ok(n) = trimmed.parse::<i32>() {
                        if n >= 0 {
                            state.min_words = Some(n);
                        }
                    }
                }
                "max_words" => {
                    if let Ok(n) = trimmed.parse::<i32>() {
                        if n >= 0 {
                            state.max_words = Some(n);
                        }
                    }
                }
                "lang" => state.lang = trimmed.to_lowercase(),
                "author" => state.author = trimmed.to_string(),
                _ => {}
            }
        }

        // Auto-select Best Match (relevance) on a fresh keyword search without explicit sort;
        // fall back to DateUpdated if relevance was requested without a keyword query.
        if !state.q.is_empty() && !sort_explicit {
            state.sort = WorkSortOrder::Relevance;
        } else if state.q.is_empty() && state.sort == WorkSortOrder::Relevance {
            state.sort = WorkSortOrder::DateUpdated;
        }

        state
    }

    pub fn to_url(&self) -> String {
        let mut params: Vec<String> = Vec::new();
        let mut push_param = |k: &str, v: &str| {
            params.push(format!("{}={}", k, urlencoding::encode(v)));
        };

        if !self.q.is_empty() {
            push_param("q", &self.q);
        }
        let is_default_sort = if self.q.is_empty() {
            self.sort == WorkSortOrder::DateUpdated
        } else {
            self.sort == WorkSortOrder::Relevance
        };
        if !is_default_sort {
            push_param("sort", self.sort.as_str());
        }
        for v in &self.inc_fandom {
            push_param("inc_fandom", v);
        }
        for v in &self.exc_fandom {
            push_param("exc_fandom", v);
        }
        if self.fandom_mode != TagMatchMode::Any && !self.inc_fandom.is_empty() {
            push_param("fandom_mode", self.fandom_mode.as_str());
        }
        for v in &self.inc_scoped {
            push_param("inc_scoped", v);
        }
        for v in &self.exc_scoped {
            push_param("exc_scoped", v);
        }
        if self.scoped_mode != TagMatchMode::All && !self.inc_scoped.is_empty() {
            push_param("scoped_mode", self.scoped_mode.as_str());
        }
        for v in &self.inc_tag {
            push_param("inc_tag", v);
        }
        for v in &self.exc_tag {
            push_param("exc_tag", v);
        }
        if self.tag_mode != TagMatchMode::All && !self.inc_tag.is_empty() {
            push_param("tag_mode", self.tag_mode.as_str());
        }
        for v in &self.rating {
            push_param("rating", v);
        }
        for v in &self.exc_rating {
            push_param("exc_rating", v);
        }
        for v in &self.status {
            push_param("status", v);
        }
        if let Some(min_w) = self.min_words {
            push_param("min_words", &min_w.to_string());
        }
        if let Some(max_w) = self.max_words {
            push_param("max_words", &max_w.to_string());
        }
        if !self.lang.is_empty() {
            push_param("lang", &self.lang);
        }
        if !self.author.is_empty() {
            push_param("author", &self.author);
        }
        if self.page > 1 {
            push_param("page", &self.page.to_string());
        }

        if params.is_empty() {
            "/search".to_string()
        } else {
            format!("/search?{}", params.join("&"))
        }
    }

    pub fn with_sort(&self, sort: WorkSortOrder) -> String {
        let mut next = self.clone();
        next.sort = sort;
        next.page = 1;
        next.to_url()
    }

    pub fn with_page(&self, page: i64) -> String {
        let mut next = self.clone();
        next.page = page.max(1);
        next.to_url()
    }

    pub fn to_service_filter(&self, is_adult_verified: bool) -> work_service::ListWorksFilter {
        work_service::ListWorksFilter {
            fandom_id: None,
            fandom_slug: None,
            include_fandoms: self.inc_fandom.clone(),
            exclude_fandoms: self.exc_fandom.clone(),
            fandom_mode: self.fandom_mode,
            include_scoped_tags: self.inc_scoped.clone(),
            exclude_scoped_tags: self.exc_scoped.clone(),
            scoped_tag_mode: self.scoped_mode,
            include_global_tags: self.inc_tag.clone(),
            exclude_global_tags: self.exc_tag.clone(),
            global_tag_mode: self.tag_mode,
            include_ratings: self
                .rating
                .iter()
                .filter_map(|s| parse_rating_token(s))
                .collect(),
            exclude_ratings: self
                .exc_rating
                .iter()
                .filter_map(|s| parse_rating_token(s))
                .collect(),
            include_statuses: self
                .status
                .iter()
                .filter_map(|s| parse_status_token(s))
                .collect(),
            min_words: self.min_words,
            max_words: self.max_words,
            language: if self.lang.is_empty() {
                None
            } else {
                Some(self.lang.clone())
            },
            author: if self.author.is_empty() {
                None
            } else {
                Some(self.author.clone())
            },
            query: if self.q.is_empty() {
                None
            } else {
                Some(self.q.clone())
            },
            sort: Some(self.sort),
            is_adult_verified,
            limit: WORKS_PAGE_SIZE,
            offset: (self.page - 1) * WORKS_PAGE_SIZE,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActiveFilterChip {
    /// "include" | "exclude" | "meta"
    pub kind: &'static str,
    pub label: String,
    pub remove_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FandomOption {
    pub slug: String,
    pub name: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct GlobalTagOption {
    pub slug: String,
    pub name: String,
    pub tag_type: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct PageLink {
    pub page: i64,
    pub url: String,
    pub is_current: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryBuilderRule {
    pub group: String,    // "fandom" | "scoped" | "tag" | "rating"
    pub operator: String, // "include" | "exclude"
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryBuilderBootstrap {
    pub fandom_mode: String,
    pub scoped_mode: String,
    pub tag_mode: String,
    pub rules: Vec<QueryBuilderRule>,
    pub author: String,
    pub global_tags: Vec<GlobalTagOption>,
    pub fandoms: Vec<FandomOption>,
}

#[derive(Template)]
#[template(path = "works/list.html")]
pub struct WorksListTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub is_adult_verified: bool,
    pub works: Vec<WorkViewItem>,
    pub current_sort: String,
    pub current_q: String,
    pub clear_q_url: String,
    pub sort_relevance_url: String,
    pub sort_date_updated_url: String,
    pub sort_highest_rated_url: String,
    pub sort_most_popular_url: String,
    pub sort_most_read_url: String,
    pub active_chips: Vec<ActiveFilterChip>,
    pub reset_all_url: String,
    pub fandom_options: Vec<FandomOption>,
    pub selected_ratings: Vec<String>,
    pub selected_statuses: Vec<String>,
    pub min_words_str: String,
    pub max_words_str: String,
    pub selected_lang: String,
    pub available_languages: Vec<String>,
    pub selected_author: String,
    pub inc_fandoms: Vec<String>,
    pub exc_fandoms: Vec<String>,
    pub fandom_mode: String,
    pub inc_scoped: Vec<String>,
    pub exc_scoped: Vec<String>,
    pub scoped_mode: String,
    pub inc_tags: Vec<String>,
    pub exc_tags: Vec<String>,
    pub tag_mode: String,
    pub exc_ratings: Vec<String>,
    pub advanced_rule_count: usize,
    pub has_active_filters: bool,
    pub builder_bootstrap_json: String,
    pub total_results: i64,
    pub total_results_formatted: String,
    pub range_start: i64,
    pub range_end: i64,
    pub current_page: i64,
    pub total_pages: i64,
    pub prev_page_url: Option<String>,
    pub next_page_url: Option<String>,
    pub page_links: Vec<PageLink>,
}

impl WorksListTemplate {
    pub fn has_rating(&self, key: &str) -> bool {
        self.selected_ratings.iter().any(|r| r == key)
    }

    pub fn has_status(&self, key: &str) -> bool {
        self.selected_statuses.iter().any(|s| s == key)
    }

    pub fn word_preset_active(&self, preset: &str) -> bool {
        match preset {
            "short" => self.min_words_str.is_empty() && self.max_words_str == "5000",
            "medium" => self.min_words_str == "5000" && self.max_words_str == "25000",
            "long" => self.min_words_str == "25000" && self.max_words_str.is_empty(),
            _ => self.min_words_str.is_empty() && self.max_words_str.is_empty(),
        }
    }
}

#[derive(Template)]
#[template(path = "works/age_gate.html")]
pub struct AgeGateTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub work: WorkFullMetadata,
    pub work_view: WorkViewItem,
    pub rating_str: String,
    pub rating_class: String,
    pub filter_rating_value: Option<&'static str>,
    /// One of: "guest", "adult_disabled", "underage"
    pub gate_state: &'static str,
    pub next_url_encoded: String,
}

fn attach_rating_header(mut response: Response, rating: ContentRating) -> Response {
    if let Some(val) = rating.filter_rating_value() {
        if let Ok(header_val) = header::HeaderValue::from_str(val) {
            response
                .headers_mut()
                .insert(header::HeaderName::from_static("rating"), header_val);
        }
    }
    response
}

async fn render_age_gate_response(
    state: &AppState,
    work: shared::models::Work,
    session_auth: &SessionAuth,
    current_url: &str,
) -> Response {
    let rating = work.rating;
    let rating_str = rating.display_name().to_string();
    let rating_class = rating.css_class().to_string();
    let filter_rating_value = rating.filter_rating_value();

    let gate_state = match session_auth.user.as_ref() {
        None => "guest",
        Some(user) if user.is_age_verified && !user.adult_content_enabled => "adult_disabled",
        Some(_) => "underage",
    };

    let meta = match work_service::fetch_work_full_metadata(state, work).await {
        Ok(m) => m,
        Err(e) => return render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let work_view = WorkViewItem::from(meta.clone());

    let template = AgeGateTemplate {
        current_username: session_auth.username(),
        current_user_role: session_auth.role_str(),
        current_theme: session_auth.theme().to_string(),
        work: meta,
        work_view,
        rating_str,
        rating_class,
        filter_rating_value,
        gate_state,
        next_url_encoded: urlencoding::encode(current_url).into_owned(),
    };

    let mut response = (StatusCode::FORBIDDEN, template).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    attach_rating_header(response, rating)
}

#[derive(Template)]
#[template(path = "works/detail.html")]
pub struct WorkDetailTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub is_logged_in: bool,
    pub work: WorkFullMetadata,
    pub rating_str: String,
    pub rating_class: String,
    pub chapters: Vec<ChapterItem>,
    pub reading_progress: Option<WorkProgressResponse>,
    pub total_reading_time_formatted: String,
    pub epub_available: bool,
    pub pdf_available: bool,
    pub is_generating: bool,
    pub export_message: Option<String>,
    pub turnstile_site_key: Option<String>,
    pub work_slug: String,
    pub vibe_summary: shared::models::recommendation::WorkVibeSummary,
    pub mood_choices: Vec<crate::routes::web::recommendations_web::MoodChoice>,
    pub pacing_choices: Vec<crate::routes::web::recommendations_web::SimpleChoice>,
    pub focus_choices: Vec<crate::routes::web::recommendations_web::SimpleChoice>,
    pub vibe_feedback_message: Option<String>,
    pub vibe_feedback_is_error: bool,
    pub rec_mode: String,
    #[allow(dead_code)]
    pub rec_pmi_active: bool,
    pub rec_items: Vec<shared::models::recommendation::RecommendationItem>,
    pub engagement_token: String,
}

#[derive(Template)]
#[template(path = "works/export_buttons.html")]
pub struct ExportButtonsTemplate {
    pub is_logged_in: bool,
    pub work_slug: String,
    pub epub_available: bool,
    pub pdf_available: bool,
    pub is_generating: bool,
    pub poll_epub: bool,
    pub poll_pdf: bool,
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ExportStatusQuery {
    pub poll_epub: Option<bool>,
    pub poll_pdf: Option<bool>,
}

pub struct ChapterItem {
    pub id: Uuid,
    pub sequence_number: i32,
    pub title: String,
    pub word_count: i32,
    pub reading_time_formatted: String,
    pub is_completed: bool,
}

#[derive(Template)]
#[template(path = "works/read.html")]
pub struct ChapterReadTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    #[allow(dead_code)]
    pub work_id: Uuid,
    pub work_slug: String,
    pub work_title: String,
    pub work_rating: ContentRating,
    pub total_chapters: i32,
    pub likes_count: i32,
    pub chapter: ChapterReadItem,
    pub chapters: Vec<ChapterItem>,
    pub reading_progress_enabled: bool,
    pub chapter_reading_time: String,
    pub initial_progress_percent: f64,
    pub engagement_token: String,
    pub turnstile_site_key: Option<String>,
}

impl ChapterReadTemplate {
    pub fn initial_progress_percent_int(&self) -> i64 {
        self.initial_progress_percent as i64
    }
}

pub struct ChapterReadItem {
    pub id: Uuid,
    pub sequence_number: i32,
    pub title: String,
    pub content_html: String,
    pub word_count: i32,
    pub authors_note_before: String,
    pub authors_note_after: String,
}

fn build_active_filter_chips(
    browse: &WorksBrowseState,
    fandom_names: &HashMap<String, String>,
    tag_names: &HashMap<String, String>,
) -> Vec<ActiveFilterChip> {
    let mut chips = Vec::new();

    if !browse.q.is_empty() {
        let mut next = browse.clone();
        next.q.clear();
        if next.sort == WorkSortOrder::Relevance {
            next.sort = WorkSortOrder::DateUpdated;
        }
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "meta",
            label: format!("Search: \"{}\"", browse.q),
            remove_url: next.to_url(),
        });
    }

    for slug in &browse.inc_fandom {
        let mut next = browse.clone();
        next.inc_fandom.retain(|s| !s.eq_ignore_ascii_case(slug));
        next.page = 1;
        let display = fandom_names
            .get(&slug.to_lowercase())
            .cloned()
            .unwrap_or_else(|| slug.clone());
        chips.push(ActiveFilterChip {
            kind: "include",
            label: format!("Fandom: {}", display),
            remove_url: next.to_url(),
        });
    }
    if browse.inc_fandom.len() > 1 {
        let mut next = browse.clone();
        next.fandom_mode = if browse.fandom_mode == TagMatchMode::All {
            TagMatchMode::Any
        } else {
            TagMatchMode::All
        };
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "toggle",
            label: format!(
                "Fandoms: Match {}",
                browse.fandom_mode.as_str().to_uppercase()
            ),
            remove_url: next.to_url(),
        });
    }

    for slug in &browse.exc_fandom {
        let mut next = browse.clone();
        next.exc_fandom.retain(|s| !s.eq_ignore_ascii_case(slug));
        next.page = 1;
        let display = fandom_names
            .get(&slug.to_lowercase())
            .cloned()
            .unwrap_or_else(|| slug.clone());
        chips.push(ActiveFilterChip {
            kind: "exclude",
            label: format!("Exclude Fandom: {}", display),
            remove_url: next.to_url(),
        });
    }

    for name in &browse.inc_scoped {
        let mut next = browse.clone();
        next.inc_scoped.retain(|s| !s.eq_ignore_ascii_case(name));
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "include",
            label: name.clone(),
            remove_url: next.to_url(),
        });
    }
    if browse.inc_scoped.len() > 1 {
        let mut next = browse.clone();
        next.scoped_mode = if browse.scoped_mode == TagMatchMode::All {
            TagMatchMode::Any
        } else {
            TagMatchMode::All
        };
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "toggle",
            label: format!(
                "Ships/Chars: Match {}",
                browse.scoped_mode.as_str().to_uppercase()
            ),
            remove_url: next.to_url(),
        });
    }

    for name in &browse.exc_scoped {
        let mut next = browse.clone();
        next.exc_scoped.retain(|s| !s.eq_ignore_ascii_case(name));
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "exclude",
            label: format!("Exclude: {}", name),
            remove_url: next.to_url(),
        });
    }

    for slug in &browse.inc_tag {
        let mut next = browse.clone();
        next.inc_tag.retain(|s| !s.eq_ignore_ascii_case(slug));
        next.page = 1;
        let display = tag_names
            .get(&slug.to_lowercase())
            .cloned()
            .unwrap_or_else(|| slug.clone());
        chips.push(ActiveFilterChip {
            kind: "include",
            label: display,
            remove_url: next.to_url(),
        });
    }
    if browse.inc_tag.len() > 1 {
        let mut next = browse.clone();
        next.tag_mode = if browse.tag_mode == TagMatchMode::All {
            TagMatchMode::Any
        } else {
            TagMatchMode::All
        };
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "toggle",
            label: format!("Tags: Match {}", browse.tag_mode.as_str().to_uppercase()),
            remove_url: next.to_url(),
        });
    }

    for slug in &browse.exc_tag {
        let mut next = browse.clone();
        next.exc_tag.retain(|s| !s.eq_ignore_ascii_case(slug));
        next.page = 1;
        let display = tag_names
            .get(&slug.to_lowercase())
            .cloned()
            .unwrap_or_else(|| slug.clone());
        chips.push(ActiveFilterChip {
            kind: "exclude",
            label: format!("Exclude: {}", display),
            remove_url: next.to_url(),
        });
    }

    for r in &browse.rating {
        let mut next = browse.clone();
        next.rating.retain(|x| x != r);
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "include",
            label: format!("Rating: {}", rating_display_label(r)),
            remove_url: next.to_url(),
        });
    }

    for r in &browse.exc_rating {
        let mut next = browse.clone();
        next.exc_rating.retain(|x| x != r);
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "exclude",
            label: format!("Exclude Rating: {}", rating_display_label(r)),
            remove_url: next.to_url(),
        });
    }

    for st in &browse.status {
        let mut next = browse.clone();
        next.status.retain(|x| x != st);
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "meta",
            label: format!("Status: {}", status_display_label(st)),
            remove_url: next.to_url(),
        });
    }

    if browse.min_words.is_some() || browse.max_words.is_some() {
        let mut next = browse.clone();
        next.min_words = None;
        next.max_words = None;
        next.page = 1;
        let label = match (browse.min_words, browse.max_words) {
            (Some(min), Some(max)) => {
                format!(
                    "Words: {}–{}",
                    format_number_commas(min),
                    format_number_commas(max)
                )
            }
            (Some(min), None) => format!("Words: {}+", format_number_commas(min)),
            (None, Some(max)) => format!("Words: ≤{}", format_number_commas(max)),
            (None, None) => String::new(),
        };
        chips.push(ActiveFilterChip {
            kind: "meta",
            label,
            remove_url: next.to_url(),
        });
    }

    if !browse.lang.is_empty() {
        let mut next = browse.clone();
        next.lang.clear();
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "meta",
            label: format!("Language: {}", browse.lang.to_uppercase()),
            remove_url: next.to_url(),
        });
    }

    if !browse.author.is_empty() {
        let mut next = browse.clone();
        next.author.clear();
        next.page = 1;
        chips.push(ActiveFilterChip {
            kind: "meta",
            label: format!("Author: {}", browse.author),
            remove_url: next.to_url(),
        });
    }

    chips
}

pub async fn list_works_web(
    State(state): State<AppState>,
    RawQuery(raw_query): RawQuery,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();

    let mut browse = WorksBrowseState::from_raw_query(raw_query.as_deref());
    let filter = browse.to_service_filter(age_ctx.is_adult_verified);

    let mut search_res = search_service::search_works(&state, &filter)
        .await
        .unwrap_or(search_service::SearchWorksResult {
            works: Vec::new(),
            total: 0,
        });

    let total_results = search_res.total;
    let total_pages = ((total_results + WORKS_PAGE_SIZE - 1) / WORKS_PAGE_SIZE).max(1);
    if browse.page > total_pages {
        browse.page = total_pages;
        let clamped_filter = browse.to_service_filter(age_ctx.is_adult_verified);
        search_res = search_service::search_works(&state, &clamped_filter)
            .await
            .unwrap_or(search_service::SearchWorksResult {
                works: Vec::new(),
                total: total_results,
            });
    }

    let hydrated = work_service::fetch_works_full_metadata_batch(&state, search_res.works)
        .await
        .unwrap_or_default();
    let work_items: Vec<WorkViewItem> = hydrated.into_iter().map(WorkViewItem::from).collect();

    // Load taxonomy options for sidebar & query builder
    let all_fandoms = tag_service::list_all_fandoms(&state)
        .await
        .unwrap_or_default();
    let all_global_tags = tag_service::list_all_global_tags(&state)
        .await
        .unwrap_or_default();
    let mut available_languages = work_service::list_distinct_published_languages(&state)
        .await
        .unwrap_or_default();
    if available_languages.is_empty() {
        available_languages.push("en".to_string());
    }

    let fandom_names: HashMap<String, String> = all_fandoms
        .iter()
        .map(|f| (f.slug.to_lowercase(), f.name.clone()))
        .collect();
    let tag_names: HashMap<String, String> = all_global_tags
        .iter()
        .map(|t| (t.slug.to_lowercase(), t.name.clone()))
        .collect();

    let fandom_options: Vec<FandomOption> = all_fandoms
        .iter()
        .map(|f| FandomOption {
            slug: f.slug.clone(),
            name: f.name.clone(),
            selected: browse
                .inc_fandom
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&f.slug)),
        })
        .collect();

    let global_tag_options: Vec<GlobalTagOption> = all_global_tags
        .iter()
        .map(|t| GlobalTagOption {
            slug: t.slug.clone(),
            name: t.name.clone(),
            tag_type: match t.tag_type {
                GlobalTagType::Warning => "warning".to_string(),
                GlobalTagType::Category => "category".to_string(),
                GlobalTagType::Flavor => "flavor".to_string(),
            },
            description: t.description.clone().unwrap_or_default(),
        })
        .collect();

    // Build Query Builder initial rules from URL state
    let mut builder_rules = Vec::new();
    for slug in &browse.inc_fandom {
        builder_rules.push(QueryBuilderRule {
            group: "fandom".to_string(),
            operator: "include".to_string(),
            value: slug.clone(),
            label: fandom_names
                .get(&slug.to_lowercase())
                .cloned()
                .unwrap_or_else(|| slug.clone()),
        });
    }
    for slug in &browse.exc_fandom {
        builder_rules.push(QueryBuilderRule {
            group: "fandom".to_string(),
            operator: "exclude".to_string(),
            value: slug.clone(),
            label: fandom_names
                .get(&slug.to_lowercase())
                .cloned()
                .unwrap_or_else(|| slug.clone()),
        });
    }
    for name in &browse.inc_scoped {
        builder_rules.push(QueryBuilderRule {
            group: "scoped".to_string(),
            operator: "include".to_string(),
            value: name.clone(),
            label: name.clone(),
        });
    }
    for name in &browse.exc_scoped {
        builder_rules.push(QueryBuilderRule {
            group: "scoped".to_string(),
            operator: "exclude".to_string(),
            value: name.clone(),
            label: name.clone(),
        });
    }
    for slug in &browse.inc_tag {
        builder_rules.push(QueryBuilderRule {
            group: "tag".to_string(),
            operator: "include".to_string(),
            value: slug.clone(),
            label: tag_names
                .get(&slug.to_lowercase())
                .cloned()
                .unwrap_or_else(|| slug.clone()),
        });
    }
    for slug in &browse.exc_tag {
        builder_rules.push(QueryBuilderRule {
            group: "tag".to_string(),
            operator: "exclude".to_string(),
            value: slug.clone(),
            label: tag_names
                .get(&slug.to_lowercase())
                .cloned()
                .unwrap_or_else(|| slug.clone()),
        });
    }
    for r in &browse.exc_rating {
        builder_rules.push(QueryBuilderRule {
            group: "rating".to_string(),
            operator: "exclude".to_string(),
            value: r.clone(),
            label: rating_display_label(r).to_string(),
        });
    }

    let advanced_rule_count = browse.exc_fandom.len()
        + browse.inc_scoped.len()
        + browse.exc_scoped.len()
        + browse.inc_tag.len()
        + browse.exc_tag.len()
        + browse.exc_rating.len()
        + usize::from(!browse.author.is_empty())
        + usize::from(browse.fandom_mode != TagMatchMode::Any && browse.inc_fandom.len() > 1)
        + usize::from(browse.scoped_mode != TagMatchMode::All && browse.inc_scoped.len() > 1)
        + usize::from(browse.tag_mode != TagMatchMode::All && browse.inc_tag.len() > 1);

    let builder_bootstrap = QueryBuilderBootstrap {
        fandom_mode: browse.fandom_mode.as_str().to_string(),
        scoped_mode: browse.scoped_mode.as_str().to_string(),
        tag_mode: browse.tag_mode.as_str().to_string(),
        rules: builder_rules,
        author: browse.author.clone(),
        global_tags: global_tag_options,
        fandoms: fandom_options.clone(),
    };
    let builder_bootstrap_json =
        serde_json::to_string(&builder_bootstrap).unwrap_or_else(|_| "{}".to_string());

    let active_chips = build_active_filter_chips(&browse, &fandom_names, &tag_names);
    let has_active_filters = !active_chips.is_empty();

    let mut clear_q_state = browse.clone();
    clear_q_state.q.clear();
    if clear_q_state.sort == WorkSortOrder::Relevance {
        clear_q_state.sort = WorkSortOrder::DateUpdated;
    }
    clear_q_state.page = 1;

    let reset_all_url =
        if browse.sort == WorkSortOrder::DateUpdated || browse.sort == WorkSortOrder::Relevance {
            "/search".to_string()
        } else {
            format!("/search?sort={}", browse.sort.as_str())
        };

    let range_start = if total_results == 0 {
        0
    } else {
        (browse.page - 1) * WORKS_PAGE_SIZE + 1
    };
    let range_end = (range_start - 1 + work_items.len() as i64).max(0);

    let prev_page_url = if browse.page > 1 {
        Some(browse.with_page(browse.page - 1))
    } else {
        None
    };
    let next_page_url = if browse.page < total_pages {
        Some(browse.with_page(browse.page + 1))
    } else {
        None
    };

    let start_page = (browse.page - 2).max(1);
    let end_page = (start_page + 4).min(total_pages);
    let page_links: Vec<PageLink> = (start_page..=end_page)
        .map(|p| PageLink {
            page: p,
            url: browse.with_page(p),
            is_current: p == browse.page,
        })
        .collect();

    WorksListTemplate {
        current_username,
        current_user_role,
        current_theme: session_auth.theme().to_string(),
        is_adult_verified: age_ctx.is_adult_verified,
        works: work_items,
        current_sort: browse.sort.as_str().to_string(),
        current_q: browse.q.clone(),
        clear_q_url: clear_q_state.to_url(),
        sort_relevance_url: browse.with_sort(WorkSortOrder::Relevance),
        sort_date_updated_url: browse.with_sort(WorkSortOrder::DateUpdated),
        sort_highest_rated_url: browse.with_sort(WorkSortOrder::HighestRated),
        sort_most_popular_url: browse.with_sort(WorkSortOrder::MostPopular),
        sort_most_read_url: browse.with_sort(WorkSortOrder::MostRead),
        active_chips,
        reset_all_url,
        fandom_options,
        selected_ratings: browse.rating,
        selected_statuses: browse.status,
        min_words_str: browse.min_words.map(|n| n.to_string()).unwrap_or_default(),
        max_words_str: browse.max_words.map(|n| n.to_string()).unwrap_or_default(),
        selected_lang: browse.lang,
        available_languages,
        selected_author: browse.author,
        inc_fandoms: browse.inc_fandom,
        exc_fandoms: browse.exc_fandom,
        fandom_mode: browse.fandom_mode.as_str().to_string(),
        inc_scoped: browse.inc_scoped,
        exc_scoped: browse.exc_scoped,
        scoped_mode: browse.scoped_mode.as_str().to_string(),
        inc_tags: browse.inc_tag,
        exc_tags: browse.exc_tag,
        tag_mode: browse.tag_mode.as_str().to_string(),
        exc_ratings: browse.exc_rating,
        advanced_rule_count,
        has_active_filters,
        builder_bootstrap_json,
        total_results,
        total_results_formatted: format_number_commas(total_results as i32),
        range_start,
        range_end,
        current_page: browse.page,
        total_pages,
        prev_page_url,
        next_page_url,
        page_links,
    }
}

pub async fn get_work_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<WorkDetailQuery>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let wpm = session_auth
        .user
        .as_ref()
        .map(|u| u.reading_speed_wpm)
        .unwrap_or(200);

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if let Err(e) =
        work_service::ensure_work_publicly_readable(&state, &work, session_auth.user.as_ref()).await
    {
        return render_html_error(e.status_code(), e.user_message());
    }

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        let current_url = format!("/works/{}", slug);
        return render_age_gate_response(&state, work, &session_auth, &current_url).await;
    }

    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let subnet = shared::crypto::mask_ip_to_subnet(&client_ip);
    let engagement_token =
        shared::crypto::sign_engagement_token(&work.id, &subnet, &state.config().edge_hmac_secret);

    let meta = match work_service::fetch_work_full_metadata(&state, work.clone()).await {
        Ok(m) => m,
        Err(e) => return render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let chapters = work_service::fetch_published_chapters(&state, work.id)
        .await
        .unwrap_or_default();

    // Query user's completed chapters if logged in
    let completed_sequences = if let Some(ref user) = session_auth.user {
        reading_progress_service::get_completed_chapter_sequences(&state, user.id, work.id)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let chapter_items = chapters
        .into_iter()
        .map(|c| {
            let reading_time =
                format_reading_time(calculate_reading_time_minutes(c.word_count, wpm));
            let is_completed = completed_sequences.contains(&c.sequence_number);
            ChapterItem {
                id: c.id,
                sequence_number: c.sequence_number,
                title: c.title,
                word_count: c.word_count,
                reading_time_formatted: reading_time,
                is_completed,
            }
        })
        .collect();

    let reading_progress = if session_auth.user.is_some() {
        reading_progress_service::get_work_reading_progress(
            &state,
            session_auth.user.as_ref(),
            work.id,
            1,
        )
        .await
        .ok()
    } else {
        None
    };

    let total_reading_time_formatted =
        format_reading_time(calculate_reading_time_minutes(work.word_count, wpm));

    let is_logged_in = session_auth.user.is_some();
    let (epub_available, pdf_available) = if is_logged_in {
        match shared::services::export_service::get_work_export_status(
            state.db(),
            state.storage(),
            work.id,
        )
        .await
        {
            Ok(status) => (status.epub_available, status.pdf_available),
            Err(_) => (false, false),
        }
    } else {
        (false, false)
    };

    let is_generating = query.export_queued.is_some();
    let export_message = match query.export_queued.as_deref() {
        Some("epub") => {
            Some("⏳ EPUB compilation in progress... checking automatically...".to_string())
        }
        Some("pdf") => {
            Some("⏳ PDF compilation in progress... checking automatically...".to_string())
        }
        _ => None,
    };

    let viewer_user_id = session_auth.user.as_ref().map(|u| u.id);
    let vibe_summary = crate::services::recommendation_service::get_work_vibe_summary(
        &state,
        work.id,
        viewer_user_id,
    )
    .await
    .unwrap_or_default();

    let recs = crate::services::recommendation_service::get_similar_works(
        &state,
        work.id,
        shared::models::recommendation::RecommendationMode::SameFandom,
        viewer_user_id,
        age_ctx.is_adult_verified,
        6,
        false,
    )
    .await
    .unwrap_or(
        shared::models::recommendation::WorkRecommendationsResponse {
            source_work_id: work.id,
            mode: shared::models::recommendation::RecommendationMode::SameFandom,
            pmi_active: false,
            items: Vec::new(),
        },
    );

    let template = WorkDetailTemplate {
        current_username,
        current_user_role,
        current_theme: session_auth.theme().to_string(),
        is_logged_in,
        work_slug: meta.slug.clone(),
        work: meta,
        rating_str: work.rating.display_name().to_string(),
        rating_class: work.rating.css_class().to_string(),
        chapters: chapter_items,
        reading_progress,
        total_reading_time_formatted,
        epub_available,
        pdf_available,
        is_generating,
        export_message,
        turnstile_site_key: state.config().turnstile_site_key.clone(),
        vibe_summary,
        mood_choices: crate::routes::web::recommendations_web::build_mood_choices(),
        pacing_choices: crate::routes::web::recommendations_web::build_pacing_choices(),
        focus_choices: crate::routes::web::recommendations_web::build_focus_choices(),
        vibe_feedback_message: None,
        vibe_feedback_is_error: false,
        rec_mode: recs.mode.as_str().to_string(),
        rec_pmi_active: recs.pmi_active,
        rec_items: recs.items,
        engagement_token,
    };

    let work_rating = template.work.rating;
    attach_rating_header(template.into_response(), work_rating)
}

pub async fn download_epub_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if work.status != shared::models::WorkStatus::Published {
        return render_html_error(
            StatusCode::NOT_FOUND,
            "Work not found or not published".to_string(),
        );
    }

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return attach_rating_header(
            render_html_error(
                StatusCode::FORBIDDEN,
                "Age verification is required to download this adult content.".to_string(),
            ),
            work.rating,
        );
    }

    match shared::services::export_service::request_export(
        state.db(),
        state.storage(),
        state.redis(),
        state.dispatcher(),
        user.id,
        work.id,
        &work.slug,
        shared::services::export_service::ExportFormat::Epub,
    )
    .await
    {
        Ok(shared::services::export_service::ExportStatus::Ready { download_url, .. }) => {
            attach_rating_header(
                (
                    StatusCode::TEMPORARY_REDIRECT,
                    [
                        (header::LOCATION, download_url),
                        (
                            header::CACHE_CONTROL,
                            "no-store, no-cache, must-revalidate".to_string(),
                        ),
                        (header::PRAGMA, "no-cache".to_string()),
                        (header::EXPIRES, "0".to_string()),
                    ],
                )
                    .into_response(),
                work.rating,
            )
        }
        Ok(shared::services::export_service::ExportStatus::Queued) => {
            Redirect::to(&format!("/works/{}?export_queued=epub", work.slug)).into_response()
        }
        Err(AppError::RateLimitExceeded) => render_html_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Daily export quota exceeded. Please try again tomorrow.".to_string(),
        ),
        Err(e) => render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn download_pdf_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if work.status != shared::models::WorkStatus::Published {
        return render_html_error(
            StatusCode::NOT_FOUND,
            "Work not found or not published".to_string(),
        );
    }

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return attach_rating_header(
            render_html_error(
                StatusCode::FORBIDDEN,
                "Age verification is required to download this adult content.".to_string(),
            ),
            work.rating,
        );
    }

    match shared::services::export_service::request_export(
        state.db(),
        state.storage(),
        state.redis(),
        state.dispatcher(),
        user.id,
        work.id,
        &work.slug,
        shared::services::export_service::ExportFormat::Pdf,
    )
    .await
    {
        Ok(shared::services::export_service::ExportStatus::Ready { download_url, .. }) => {
            attach_rating_header(
                (
                    StatusCode::TEMPORARY_REDIRECT,
                    [
                        (header::LOCATION, download_url),
                        (
                            header::CACHE_CONTROL,
                            "no-store, no-cache, must-revalidate".to_string(),
                        ),
                        (header::PRAGMA, "no-cache".to_string()),
                        (header::EXPIRES, "0".to_string()),
                    ],
                )
                    .into_response(),
                work.rating,
            )
        }
        Ok(shared::services::export_service::ExportStatus::Queued) => {
            Redirect::to(&format!("/works/{}?export_queued=pdf", work.slug)).into_response()
        }
        Err(AppError::RateLimitExceeded) => render_html_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Daily export quota exceeded. Please try again tomorrow.".to_string(),
        ),
        Err(e) => render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn generate_export_web(
    State(state): State<AppState>,
    Path((slug, format_type)): Path<(String, String)>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => {
            return ExportButtonsTemplate {
                is_logged_in: false,
                work_slug: slug,
                epub_available: false,
                pdf_available: false,
                is_generating: false,
                poll_epub: false,
                poll_pdf: false,
                message: Some("⚠️ Please log in to generate e-books.".to_string()),
            }
            .into_response()
        }
    };

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if work.status != shared::models::WorkStatus::Published {
        return render_html_error(
            StatusCode::NOT_FOUND,
            "Work not found or not published".to_string(),
        );
    }

    let export_fmt = match shared::services::export_service::ExportFormat::parse(&format_type) {
        Ok(f) => f,
        Err(_) => return (StatusCode::BAD_REQUEST, "Unsupported export format").into_response(),
    };

    let status = shared::services::export_service::get_work_export_status(
        state.db(),
        state.storage(),
        work.id,
    )
    .await
    .unwrap_or(shared::services::export_service::WorkExportStatus {
        epub_available: false,
        pdf_available: false,
    });

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return ExportButtonsTemplate {
            is_logged_in: true,
            work_slug: work.slug,
            epub_available: status.epub_available,
            pdf_available: status.pdf_available,
            is_generating: false,
            poll_epub: false,
            poll_pdf: false,
            message: Some(
                "⚠️ Age verification is required to generate exports for adult content."
                    .to_string(),
            ),
        }
        .into_response();
    }

    if let Err(e) = shared::services::export_service::queue_export(
        state.redis(),
        state.dispatcher(),
        user.id,
        work.id,
        export_fmt,
    )
    .await
    {
        return ExportButtonsTemplate {
            is_logged_in: true,
            work_slug: work.slug,
            epub_available: status.epub_available,
            pdf_available: status.pdf_available,
            is_generating: false,
            poll_epub: false,
            poll_pdf: false,
            message: Some(format!("⚠️ {}", e)),
        }
        .into_response();
    }

    let is_epub = export_fmt == shared::services::export_service::ExportFormat::Epub;
    let is_pdf = export_fmt == shared::services::export_service::ExportFormat::Pdf;
    let poll_epub = is_epub;
    let poll_pdf = is_pdf;

    let template = ExportButtonsTemplate {
        is_logged_in: true,
        work_slug: work.slug,
        epub_available: status.epub_available,
        pdf_available: status.pdf_available,
        is_generating: true,
        poll_epub,
        poll_pdf,
        message: Some(format!(
            "⏳ {} compilation in progress... checking automatically...",
            format_type.to_uppercase()
        )),
    };

    template.into_response()
}

pub async fn get_export_status_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<ExportStatusQuery>,
    session_auth: SessionAuth,
) -> Response {
    let is_logged_in = session_auth.user.is_some();
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if work.status != shared::models::WorkStatus::Published {
        return render_html_error(
            StatusCode::NOT_FOUND,
            "Work not found or not published".to_string(),
        );
    }

    let (epub_available, pdf_available) = if is_logged_in {
        match shared::services::export_service::get_work_export_status(
            state.db(),
            state.storage(),
            work.id,
        )
        .await
        {
            Ok(s) => (s.epub_available, s.pdf_available),
            Err(_) => (false, false),
        }
    } else {
        (false, false)
    };

    let poll_epub = query.poll_epub.unwrap_or(false);
    let poll_pdf = query.poll_pdf.unwrap_or(false);

    let epub_pending = poll_epub && !epub_available;
    let pdf_pending = poll_pdf && !pdf_available;
    let is_generating = epub_pending || pdf_pending;

    let message = if is_generating {
        Some("⏳ Compilation in progress... checking automatically...".to_string())
    } else if (poll_epub && epub_available) || (poll_pdf && pdf_available) {
        Some("✅ E-Book ready for download!".to_string())
    } else {
        None
    };

    let template = ExportButtonsTemplate {
        is_logged_in,
        work_slug: work.slug,
        epub_available,
        pdf_available,
        is_generating,
        poll_epub: epub_pending,
        poll_pdf: pdf_pending,
        message,
    };

    template.into_response()
}

pub async fn read_chapter_web(
    State(state): State<AppState>,
    Path((slug, seq)): Path<(String, i32)>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let wpm = session_auth
        .user
        .as_ref()
        .map(|u| u.reading_speed_wpm)
        .unwrap_or(200);

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if let Err(e) =
        work_service::ensure_work_publicly_readable(&state, &work, session_auth.user.as_ref()).await
    {
        return render_html_error(e.status_code(), e.user_message());
    }

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        let current_url = format!("/works/{}/chapters/{}", slug, seq);
        return render_age_gate_response(&state, work, &session_auth, &current_url).await;
    }

    // Privacy-preserving unique view tracking in Redis
    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let subnet = shared::crypto::mask_ip_to_subnet(&client_ip);
    let engagement_token =
        shared::crypto::sign_engagement_token(&work.id, &subnet, &state.config().edge_hmac_secret);

    let chapter = match work_service::get_published_chapter_details(&state, work.id, seq).await {
        Ok(c) => c,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    let reading_progress_enabled = session_auth
        .user
        .as_ref()
        .map(|u| u.reading_history_enabled)
        .unwrap_or(false);

    let reading_progress = if reading_progress_enabled {
        reading_progress_service::get_work_reading_progress(
            &state,
            session_auth.user.as_ref(),
            work.id,
            seq,
        )
        .await
        .ok()
    } else {
        None
    };

    let initial_progress_percent = reading_progress
        .as_ref()
        .map(|p| p.chapter_progress_percent)
        .unwrap_or(0.0);

    let chapter_reading_time =
        format_reading_time(calculate_reading_time_minutes(chapter.word_count, wpm));

    let all_chapters = work_service::fetch_published_chapters(&state, work.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            let reading_time =
                format_reading_time(calculate_reading_time_minutes(c.word_count, wpm));
            ChapterItem {
                id: c.id,
                sequence_number: c.sequence_number,
                title: c.title,
                word_count: c.word_count,
                reading_time_formatted: reading_time,
                is_completed: false,
            }
        })
        .collect();

    let template = ChapterReadTemplate {
        current_username,
        current_user_role,
        current_theme: session_auth.theme().to_string(),
        work_id: work.id,
        work_slug: work.slug,
        work_title: work.title,
        work_rating: work.rating,
        total_chapters: work.chapter_count,
        likes_count: work.likes_count,
        chapter: ChapterReadItem {
            id: chapter.id,
            sequence_number: chapter.sequence_number,
            title: chapter.title,
            content_html: chapter.content_html,
            word_count: chapter.word_count,
            authors_note_before: chapter.authors_note_before.unwrap_or_default(),
            authors_note_after: chapter.authors_note_after.unwrap_or_default(),
        },
        chapters: all_chapters,
        reading_progress_enabled,
        chapter_reading_time,
        initial_progress_percent,
        engagement_token,
        turnstile_site_key: state.config().turnstile_site_key.clone(),
    };

    let work_rating = template.work_rating;
    attach_rating_header(template.into_response(), work_rating)
}

#[derive(Template)]
#[template(path = "works/like_button.html")]
pub struct LikeButtonTemplate {
    pub work_slug: String,
    pub token: String,
    pub likes_count: i32,
}

#[derive(Template)]
#[template(path = "works/liked_button.html")]
pub struct LikedButtonTemplate {
    pub work_slug: String,
    pub likes_count: i32,
}

#[derive(Debug, serde::Deserialize)]
pub struct LikeSubmitForm {
    pub token: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct ViewSubmitForm {
    pub token: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct LikeButtonQuery {
    pub token: Option<String>,
}

pub async fn post_work_view_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    geo: EdgeGeo,
    axum::Form(form): axum::Form<ViewSubmitForm>,
) -> Response {
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if work.status != shared::models::WorkStatus::Published {
        return render_html_error(StatusCode::NOT_FOUND, "Work not found".to_string());
    }

    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());

    match crate::services::views_service::record_work_view(
        &state,
        work.id,
        &client_ip,
        form.token.as_deref(),
    )
    .await
    {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => render_html_error(e.status_code(), e.user_message()),
    }
}

pub async fn get_like_button_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<LikeButtonQuery>,
    geo: EdgeGeo,
    _session_auth: SessionAuth,
) -> Response {
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if work.status != shared::models::WorkStatus::Published {
        return render_html_error(StatusCode::NOT_FOUND, "Work not found".to_string());
    }

    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let subnet = shared::crypto::mask_ip_to_subnet(&client_ip);

    // Reuse the page-load engagement token if it is genuinely valid (>= 5s dwell time);
    // otherwise mint a fresh non-backdated token so direct GET requests cannot bypass the time-lock.
    let token = match query.token {
        Some(t)
            if shared::crypto::verify_engagement_token(
                &t,
                &work.id,
                &subnet,
                &state.config().edge_hmac_secret,
            ) =>
        {
            t
        }
        _ => shared::crypto::sign_engagement_token(
            &work.id,
            &subnet,
            &state.config().edge_hmac_secret,
        ),
    };

    let template = LikeButtonTemplate {
        work_slug: work.slug,
        token,
        likes_count: work.likes_count,
    };

    template.into_response()
}

pub async fn post_work_like_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    axum::Form(form): axum::Form<LikeSubmitForm>,
) -> Response {
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    if work.status != shared::models::WorkStatus::Published {
        return render_html_error(StatusCode::NOT_FOUND, "Work not found".to_string());
    }

    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let user_opt = session_auth.user.as_ref();

    match crate::services::likes_service::record_work_like(
        &state,
        work.id,
        user_opt,
        &client_ip,
        form.token.as_deref(),
    )
    .await
    {
        Ok((new_count, _)) => {
            let template = LikedButtonTemplate {
                work_slug: work.slug,
                likes_count: new_count,
            };
            template.into_response()
        }
        Err(e) => render_html_error(e.status_code(), e.user_message()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_browse_state_parses_complex_query() {
        let qs = "q=Force&sort=most_popular&fandom=star-wars&inc_fandom=star-trek&exc_fandom=harry-potter&fandom_mode=all&inc_scoped=Luke+Skywalker&inc_scoped=Anakin+Skywalker+%2F+Padm%C3%A9+Amidala&exc_scoped=Voldemort&scoped_mode=any&inc_tag=slow-burn&inc_tag=found-family&exc_tag=angst&tag_mode=any&rating=general&rating=teen&exc_rating=mature&status=complete&min_words=1000&max_words=25000&lang=EN&author=cosmic_scribe&page=2";
        let state = WorksBrowseState::from_raw_query(Some(qs));

        assert_eq!(state.q, "Force");
        assert_eq!(state.sort, WorkSortOrder::MostPopular);
        assert_eq!(state.page, 2);
        assert_eq!(state.inc_fandom, vec!["star-wars", "star-trek"]);
        assert_eq!(state.exc_fandom, vec!["harry-potter"]);
        assert_eq!(state.fandom_mode, TagMatchMode::All);
        assert_eq!(
            state.inc_scoped,
            vec!["Luke Skywalker", "Anakin Skywalker / Padmé Amidala"]
        );
        assert_eq!(state.exc_scoped, vec!["Voldemort"]);
        assert_eq!(state.scoped_mode, TagMatchMode::Any);
        assert_eq!(state.inc_tag, vec!["slow-burn", "found-family"]);
        assert_eq!(state.exc_tag, vec!["angst"]);
        assert_eq!(state.tag_mode, TagMatchMode::Any);
        assert_eq!(state.rating, vec!["general", "teen"]);
        assert_eq!(state.exc_rating, vec!["mature"]);
        assert_eq!(state.status, vec!["complete"]);
        assert_eq!(state.min_words, Some(1000));
        assert_eq!(state.max_words, Some(25000));
        assert_eq!(state.lang, "en");
        assert_eq!(state.author, "cosmic_scribe");
    }

    #[test]
    fn test_browse_state_preserves_filters_across_sort_and_resets_page() {
        let state = WorksBrowseState::from_raw_query(Some(
            "q=Force&inc_fandom=star-wars&exc_tag=angst&page=3",
        ));
        let sorted_url = state.with_sort(WorkSortOrder::HighestRated);
        assert!(sorted_url.starts_with("/search?"));
        assert!(sorted_url.contains("q=Force"));
        assert!(sorted_url.contains("inc_fandom=star-wars"));
        assert!(sorted_url.contains("exc_tag=angst"));
        assert!(sorted_url.contains("sort=highest_rated"));
        assert!(!sorted_url.contains("page="));
    }

    #[test]
    fn test_fresh_keyword_search_auto_selects_relevance() {
        let fresh = WorksBrowseState::from_raw_query(Some("q=Dragons"));
        assert_eq!(fresh.sort, WorkSortOrder::Relevance);
        assert_eq!(fresh.to_url(), "/search?q=Dragons");

        let explicit = WorksBrowseState::from_raw_query(Some("q=Dragons&sort=date_updated"));
        assert_eq!(explicit.sort, WorkSortOrder::DateUpdated);
        assert!(explicit.to_url().contains("sort=date_updated"));

        let no_q_rel = WorksBrowseState::from_raw_query(Some("sort=relevance"));
        assert_eq!(no_q_rel.sort, WorkSortOrder::DateUpdated);
    }
}
