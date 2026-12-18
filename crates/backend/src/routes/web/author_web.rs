use crate::{
    error::render_html_error,
    extractors::SessionAuth,
    services::work_service::{self, WorkFullMetadata},
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{Redirect, Response},
};
use serde::Deserialize;
use shared::models::{
    Chapter, CompletionStatus, ContentRating, CreateChapterRequest, CreateWorkRequest,
    UpdateChapterRequest, UpdateWorkRequest, UserRole, WorkStatus,
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct FandomOption {
    pub id: Uuid,
    pub name: String,
    pub selected: bool,
}

#[derive(Debug, Clone)]
pub struct GlobalTagOption {
    pub id: Uuid,
    pub name: String,
    pub tag_type: String,
    pub selected: bool,
}

#[derive(Debug, Clone)]
pub struct MoodOption {
    pub key: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    pub selected: bool,
}

#[derive(Template)]
#[template(path = "author/works_form.html")]
pub struct WorkFormTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub is_editing: bool,
    #[allow(dead_code)]
    pub work_id: Option<Uuid>,
    pub title: String,
    pub summary: String,
    pub authors_note: String,
    pub rating: String,
    pub completion_status: String,
    pub status: String,
    pub language: String,
    pub fandoms: Vec<FandomOption>,
    pub global_tags: Vec<GlobalTagOption>,
    pub character_tags: String,
    pub relation_tags: String,
    pub mood_options: Vec<MoodOption>,
    pub author_pacing: String,
    pub author_focus: String,
    pub error_message: Option<String>,
}

#[derive(Template)]
#[template(path = "author/chapters_list.html")]
pub struct ChaptersListTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub work: WorkFullMetadata,
    pub chapters: Vec<Chapter>,
}

#[derive(Template)]
#[template(path = "author/chapter_editor.html")]
pub struct ChapterEditorTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub is_editing: bool,
    pub work_id: Uuid,
    pub work_title: String,
    #[allow(dead_code)]
    pub work_slug: String,
    pub sequence_number: Option<i32>,
    pub title: String,
    pub content_html: String,
    pub authors_note_before: String,
    pub authors_note_after: String,
    pub is_published: bool,
    pub error_message: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum OneOrMany<T> {
    Many(Vec<T>),
    One(T),
}

fn deserialize_one_or_many<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(match Option::<OneOrMany<T>>::deserialize(deserializer)? {
        Some(OneOrMany::Many(vec)) => vec,
        Some(OneOrMany::One(val)) => vec![val],
        None => Vec::new(),
    })
}

