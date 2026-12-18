use crate::{
    extractors::SessionAuth,
    routes::web::{home::WorkViewItem, seo::canonical_base_url},
    services::{
        likes_service, reading_progress_service, report_service, user_service, work_service,
    },
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{Redirect, Response},
    Form,
};
use serde::Deserialize;
use shared::models::{
    AuthProvider, CreateUserReportRequest, LinkedIdentitySummary, ReadingHistoryItem,
    ReportCategory, ReportTarget, UserRole,
};
use uuid::Uuid;

#[derive(Debug, Deserialize, Default)]
pub struct ProfileQuery {
    pub report_submitted: Option<String>,
    pub report_error: Option<String>,
    pub linked: Option<String>,
    pub unlinked: Option<String>,
    pub email_changed: Option<String>,
    pub identity_error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SubmitReportWebForm {
    pub target_type: String,
    pub target_entity_id: Uuid,
    pub category: String,
    pub details: Option<String>,
    pub plagiarism_source_work_id: Option<String>,
    pub plagiarism_source_url: Option<String>,
    #[serde(rename = "cf-turnstile-response")]
    pub cf_turnstile_response: Option<String>,
}

pub struct UserReportViewItem {
    #[allow(dead_code)]
    pub id: Uuid,
    pub target_type: String,
    pub target_entity_id: Uuid,
    pub target_label: String,
    pub target_url: String,
    pub plagiarism_source_url: String,
    pub category_label: String,
    pub details: String,
    pub status: String,
    pub external_ticket_id: String,
    pub created_at: String,
}

#[derive(Template)]
#[template(path = "users/profile.html")]
pub struct ProfileTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub profile: ProfileViewItem,
    pub liked_works: Vec<WorkViewItem>,
    pub reading_history: Vec<ReadingHistoryItem>,
    pub stale_reminders: Vec<shared::models::recommendation::StaleReadingReminder>,
    pub user_reports: Vec<UserReportViewItem>,
    pub linked_identities: Vec<LinkedIdentitySummary>,
    pub has_password: bool,
    pub can_unlink_identity: bool,
    pub google_oauth_enabled: bool,
    pub apple_oauth_enabled: bool,
    pub success_message: String,
    pub error_message: String,
}

pub struct ProfileViewItem {
    #[allow(dead_code)]
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub email_verified: bool,
    pub role: String,
    pub country_code: String,
    pub is_age_verified: bool,
    pub adult_content_enabled: bool,
    pub likes_list_public: bool,
    pub reading_history_enabled: bool,
    pub reading_list_public: bool,
    pub reading_speed_wpm: i32,
    pub theme_preference: String,
    pub is_author: bool,
    pub bio: String,
    pub created_at: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateProfileForm {
    pub email: String,
    pub password: Option<String>,
    pub bio: Option<String>,
    pub adult_content_enabled: Option<String>,
    pub likes_list_public: Option<String>,
    pub reading_history_enabled: Option<String>,
    pub reading_list_public: Option<String>,
    pub reading_speed_wpm: Option<i32>,
    pub theme_preference: Option<String>,
}

#[derive(Template)]
#[template(path = "author/dashboard.html")]
pub struct AuthorDashboardTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub author_stats: AuthorStatsItem,
    pub works: Vec<AuthorWorkViewItem>,
}

pub struct AuthorStatsItem {
    pub works_count: usize,
    pub total_words: i32,
    pub chapters_count: i32,
    pub subscribers_count: i64,
}

pub struct AuthorWorkViewItem {
    pub id: Uuid,
    pub title: String,
    pub rating: String,
    pub rating_class: String,
    pub word_count: i32,
    pub chapter_count: i32,
    pub status: String,
    pub completion_status_label: String,
    pub completion_status_class: String,
}

#[derive(Template)]
#[template(path = "users/public_likes.html")]
pub struct PublicLikesTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub profile_username: String,
    pub liked_works: Vec<WorkViewItem>,
}

#[derive(Template)]
#[template(path = "users/public_reading_list.html")]
pub struct PublicReadingListTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub profile_username: String,
    pub reading_items: Vec<ReadingHistoryItem>,
}

