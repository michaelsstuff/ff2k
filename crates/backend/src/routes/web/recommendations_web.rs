use crate::{
    error::render_html_error,
    extractors::{AgeGateContext, SessionAuth},
    services::{recommendation_service, work_service},
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
    Form,
};
use serde::Deserialize;
use shared::models::recommendation::{
    RecommendationEngineStatusDto, RecommendationItem, RecommendationMode, SubmitVibeVoteRequest,
    WorkVibeSummary, CURATED_FOCUS, CURATED_MOODS, CURATED_PACING,
};
use uuid::Uuid;

#[derive(Template)]
#[template(path = "about/recommendations.html")]
pub struct AboutRecommendationsTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub status: RecommendationEngineStatusDto,
    pub coverage_pct: String,
}

#[derive(Debug, Deserialize, Default)]
pub struct RecsPartialQuery {
    pub mode: Option<String>,
}

#[derive(Template)]
#[template(path = "works/_recommendations_section.html")]
pub struct WorkRecommendationsPartialTemplate {
    pub work_slug: String,
    pub rec_mode: String,
    pub rec_pmi_active: bool,
    pub is_logged_in: bool,
    pub rec_items: Vec<RecommendationItem>,
}

#[derive(Debug, Clone)]
pub struct MoodChoice {
    pub key: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
}

#[derive(Debug, Clone)]
pub struct SimpleChoice {
    pub key: &'static str,
    pub label: &'static str,
}

#[derive(Template)]
#[template(path = "works/_vibe_vote_box.html")]
pub struct VibeVoteBoxTemplate {
    pub work_slug: String,
    pub is_logged_in: bool,
    pub vibe_summary: WorkVibeSummary,
    pub mood_choices: Vec<MoodChoice>,
    pub pacing_choices: Vec<SimpleChoice>,
    pub focus_choices: Vec<SimpleChoice>,
    pub vibe_feedback_message: Option<String>,
    pub vibe_feedback_is_error: bool,
}

pub fn build_mood_choices() -> Vec<MoodChoice> {
    CURATED_MOODS
        .iter()
        .map(|(k, l, i)| MoodChoice {
            key: k,
            label: l,
            icon: i,
        })
        .collect()
}

pub fn build_pacing_choices() -> Vec<SimpleChoice> {
    CURATED_PACING
        .iter()
        .map(|(k, l)| SimpleChoice { key: k, label: l })
        .collect()
}

pub fn build_focus_choices() -> Vec<SimpleChoice> {
    CURATED_FOCUS
        .iter()
        .map(|(k, l)| SimpleChoice { key: k, label: l })
        .collect()
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum OneOrManyString {
    Many(Vec<String>),
    One(String),
}

fn deserialize_one_or_many_strings<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(
        match Option::<OneOrManyString>::deserialize(deserializer)? {
            Some(OneOrManyString::Many(v)) => v,
            Some(OneOrManyString::One(s)) => vec![s],
            None => Vec::new(),
        },
    )
}

#[derive(Debug, Deserialize)]
pub struct VibeVoteForm {
    #[serde(default, deserialize_with = "deserialize_one_or_many_strings")]
    pub moods: Vec<String>,
    pub pacing: Option<String>,
    pub focus: Option<String>,
}

/// Public Transparency Explainer Page (`/about/recommendations`).
pub async fn about_recommendations_handler(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> impl IntoResponse {
    let status = recommendation_service::get_engine_status(&state)
        .await
        .unwrap_or_else(|_| RecommendationEngineStatusDto {
            pmi_gate_mode: "shadow".to_string(),
            pmi_effectively_active: false,
            eligible_readers_count: 0,
            eligible_readers_target: 100,
            qualified_edges_count: 0,
            qualified_edges_target: 200,
            catalog_coverage_ratio: 0.0,
            catalog_coverage_target: 0.15,
            is_statistically_ready: false,
            last_computed_at: None,
            embedded_works_count: 0,
            total_published_works_count: 0,
            embedding_model: state.config().embedding_model.clone(),
        });

    let coverage_pct = format!("{:.1}%", status.catalog_coverage_ratio * 100.0);

    AboutRecommendationsTemplate {
        current_username: session_auth.username(),
        current_user_role: session_auth.role_str(),
        current_theme: session_auth.theme().to_string(),
        status,
        coverage_pct,
    }
}

/// HTMX partial handler for "More Like This" tabs on `/works/:slug`.
pub async fn work_recommendations_partial(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<RecsPartialQuery>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return StatusCode::FORBIDDEN.into_response();
    }

    let mode = RecommendationMode::from_str_loose(query.mode.as_deref());
    let viewer_id = session_auth.user.as_ref().map(|u| u.id);

    let recs = match recommendation_service::get_similar_works(
        &state,
        work.id,
        mode,
        viewer_id,
        age_ctx.is_adult_verified,
        6,
        false,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => return render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    WorkRecommendationsPartialTemplate {
        work_slug: slug,
        rec_mode: mode.as_str().to_string(),
        rec_pmi_active: recs.pmi_active,
        is_logged_in: session_auth.user.is_some(),
        rec_items: recs.items,
    }
    .into_response()
}

/// HTMX handler for optional, cryptographically anonymous reader vibe voting.
pub async fn post_vibe_vote_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    session_auth: SessionAuth,
    Form(form): Form<VibeVoteForm>,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return StatusCode::UNAUTHORIZED.into_response(),
    };

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let req = SubmitVibeVoteRequest {
        moods: form.moods,
        pacing: form.pacing.filter(|s| !s.trim().is_empty()),
        focus: form.focus.filter(|s| !s.trim().is_empty()),
    };

    let (feedback_message, feedback_is_error) =
        match recommendation_service::submit_anonymous_vibe_vote(&state, work.id, user.id, req)
            .await
        {
            Ok(resp) => (Some(resp.message), false),
            Err(e) => (Some(e.to_string()), true),
        };

    let summary = recommendation_service::get_work_vibe_summary(&state, work.id, Some(user.id))
        .await
        .unwrap_or_default();

    VibeVoteBoxTemplate {
        work_slug: slug,
        is_logged_in: true,
        vibe_summary: summary,
        mood_choices: build_mood_choices(),
        pacing_choices: build_pacing_choices(),
        focus_choices: build_focus_choices(),
        vibe_feedback_message: feedback_message,
        vibe_feedback_is_error: feedback_is_error,
    }
    .into_response()
}

/// HTMX handler for "Not for me" dismissal; returns empty HTML to cleanly swap out the card.
pub async fn post_dismiss_recommendation_web(
    State(state): State<AppState>,
    Path(work_id): Path<Uuid>,
    session_auth: SessionAuth,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return StatusCode::UNAUTHORIZED.into_response(),
    };

    if let Err(e) = recommendation_service::dismiss_recommendation(&state, user.id, work_id).await {
        return render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    (StatusCode::OK, "").into_response()
}