#[derive(Debug, Deserialize)]
pub struct WorkFormPayload {
    pub title: String,
    pub summary: String,
    pub authors_note: Option<String>,
    pub rating: String,
    pub completion_status: Option<String>,
    pub status: Option<String>,
    pub language: Option<String>,
    #[serde(default, deserialize_with = "deserialize_one_or_many")]
    pub fandom_ids: Vec<Uuid>,
    #[serde(default, deserialize_with = "deserialize_one_or_many")]
    pub global_tag_ids: Vec<Uuid>,
    pub character_tags: Option<String>,
    pub relation_tags: Option<String>,
    #[serde(default, deserialize_with = "deserialize_one_or_many")]
    pub author_moods: Vec<String>,
    pub author_pacing: Option<String>,
    pub author_focus: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ChapterFormPayload {
    pub title: String,
    pub content: String,
    pub authors_note_before: Option<String>,
    pub authors_note_after: Option<String>,
    pub action: Option<String>, // "draft" or "publish"
}

fn build_mood_options(selected: &[String]) -> Vec<MoodOption> {
    shared::models::recommendation::CURATED_MOODS
        .iter()
        .map(|(k, l, i)| MoodOption {
            key: k,
            label: l,
            icon: i,
            selected: selected.iter().any(|s| s == k),
        })
        .collect()
}

// Helpers
async fn load_fandom_options(state: &AppState, selected_ids: &[Uuid]) -> Vec<FandomOption> {
    let fandoms = crate::services::tag_service::list_all_fandoms(state)
        .await
        .unwrap_or_default();

    fandoms
        .into_iter()
        .map(|f| FandomOption {
            id: f.id,
            name: f.name,
            selected: selected_ids.contains(&f.id),
        })
        .collect()
}

async fn load_global_tag_options(state: &AppState, selected_ids: &[Uuid]) -> Vec<GlobalTagOption> {
    let tags = crate::services::tag_service::list_all_global_tags(state)
        .await
        .unwrap_or_default();

    tags.into_iter()
        .map(|gt| GlobalTagOption {
            id: gt.id,
            name: gt.name,
            tag_type: match gt.tag_type {
                shared::models::GlobalTagType::Category => "Category".to_string(),
                shared::models::GlobalTagType::Warning => "Warning".to_string(),
                shared::models::GlobalTagType::Flavor => "Flavor".to_string(),
            },
            selected: selected_ids.contains(&gt.id),
        })
        .collect()
}

fn parse_rating(s: &str) -> ContentRating {
    match s.to_lowercase().as_str() {
        "teen" => ContentRating::Teen,
        "mature" => ContentRating::Mature,
        "explicit" => ContentRating::Explicit,
        _ => ContentRating::General,
    }
}

fn parse_completion_status(s: &str) -> CompletionStatus {
    match s.to_lowercase().as_str() {
        "complete" => CompletionStatus::Complete,
        "abandoned" => CompletionStatus::Abandoned,
        _ => CompletionStatus::InProgress,
    }
}

fn parse_tags_string(s: Option<&str>) -> Vec<String> {
    s.unwrap_or_default()
        .split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

// Work Routes
pub async fn new_work_page(State(state): State<AppState>, session_auth: SessionAuth) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    if user.role == UserRole::Reader {
        return Redirect::to("/profile").into_response();
    }

    let fandoms = load_fandom_options(&state, &[]).await;
    let global_tags = load_global_tag_options(&state, &[]).await;

    let current_user_role = user.role.as_str().to_string();
    let template = WorkFormTemplate {
        current_username: user.username.clone(),
        current_user_role,
        current_theme,
        is_editing: false,
        work_id: None,
        title: String::new(),
        summary: String::new(),
        authors_note: String::new(),
        rating: "general".to_string(),
        completion_status: "in_progress".to_string(),
        status: "draft".to_string(),
        language: "en".to_string(),
        fandoms,
        global_tags,
        character_tags: String::new(),
        relation_tags: String::new(),
        mood_options: build_mood_options(&[]),
        author_pacing: String::new(),
        author_focus: String::new(),
        error_message: None,
    };

    template.into_response()
}

pub async fn new_work_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    axum::Form(form): axum::Form<WorkFormPayload>,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    if user.role == UserRole::Reader {
        return Redirect::to("/profile").into_response();
    }

    let character_tags = parse_tags_string(form.character_tags.as_deref());
    let relation_tags = parse_tags_string(form.relation_tags.as_deref());

    let req = CreateWorkRequest {
        title: form.title.clone(),
        summary: form.summary.clone(),
        authors_note: form.authors_note.clone(),
        rating: parse_rating(&form.rating),
        completion_status: form
            .completion_status
            .as_deref()
            .map(parse_completion_status),
        language: form.language.clone(),
        fandom_ids: form.fandom_ids.clone(),
        global_tag_ids: Some(form.global_tag_ids.clone()),
        character_tags: if character_tags.is_empty() {
            None
        } else {
            Some(character_tags)
        },
        relation_tags: if relation_tags.is_empty() {
            None
        } else {
            Some(relation_tags)
        },
    };

    match work_service::create_work(&state, user, req).await {
        Ok(work) => {
            let _ = crate::services::recommendation_service::update_author_taste_profile(
                &state,
                work.id,
                form.author_moods,
                form.author_pacing,
                form.author_focus,
            )
            .await;
            Redirect::to(&format!("/author/works/{}/chapters/new", work.id)).into_response()
        }
        Err(e) => {
            let fandoms = load_fandom_options(&state, &form.fandom_ids).await;
            let global_tags = load_global_tag_options(&state, &form.global_tag_ids).await;
            let current_user_role = user.role.as_str().to_string();
            let template = WorkFormTemplate {
                current_username: user.username.clone(),
                current_user_role,
                current_theme,
                is_editing: false,
                work_id: None,
                title: form.title,
                summary: form.summary,
                authors_note: form.authors_note.unwrap_or_default(),
                rating: form.rating,
                completion_status: form
                    .completion_status
                    .unwrap_or_else(|| "in_progress".to_string()),
                status: form.status.unwrap_or_else(|| "draft".to_string()),
                language: form.language.unwrap_or_else(|| "en".to_string()),
                fandoms,
                global_tags,
                character_tags: form.character_tags.unwrap_or_default(),
                relation_tags: form.relation_tags.unwrap_or_default(),
                mood_options: build_mood_options(&form.author_moods),
                author_pacing: form.author_pacing.unwrap_or_default(),
                author_focus: form.author_focus.unwrap_or_default(),
                error_message: Some(e.to_string()),
            };
            template.into_response()
        }
    }
}