fn extract_snapshot_target_label(snapshot: &str, target_type: ReportTarget) -> String {
    match target_type {
        ReportTarget::Work => snapshot
            .lines()
            .find_map(|l| l.strip_prefix("Title: "))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Reported Story".to_string()),
        ReportTarget::Chapter => {
            let work_title = snapshot
                .lines()
                .find_map(|l| l.strip_prefix("Work Title: "))
                .map(|s| s.trim());
            let ch_line = snapshot
                .lines()
                .find(|l| l.starts_with("Chapter "))
                .map(|s| s.trim());
            match (work_title, ch_line) {
                (Some(w), Some(c)) if !w.is_empty() => format!("{} — {}", w, c),
                (_, Some(c)) => c.to_string(),
                _ => "Reported Chapter".to_string(),
            }
        }
        ReportTarget::User => snapshot
            .lines()
            .find_map(|l| l.strip_prefix("Username: "))
            .map(|s| format!("@{}", s.trim()))
            .unwrap_or_else(|| "User Profile".to_string()),
        ReportTarget::Comment => snapshot
            .lines()
            .find_map(|l| l.strip_prefix("Author: "))
            .map(|s| format!("Comment by {}", s.trim()))
            .unwrap_or_else(|| "Comment".to_string()),
    }
}

/// Safely extracts the system-generated `Reported URL:` header only for Work/Chapter snapshots
/// and enforces a strict URL scheme allowlist to prevent stored XSS via bio/comment injection.
fn extract_safe_report_target_url(target_type: ReportTarget, content_snapshot: &str) -> String {
    if !matches!(target_type, ReportTarget::Work | ReportTarget::Chapter) {
        return String::new();
    }

    // Only inspect the structured header block preceding the first blank line
    let candidate = content_snapshot
        .lines()
        .take_while(|l| !l.trim().is_empty())
        .find_map(|l| l.strip_prefix("Reported URL: "))
        .map(str::trim)
        .unwrap_or("");

    let is_safe_url = !candidate.is_empty()
        && !candidate
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        && (candidate.starts_with("https://")
            || candidate.starts_with("http://")
            || (candidate.starts_with('/') && !candidate.starts_with("//")));

    if is_safe_url {
        candidate.to_string()
    } else {
        String::new()
    }
}

fn fetch_report_view_items(reports: Vec<shared::models::UserReport>) -> Vec<UserReportViewItem> {
    reports
        .into_iter()
        .map(|r| {
            let target_label = extract_snapshot_target_label(&r.content_snapshot, r.target_type);
            let target_url = extract_safe_report_target_url(r.target_type, &r.content_snapshot);
            UserReportViewItem {
                id: r.id,
                target_type: r.target_type.as_str().to_string(),
                target_entity_id: r.target_entity_id,
                target_label,
                target_url,
                plagiarism_source_url: r.plagiarism_source_url.unwrap_or_default(),
                category_label: r.category.display_label().to_string(),
                details: r.details.unwrap_or_default(),
                status: r.status.as_str().to_string(),
                external_ticket_id: r
                    .external_ticket_id
                    .unwrap_or_else(|| "Pending dispatch...".to_string()),
                created_at: r.created_at.format("%Y-%m-%d %H:%M").to_string(),
            }
        })
        .collect()
}