pub async fn edit_work_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let work = match work_service::fetch_work_by_id(&state, work_id).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    if let Err(e) = work_service::check_work_authorization(&state, work_id, user.id, false).await {
        return render_html_error(StatusCode::FORBIDDEN, e.to_string());
    }

    let meta = match work_service::fetch_work_full_metadata(&state, work.clone()).await {
        Ok(m) => m,
        Err(e) => return render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let (selected_fandom_ids, selected_global_tag_ids) =
        work_service::fetch_work_tag_ids(&state, work_id)
            .await
            .unwrap_or_default();

    let fandoms = load_fandom_options(&state, &selected_fandom_ids).await;
    let global_tags = load_global_tag_options(&state, &selected_global_tag_ids).await;
    let vibe =
        crate::services::recommendation_service::get_work_vibe_summary(&state, work.id, None)
            .await
            .unwrap_or_default();

    let current_user_role = user.role.as_str().to_string();
    let template = WorkFormTemplate {
        current_username: user.username.clone(),
        current_user_role,
        current_theme,
        is_editing: true,
        work_id: Some(work.id),
        title: work.title,
        summary: work.summary,
        authors_note: work.authors_note.unwrap_or_default(),
        rating: work.rating.css_class().to_string(),
        completion_status: match work.completion_status {
            CompletionStatus::InProgress => "in_progress".to_string(),
            CompletionStatus::Complete => "complete".to_string(),
            CompletionStatus::Abandoned => "abandoned".to_string(),
        },
        status: match work.status {
            WorkStatus::Draft => "draft".to_string(),
            WorkStatus::Published => "published".to_string(),
            WorkStatus::HeldForReview => "held_for_review".to_string(),
            WorkStatus::Archived => "archived".to_string(),
        },
        language: work.language,
        fandoms,
        global_tags,
        character_tags: meta.characters.join(", "),
        relation_tags: meta.relationships.join(", "),
        mood_options: build_mood_options(&vibe.author_moods),
        author_pacing: vibe.author_pacing.unwrap_or_default(),
        author_focus: vibe.author_focus.unwrap_or_default(),
        error_message: None,
    };

    template.into_response()
}

pub async fn edit_work_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
    axum::Form(form): axum::Form<WorkFormPayload>,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let character_tags = parse_tags_string(form.character_tags.as_deref());
    let relation_tags = parse_tags_string(form.relation_tags.as_deref());

    let req = UpdateWorkRequest {
        title: form.title.clone(),
        summary: form.summary.clone(),
        authors_note: form.authors_note.clone(),
        rating: parse_rating(&form.rating),
        completion_status: parse_completion_status(
            form.completion_status.as_deref().unwrap_or("in_progress"),
        ),
        status: form.status.as_deref().map(|s| match s {
            "published" => WorkStatus::Published,
            "archived" => WorkStatus::Archived,
            _ => WorkStatus::Draft,
        }),
        language: form.language.clone(),
        fandom_ids: form.fandom_ids.clone(),
        global_tag_ids: Some(form.global_tag_ids.clone()),
        character_tags: if character_tags.is_empty() {
            None
        } else {
            Some(character_tags)
        },
        relation_tags: if relation_tags.is_empty() {
            None
        } else {
            Some(relation_tags)
        },
    };

    match work_service::update_work(&state, user, work_id, req).await {
        Ok(_) => {
            let _ = crate::services::recommendation_service::update_author_taste_profile(
                &state,
                work_id,
                form.author_moods,
                form.author_pacing,
                form.author_focus,
            )
            .await;
            Redirect::to("/author/dashboard").into_response()
        }
        Err(e) => {
            let fandoms = load_fandom_options(&state, &form.fandom_ids).await;
            let global_tags = load_global_tag_options(&state, &form.global_tag_ids).await;
            let current_user_role = user.role.as_str().to_string();
            let template = WorkFormTemplate {
                current_username: user.username.clone(),
                current_user_role,
                current_theme,
                is_editing: true,
                work_id: Some(work_id),
                title: form.title,
                summary: form.summary,
                authors_note: form.authors_note.unwrap_or_default(),
                rating: form.rating,
                completion_status: form
                    .completion_status
                    .unwrap_or_else(|| "in_progress".to_string()),
                status: form.status.unwrap_or_else(|| "draft".to_string()),
                language: form.language.unwrap_or_else(|| "en".to_string()),
                fandoms,
                global_tags,
                character_tags: form.character_tags.unwrap_or_default(),
                relation_tags: form.relation_tags.unwrap_or_default(),
                mood_options: build_mood_options(&form.author_moods),
                author_pacing: form.author_pacing.unwrap_or_default(),
                author_focus: form.author_focus.unwrap_or_default(),
                error_message: Some(e.to_string()),
            };
            template.into_response()
        }
    }
}