pub async fn profile_page(
    State(state): State<AppState>,
    Query(query): Query<ProfileQuery>,
    session_auth: SessionAuth,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let user_db = match crate::services::user_service::get_user_by_id(&state, user.id).await {
        Ok(u) => u,
        Err(_) => return Redirect::to("/login").into_response(),
    };

    let is_author = matches!(
        user_db.role,
        UserRole::Author | UserRole::Admin | UserRole::Moderator
    );
    let role_str = match user_db.role {
        UserRole::Reader => "reader",
        UserRole::Author => "author",
        UserRole::Moderator => "moderator",
        UserRole::Admin => "admin",
    };

    let liked_raw = likes_service::fetch_user_liked_works(&state, user_db.id)
        .await
        .unwrap_or_default();
    let mut liked_items = Vec::with_capacity(liked_raw.len());
    for w in liked_raw {
        if let Ok(meta) = work_service::fetch_work_full_metadata(&state, w).await {
            liked_items.push(WorkViewItem::from(meta));
        }
    }

    let reading_items = reading_progress_service::get_user_reading_history(&state, &user_db, None)
        .await
        .unwrap_or_default();

    let stale_reminders = crate::services::recommendation_service::get_stale_reading_reminders(
        &state,
        user_db.id,
        user_db.is_age_verified && user_db.adult_content_enabled,
        6,
    )
    .await
    .unwrap_or_default();

    let raw_reports = report_service::list_user_reports(&state, user_db.id)
        .await
        .unwrap_or_default();
    let user_reports = fetch_report_view_items(raw_reports);

    let success_message = if query.report_submitted.is_some() {
        "Your report has been submitted and forwarded to the moderation helpdesk.".to_string()
    } else if let Some(provider) = query.linked.as_deref() {
        format!("Connected your {} account successfully.", provider)
    } else if let Some(provider) = query.unlinked.as_deref() {
        format!("Disconnected your {} account.", provider)
    } else if query.email_changed.is_some() {
        "Your new email address has been verified and updated.".to_string()
    } else {
        String::new()
    };

    let error_message = query
        .report_error
        .or(query.identity_error)
        .unwrap_or_default();

    let (has_password, linked_identities) =
        user_service::get_linked_identity_summaries(&state, user_db.id)
            .await
            .unwrap_or((true, Vec::new()));
    let connected_oauth_count = linked_identities.iter().filter(|i| i.connected).count();
    let total_methods = connected_oauth_count + usize::from(has_password);
    let can_unlink_identity = total_methods > 1;
    let email_verified = user_db.is_email_verified();

    let template = ProfileTemplate {
        current_username: user_db.username.clone(),
        current_user_role: role_str.to_string(),
        current_theme,
        profile: ProfileViewItem {
            id: user_db.id,
            username: user_db.username,
            email: user_db.email.unwrap_or_default(),
            email_verified,
            role: role_str.to_string(),
            country_code: user_db.country_code,
            is_age_verified: user_db.is_age_verified,
            adult_content_enabled: user_db.adult_content_enabled,
            likes_list_public: user_db.likes_list_public,
            reading_history_enabled: user_db.reading_history_enabled,
            reading_list_public: user_db.reading_list_public,
            reading_speed_wpm: user_db.reading_speed_wpm,
            theme_preference: user_db.theme_preference.clone(),
            is_author,
            bio: user_db.bio.unwrap_or_default(),
            created_at: user_db.created_at.format("%B %d, %Y").to_string(),
        },
        liked_works: liked_items,
        reading_history: reading_items,
        stale_reminders,
        user_reports,
        linked_identities,
        has_password,
        can_unlink_identity,
        google_oauth_enabled: state.config().google_oauth_enabled(),
        apple_oauth_enabled: state.config().apple_oauth_enabled(),
        success_message,
        error_message,
    };

    template.into_response()
}