pub async fn delete_work_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    if let Err(e) = work_service::delete_work(&state, user, work_id).await {
        return render_html_error(e.status_code(), e.user_message());
    }

    Redirect::to("/author/dashboard").into_response()
}

// Chapter Routes
pub async fn chapters_list_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let work = match work_service::fetch_work_by_id(&state, work_id).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    if let Err(e) = work_service::check_work_authorization(&state, work_id, user.id, false).await {
        return render_html_error(StatusCode::FORBIDDEN, e.to_string());
    }

    let meta = match work_service::fetch_work_full_metadata(&state, work).await {
        Ok(m) => m,
        Err(e) => return render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let chapters = work_service::fetch_work_author_chapters(&state, work_id)
        .await
        .unwrap_or_default();

    let current_user_role = user.role.as_str().to_string();
    let template = ChaptersListTemplate {
        current_username: user.username.clone(),
        current_user_role,
        current_theme,
        work: meta,
        chapters,
    };

    template.into_response()
}

pub async fn new_chapter_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    if let Err(e) = work_service::check_work_authorization(&state, work_id, user.id, false).await {
        return render_html_error(StatusCode::FORBIDDEN, e.to_string());
    }

    let work = match work_service::fetch_work_by_id(&state, work_id).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let current_user_role = user.role.as_str().to_string();
    let template = ChapterEditorTemplate {
        current_username: user.username.clone(),
        current_user_role,
        current_theme,
        is_editing: false,
        work_id,
        work_title: work.title,
        work_slug: work.slug,
        sequence_number: None,
        title: String::new(),
        content_html: String::new(),
        authors_note_before: String::new(),
        authors_note_after: String::new(),
        is_published: true,
        error_message: None,
    };

    template.into_response()
}

pub async fn new_chapter_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(work_id): Path<Uuid>,
    axum::Form(form): axum::Form<ChapterFormPayload>,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let publish = form.action.as_deref() != Some("draft");

    let req = CreateChapterRequest {
        title: form.title.clone(),
        content: form.content.clone(),
        authors_note_before: form.authors_note_before.clone(),
        authors_note_after: form.authors_note_after.clone(),
        publish: Some(publish),
    };

    match work_service::create_chapter(&state, user, work_id, req).await {
        Ok(_) => Redirect::to(&format!("/author/works/{}/chapters", work_id)).into_response(),
        Err(e) => {
            if matches!(
                e,
                shared::AppError::Forbidden(_)
                    | shared::AppError::NotFound(_)
                    | shared::AppError::Unauthorized(_)
            ) {
                return render_html_error(e.status_code(), e.user_message());
            }
            let work = match work_service::fetch_work_by_id(&state, work_id).await {
                Ok(w) => w,
                Err(fetch_err) => {
                    return render_html_error(fetch_err.status_code(), fetch_err.user_message());
                }
            };
            let current_user_role = user.role.as_str().to_string();
            let template = ChapterEditorTemplate {
                current_username: user.username.clone(),
                current_user_role,
                current_theme,
                is_editing: false,
                work_id,
                work_title: work.title,
                work_slug: work.slug,
                sequence_number: None,
                title: form.title,
                content_html: form.content,
                authors_note_before: form.authors_note_before.unwrap_or_default(),
                authors_note_after: form.authors_note_after.unwrap_or_default(),
                is_published: publish,
                error_message: Some(e.to_string()),
            };
            template.into_response()
        }
    }
}