pub async fn profile_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    _req_headers: HeaderMap,
    Form(form): Form<UpdateProfileForm>,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let mut error_msg = String::new();
    let mut success_msg = String::new();
    let base_url = canonical_base_url(&state.config().base_url);

    let new_email = form.email.trim().to_string();
    let new_adult_enabled = form.adult_content_enabled.as_deref() == Some("true")
        || form.adult_content_enabled.as_deref() == Some("on");
    let new_likes_public = form.likes_list_public.as_deref() == Some("true")
        || form.likes_list_public.as_deref() == Some("on");
    let new_reading_history_enabled = form.reading_history_enabled.as_deref() == Some("true")
        || form.reading_history_enabled.as_deref() == Some("on");
    let new_reading_list_public = form.reading_list_public.as_deref() == Some("true")
        || form.reading_list_public.as_deref() == Some("on");
    let new_reading_speed = form.reading_speed_wpm.unwrap_or(200).clamp(50, 1000);
    let new_bio = form.bio.map(|b| b.trim().to_string()).unwrap_or_default();
    let new_theme = form.theme_preference.as_deref().and_then(|t| {
        let trimmed = t.trim().to_lowercase();
        if trimmed == "auto" || trimmed == "dark" || trimmed == "light" {
            Some(trimmed)
        } else {
            None
        }
    });

    let new_password = form.password.filter(|p| !p.is_empty());

    let user_db = match user_service::update_user_profile(
        &state,
        user.id,
        user_service::UpdateUserParams {
            email: Some(new_email),
            bio: Some(new_bio),
            avatar_url: None,
            adult_content_enabled: Some(new_adult_enabled),
            likes_list_public: Some(new_likes_public),
            reading_history_enabled: Some(new_reading_history_enabled),
            reading_list_public: Some(new_reading_list_public),
            reading_speed_wpm: Some(new_reading_speed),
            theme_preference: new_theme,
            new_password,
            base_url: Some(base_url),
        },
    )
    .await
    {
        Ok(outcome) => {
            success_msg = if let Some(pending_email) = outcome.email_change_pending {
                format!(
                    "Profile updated! Check {} to confirm your new email address before it takes effect.",
                    pending_email
                )
            } else {
                "Profile updated successfully!".to_string()
            };
            outcome.user
        }
        Err(e) => {
            error_msg = e.user_message();
            user_service::get_user_by_id(&state, user.id)
                .await
                .unwrap_or(user.clone())
        }
    };

    let is_author = matches!(
        user_db.role,
        UserRole::Author | UserRole::Admin | UserRole::Moderator
    );
    let role_str = match user_db.role {
        UserRole::Reader => "reader",
        UserRole::Author => "author",
        UserRole::Moderator => "moderator",
        UserRole::Admin => "admin",
    };

    let liked_raw = likes_service::fetch_user_liked_works(&state, user_db.id)
        .await
        .unwrap_or_default();
    let mut liked_items = Vec::with_capacity(liked_raw.len());
    for w in liked_raw {
        if let Ok(meta) = work_service::fetch_work_full_metadata(&state, w).await {
            liked_items.push(WorkViewItem::from(meta));
        }
    }

    let reading_items = reading_progress_service::get_user_reading_history(&state, &user_db, None)
        .await
        .unwrap_or_default();

    let stale_reminders = crate::services::recommendation_service::get_stale_reading_reminders(
        &state,
        user_db.id,
        user_db.is_age_verified && user_db.adult_content_enabled,
        6,
    )
    .await
    .unwrap_or_default();

    let raw_reports = report_service::list_user_reports(&state, user_db.id)
        .await
        .unwrap_or_default();
    let user_reports = fetch_report_view_items(raw_reports);

    let (has_password, linked_identities) =
        user_service::get_linked_identity_summaries(&state, user_db.id)
            .await
            .unwrap_or((true, Vec::new()));
    let connected_oauth_count = linked_identities.iter().filter(|i| i.connected).count();
    let total_methods = connected_oauth_count + usize::from(has_password);
    let can_unlink_identity = total_methods > 1;
    let email_verified = user_db.is_email_verified();

    let template = ProfileTemplate {
        current_username: user_db.username.clone(),
        current_user_role: role_str.to_string(),
        current_theme: user_db.theme_preference.clone(),
        profile: ProfileViewItem {
            id: user_db.id,
            username: user_db.username,
            email: user_db.email.unwrap_or_default(),
            email_verified,
            role: role_str.to_string(),
            country_code: user_db.country_code,
            is_age_verified: user_db.is_age_verified,
            adult_content_enabled: user_db.adult_content_enabled,
            likes_list_public: user_db.likes_list_public,
            reading_history_enabled: user_db.reading_history_enabled,
            reading_list_public: user_db.reading_list_public,
            reading_speed_wpm: user_db.reading_speed_wpm,
            theme_preference: user_db.theme_preference.clone(),
            is_author,
            bio: user_db.bio.unwrap_or_default(),
            created_at: user_db.created_at.format("%B %d, %Y").to_string(),
        },
        liked_works: liked_items,
        reading_history: reading_items,
        stale_reminders,
        user_reports,
        linked_identities,
        has_password,
        can_unlink_identity,
        google_oauth_enabled: state.config().google_oauth_enabled(),
        apple_oauth_enabled: state.config().apple_oauth_enabled(),
        success_message: success_msg,
        error_message: error_msg,
    };

    let theme_cookie_val = format!(
        "ff2k_theme={}; Path=/; SameSite=Lax; Max-Age={}",
        user_db.theme_preference, 31536000
    );
    let mut headers = axum::http::HeaderMap::new();
    if let Ok(cookie_hdr) = theme_cookie_val.parse() {
        headers.insert(axum::http::header::SET_COOKIE, cookie_hdr);
    }

    (headers, template).into_response()
}