pub async fn edit_chapter_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path((work_id, seq)): Path<(Uuid, i32)>,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let work = match work_service::fetch_work_by_id(&state, work_id).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    if let Err(e) = work_service::check_work_authorization(&state, work_id, user.id, false).await {
        return render_html_error(StatusCode::FORBIDDEN, e.to_string());
    }

    let chapter = match work_service::get_author_chapter_details(&state, work_id, seq).await {
        Ok(c) => c,
        Err(e) => return render_html_error(e.status_code(), e.user_message()),
    };

    let is_published = chapter.published_at.is_some();

    let current_user_role = user.role.as_str().to_string();
    let template = ChapterEditorTemplate {
        current_username: user.username.clone(),
        current_user_role,
        current_theme,
        is_editing: true,
        work_id,
        work_title: work.title,
        work_slug: work.slug,
        sequence_number: Some(seq),
        title: chapter.title,
        content_html: chapter.content_html,
        authors_note_before: chapter.authors_note_before.unwrap_or_default(),
        authors_note_after: chapter.authors_note_after.unwrap_or_default(),
        is_published,
        error_message: None,
    };

    template.into_response()
}

pub async fn edit_chapter_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path((work_id, seq)): Path<(Uuid, i32)>,
    axum::Form(form): axum::Form<ChapterFormPayload>,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let publish = form.action.as_deref() != Some("draft");

    let req = UpdateChapterRequest {
        title: form.title.clone(),
        content: form.content.clone(),
        authors_note_before: form.authors_note_before.clone(),
        authors_note_after: form.authors_note_after.clone(),
        publish: Some(publish),
    };

    match work_service::update_chapter(&state, user, work_id, seq, req).await {
        Ok(_) => Redirect::to(&format!("/author/works/{}/chapters", work_id)).into_response(),
        Err(e) => {
            if matches!(
                e,
                shared::AppError::Forbidden(_)
                    | shared::AppError::NotFound(_)
                    | shared::AppError::Unauthorized(_)
            ) {
                return render_html_error(e.status_code(), e.user_message());
            }
            let work = match work_service::fetch_work_by_id(&state, work_id).await {
                Ok(w) => w,
                Err(fetch_err) => {
                    return render_html_error(fetch_err.status_code(), fetch_err.user_message());
                }
            };
            let current_user_role = user.role.as_str().to_string();
            let template = ChapterEditorTemplate {
                current_username: user.username.clone(),
                current_user_role,
                current_theme,
                is_editing: true,
                work_id,
                work_title: work.title,
                work_slug: work.slug,
                sequence_number: Some(seq),
                title: form.title,
                content_html: form.content,
                authors_note_before: form.authors_note_before.unwrap_or_default(),
                authors_note_after: form.authors_note_after.unwrap_or_default(),
                is_published: publish,
                error_message: Some(e.to_string()),
            };
            template.into_response()
        }
    }
}

pub async fn delete_chapter_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path((work_id, seq)): Path<(Uuid, i32)>,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    if let Err(e) = work_service::delete_chapter(&state, user, work_id, seq).await {
        return render_html_error(e.status_code(), e.user_message());
    }

    Redirect::to(&format!("/author/works/{}/chapters", work_id)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_work_form_payload() {
        // Single string for array field (like single checkbox form submission)
        let single_json = r#"{
            "title": "Story Title",
            "summary": "Summary text",
            "rating": "general",
            "fandom_ids": "11111111-1111-1111-1111-111111111111"
        }"#;
        let parsed: WorkFormPayload = serde_json::from_str(single_json).unwrap();
        assert_eq!(parsed.title, "Story Title");
        assert_eq!(parsed.fandom_ids.len(), 1);
        assert_eq!(parsed.global_tag_ids.len(), 0);

        // Multiple items array
        let multi_json = r#"{
            "title": "Story Title",
            "summary": "Summary",
            "rating": "general",
            "fandom_ids": [
                "11111111-1111-1111-1111-111111111111",
                "22222222-2222-2222-2222-222222222222"
            ],
            "global_tag_ids": [
                "33333333-3333-3333-3333-333333333333"
            ]
        }"#;
        let multi_parsed: WorkFormPayload = serde_json::from_str(multi_json).unwrap();
        assert_eq!(multi_parsed.fandom_ids.len(), 2);
        assert_eq!(multi_parsed.global_tag_ids.len(), 1);

        // Omitted / empty
        let empty_json = r#"{
            "title": "Story Title",
            "summary": "Summary",
            "rating": "general"
        }"#;
        let empty_parsed: WorkFormPayload = serde_json::from_str(empty_json).unwrap();
        assert_eq!(empty_parsed.fandom_ids.len(), 0);
        assert_eq!(empty_parsed.global_tag_ids.len(), 0);
    }
}