pub async fn unlink_identity_web(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(provider_str): Path<String>,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let provider = match provider_str.to_lowercase().as_str() {
        "google" => AuthProvider::Google,
        "apple" => AuthProvider::Apple,
        _ => {
            return Redirect::to("/profile?tab=settings&identity_error=Unsupported+provider")
                .into_response();
        }
    };

    match user_service::unlink_oauth_identity(&state, user.id, provider).await {
        Ok(()) => Redirect::to(&format!(
            "/profile?tab=settings&unlinked={}",
            provider.as_str()
        ))
        .into_response(),
        Err(e) => Redirect::to(&format!(
            "/profile?tab=settings&identity_error={}",
            urlencoding::encode(&e.user_message())
        ))
        .into_response(),
    }
}

pub async fn become_author(State(state): State<AppState>, session_auth: SessionAuth) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    if let Err(e) = crate::services::user_service::promote_reader_to_author(&state, user.id).await {
        tracing::warn!(user_id = %user.id, "Failed to promote reader to author: {:?}", e);
    }

    Redirect::to("/author/dashboard").into_response()
}

pub async fn author_dashboard(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> Response {
    let current_theme = session_auth.theme().to_string();
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let dashboard_data =
        match crate::services::user_service::get_author_dashboard_data(&state, user.id).await {
            Ok(d) => d,
            Err(_) => return Redirect::to("/profile").into_response(),
        };

    let work_items = dashboard_data
        .works
        .into_iter()
        .map(|w| {
            let status_str = match w.status {
                shared::models::WorkStatus::Draft => "draft",
                shared::models::WorkStatus::Published => "published",
                shared::models::WorkStatus::HeldForReview => "held for review",
                shared::models::WorkStatus::Archived => "archived",
            };
            AuthorWorkViewItem {
                id: w.id,
                title: w.title,
                rating: w.rating.display_name().to_string(),
                rating_class: w.rating.css_class().to_string(),
                word_count: w.word_count,
                chapter_count: w.chapter_count,
                status: status_str.to_string(),
                completion_status_label: w.completion_status.label().to_string(),
                completion_status_class: w.completion_status.badge_class().to_string(),
            }
        })
        .collect();

    let current_user_role = user.role.as_str().to_string();
    let template = AuthorDashboardTemplate {
        current_username: user.username.clone(),
        current_user_role,
        current_theme,
        author_stats: AuthorStatsItem {
            works_count: dashboard_data.works_count,
            total_words: dashboard_data.total_words,
            chapters_count: dashboard_data.total_chapters,
            subscribers_count: dashboard_data.subscribers_count,
        },
        works: work_items,
    };

    template.into_response()
}

pub async fn public_likes_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(username): Path<String>,
) -> Response {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let current_theme = session_auth.theme().to_string();

    let target_user =
        match crate::services::user_service::get_user_by_username(&state, &username).await {
            Ok(u) => u,
            Err(_) => return Redirect::to("/").into_response(),
        };

    let is_owner = session_auth.user.as_ref().map(|u| u.id) == Some(target_user.id);
    if !target_user.likes_list_public && !is_owner {
        return Redirect::to("/").into_response();
    }

    let liked_raw = likes_service::fetch_user_liked_works(&state, target_user.id)
        .await
        .unwrap_or_default();
    let mut liked_items = Vec::with_capacity(liked_raw.len());
    for w in liked_raw {
        if let Ok(meta) = work_service::fetch_work_full_metadata(&state, w).await {
            liked_items.push(WorkViewItem::from(meta));
        }
    }

    let template = PublicLikesTemplate {
        current_username,
        current_user_role,
        current_theme,
        profile_username: target_user.username,
        liked_works: liked_items,
    };

    template.into_response()
}

pub async fn public_reading_list_page(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Path(username): Path<String>,
) -> Response {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let current_theme = session_auth.theme().to_string();

    let target_user =
        match crate::services::user_service::get_user_by_username(&state, &username).await {
            Ok(u) => u,
            Err(_) => return Redirect::to("/").into_response(),
        };

    let is_owner = session_auth.user.as_ref().map(|u| u.id) == Some(target_user.id);
    if !target_user.reading_list_public && !is_owner {
        return Redirect::to("/").into_response();
    }

    let reading_items =
        reading_progress_service::get_user_reading_history(&state, &target_user, None)
            .await
            .unwrap_or_default();

    let template = PublicReadingListTemplate {
        current_username,
        current_user_role,
        current_theme,
        profile_username: target_user.username,
        reading_items,
    };

    template.into_response()
}

pub async fn clear_reading_history_web(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let _ = reading_progress_service::clear_user_reading_history(&state, user.id).await;
    Redirect::to("/profile").into_response()
}

pub async fn submit_report_web(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Form(form): Form<SubmitReportWebForm>,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let target_type: ReportTarget = match form.target_type.parse() {
        Ok(t) => t,
        Err(_) => {
            return Redirect::to("/profile?tab=reports&report_error=Invalid+report+target")
                .into_response()
        }
    };

    let category: ReportCategory = match form.category.parse() {
        Ok(c) => c,
        Err(_) => {
            return Redirect::to("/profile?tab=reports&report_error=Invalid+report+category")
                .into_response()
        }
    };

    let plagiarism_source_work_id = form
        .plagiarism_source_work_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| Uuid::parse_str(s).ok());

    let plagiarism_source_url = form
        .plagiarism_source_url
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    match report_service::create_user_report(
        &state,
        user,
        CreateUserReportRequest {
            target_type,
            target_entity_id: form.target_entity_id,
            category,
            details: form.details,
            plagiarism_source_work_id,
            plagiarism_source_url,
            cf_turnstile_response: form.cf_turnstile_response,
        },
    )
    .await
    {
        Ok(_) => Redirect::to("/profile?tab=reports&report_submitted=1").into_response(),
        Err(e) => {
            let user_msg = e.user_message();
            let msg = urlencoding::encode(&user_msg);
            Redirect::to(&format!("/profile?tab=reports&report_error={}", msg)).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_safe_report_target_url_blocks_bio_xss() {
        // User profile bio containing a spoofed Reported URL with javascript: URI must be rejected
        let user_snapshot =
            "Username: attacker\nBio:\nReported URL: javascript:alert(document.domain)";
        assert_eq!(
            extract_safe_report_target_url(ReportTarget::User, user_snapshot),
            ""
        );

        // Comment body containing javascript: URI must be rejected
        let comment_snapshot = "Comment by attacker:\nReported URL: javascript:alert(1)";
        assert_eq!(
            extract_safe_report_target_url(ReportTarget::Comment, comment_snapshot),
            ""
        );

        // Work snapshot with valid relative URL succeeds
        let work_snapshot = "Work Title: Test\nReported URL: /works/test-story\n\nSummary body";
        assert_eq!(
            extract_safe_report_target_url(ReportTarget::Work, work_snapshot),
            "/works/test-story"
        );

        // Protocol-relative or javascript: URLs in work snapshots are also rejected
        let bad_work = "Work Title: Test\nReported URL: //evil.com/phish";
        assert_eq!(
            extract_safe_report_target_url(ReportTarget::Work, bad_work),
            ""
        );
        let js_work = "Work Title: Test\nReported URL: javascript:alert(1)";
        assert_eq!(
            extract_safe_report_target_url(ReportTarget::Work, js_work),
            ""
        );
    }
}
