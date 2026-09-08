use crate::{
    extractors::SessionAuth,
    routes::web::home::WorkViewItem,
    services::{likes_service, reading_progress_service, work_service},
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, State},
    response::{Redirect, Response},
    Form,
};
use serde::Deserialize;
use shared::{
    crypto::{hash_identity_peppered, hash_password},
    models::{ReadingHistoryItem, User, UserRole, Work},
};
use uuid::Uuid;

#[derive(Template)]
#[template(path = "users/profile.html")]
pub struct ProfileTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub profile: ProfileViewItem,
    pub liked_works: Vec<WorkViewItem>,
    pub reading_history: Vec<ReadingHistoryItem>,
    pub success_message: String,
    pub error_message: String,
}

pub struct ProfileViewItem {
    #[allow(dead_code)]
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub role: String,
    pub country_code: String,
    pub is_age_verified: bool,
    pub adult_content_enabled: bool,
    pub likes_list_public: bool,
    pub reading_history_enabled: bool,
    pub reading_list_public: bool,
    pub reading_speed_wpm: i32,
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
}

#[derive(Template)]
#[template(path = "author/dashboard.html")]
pub struct AuthorDashboardTemplate {
    pub current_username: String,
    pub current_user_role: String,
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
#[template(path = "moderator/dashboard.html")]
pub struct ModeratorDashboardTemplate {
    pub current_username: String,
    pub current_user_role: String,
}

#[derive(Template)]
#[template(path = "admin/dashboard.html")]
pub struct AdminDashboardTemplate {
    pub current_username: String,
    pub current_user_role: String,
}

#[derive(Template)]
#[template(path = "users/public_likes.html")]
pub struct PublicLikesTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub profile_username: String,
    pub liked_works: Vec<WorkViewItem>,
}

#[derive(Template)]
#[template(path = "users/public_reading_list.html")]
pub struct PublicReadingListTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub profile_username: String,
    pub reading_items: Vec<ReadingHistoryItem>,
}

pub async fn profile_page(State(state): State<AppState>, session_auth: SessionAuth) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
    };

    let user_db: User = match sqlx::query_as::<_, User>(
        "SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, created_at, updated_at FROM users WHERE id = $1"
    )
    .bind(user.id)
    .fetch_one(state.db())
    .await {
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
            liked_items.push(WorkViewItem {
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

    let reading_items = reading_progress_service::get_user_reading_history(&state, &user_db, None)
        .await
        .unwrap_or_default();

    let template = ProfileTemplate {
        current_username: user_db.username.clone(),
        current_user_role: role_str.to_string(),
        profile: ProfileViewItem {
            id: user_db.id,
            username: user_db.username,
            email: user_db.email.unwrap_or_default(),
            role: role_str.to_string(),
            country_code: user_db.country_code,
            is_age_verified: user_db.is_age_verified,
            adult_content_enabled: user_db.adult_content_enabled,
            likes_list_public: user_db.likes_list_public,
            reading_history_enabled: user_db.reading_history_enabled,
            reading_list_public: user_db.reading_list_public,
            reading_speed_wpm: user_db.reading_speed_wpm,
            is_author,
            bio: user_db.bio.unwrap_or_default(),
            created_at: user_db.created_at.format("%B %d, %Y").to_string(),
        },
        liked_works: liked_items,
        reading_history: reading_items,
        success_message: String::new(),
        error_message: String::new(),
    };

    template.into_response()
}

pub async fn profile_submit(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Form(form): Form<UpdateProfileForm>,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
    };

    let mut error_msg = String::new();
    let mut success_msg = String::new();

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

    // 1. If adult content requested, verify age
    if new_adult_enabled && !user.is_age_verified {
        error_msg = "Age verification (18+) is required to enable adult content.".to_string();
    }

    // 2. If email changed, check ban list and uniqueness
    if error_msg.is_empty() && user.email.as_deref() != Some(&new_email) {
        let pepper = &state.config().pepper_secret;
        let ban_hash = hash_identity_peppered(&new_email, pepper);
        let is_banned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = $1)",
        )
        .bind(&ban_hash)
        .fetch_one(state.db())
        .await
        .unwrap_or(false);

        if is_banned {
            error_msg = "Unable to update email address.".to_string();
        } else {
            let email_exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM users WHERE email = $1 AND id != $2)",
            )
            .bind(&new_email)
            .bind(user.id)
            .fetch_one(state.db())
            .await
            .unwrap_or(false);

            if email_exists {
                error_msg = "Email address is already in use by another account.".to_string();
            }
        }
    }

    // 3. If password provided, validate and hash
    let mut new_password_hash = None;
    if error_msg.is_empty() {
        if let Some(pwd) = &form.password {
            let trimmed_pwd = pwd.trim();
            if !trimmed_pwd.is_empty() {
                if trimmed_pwd.len() < 8 {
                    error_msg = "New password must be at least 8 characters long.".to_string();
                } else {
                    match hash_password(trimmed_pwd) {
                        Ok(h) => new_password_hash = Some(h),
                        Err(e) => error_msg = format!("Failed to hash password: {}", e),
                    }
                }
            }
        }
    }

    // 4. Save updates to database if no error
    if error_msg.is_empty() {
        let mut tx = match state.db().begin().await {
            Ok(t) => t,
            Err(_) => return Redirect::to("/profile").into_response(),
        };

        let update_res = sqlx::query(
            "UPDATE users SET email = $1, bio = $2, adult_content_enabled = $3, likes_list_public = $4, reading_history_enabled = $5, reading_list_public = $6, reading_speed_wpm = $7, updated_at = NOW() WHERE id = $8"
        )
        .bind(&new_email)
        .bind(&new_bio)
        .bind(new_adult_enabled)
        .bind(new_likes_public)
        .bind(new_reading_history_enabled)
        .bind(new_reading_list_public)
        .bind(new_reading_speed)
        .bind(user.id)
        .execute(&mut *tx)
        .await;

        if let Err(e) = update_res {
            error_msg = format!("Database update failed: {}", e);
        } else {
            if let Some(pwd_hash) = new_password_hash {
                let _ = sqlx::query(
                    "UPDATE user_identities SET password_hash = $1, updated_at = NOW() WHERE user_id = $2 AND provider = 'email'"
                )
                .bind(pwd_hash)
                .bind(user.id)
                .execute(&mut *tx)
                .await;
            }

            if tx.commit().await.is_ok() {
                success_msg = "Profile updated successfully!".to_string();
            } else {
                error_msg = "Failed to commit profile updates.".to_string();
            }
        }
    }

    // Load fresh user data
    let user_db: User = sqlx::query_as::<_, User>(
        "SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, created_at, updated_at FROM users WHERE id = $1"
    )
    .bind(user.id)
    .fetch_one(state.db())
    .await
    .unwrap_or(user);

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
            liked_items.push(WorkViewItem {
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

    let reading_items = reading_progress_service::get_user_reading_history(&state, &user_db, None)
        .await
        .unwrap_or_default();

    let template = ProfileTemplate {
        current_username: user_db.username.clone(),
        current_user_role: role_str.to_string(),
        profile: ProfileViewItem {
            id: user_db.id,
            username: user_db.username,
            email: user_db.email.unwrap_or_default(),
            role: role_str.to_string(),
            country_code: user_db.country_code,
            is_age_verified: user_db.is_age_verified,
            adult_content_enabled: user_db.adult_content_enabled,
            likes_list_public: user_db.likes_list_public,
            reading_history_enabled: user_db.reading_history_enabled,
            reading_list_public: user_db.reading_list_public,
            reading_speed_wpm: user_db.reading_speed_wpm,
            is_author,
            bio: user_db.bio.unwrap_or_default(),
            created_at: user_db.created_at.format("%B %d, %Y").to_string(),
        },
        liked_works: liked_items,
        reading_history: reading_items,
        success_message: success_msg,
        error_message: error_msg,
    };

    template.into_response()
}

pub async fn become_author(State(state): State<AppState>, session_auth: SessionAuth) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
    };

    let _ = sqlx::query("UPDATE users SET role = 'author'::user_role WHERE id = $1")
        .bind(user.id)
        .execute(state.db())
        .await;

    Redirect::to("/author/dashboard").into_response()
}

pub async fn author_dashboard(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
    };

    // Query author's works
    let works: Vec<Work> = sqlx::query_as::<_, Work>(
        r#"
        SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating, w.language, w.word_count, w.chapter_count,
               w.likes_count, w.views_count, w.bayesian_score, w.status, w.completion_status, w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
        FROM works w
        JOIN work_authors wa ON w.id = wa.work_id
        WHERE wa.user_id = $1
        ORDER BY w.created_at DESC
        "#
    )
    .bind(user.id)
    .fetch_all(state.db())
    .await
    .unwrap_or_default();

    let total_words: i32 = works.iter().map(|w| w.word_count).sum();
    let total_chapters: i32 = works.iter().map(|w| w.chapter_count).sum();
    let works_count = works.len();

    let subscribers_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE target_type = 'author' AND target_id = $1",
    )
    .bind(user.id)
    .fetch_one(state.db())
    .await
    .unwrap_or(0);

    let work_items = works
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
        current_username: user.username,
        current_user_role,
        author_stats: AuthorStatsItem {
            works_count,
            total_words,
            chapters_count: total_chapters,
            subscribers_count,
        },
        works: work_items,
    };

    template.into_response()
}

pub async fn moderator_dashboard(session_auth: SessionAuth) -> Response {
    let user = match &session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
    };

    if !session_auth.is_moderator() {
        return Redirect::to("/profile").into_response();
    }

    let template = ModeratorDashboardTemplate {
        current_username: user.username.clone(),
        current_user_role: session_auth.role_str(),
    };

    template.into_response()
}

pub async fn admin_dashboard(session_auth: SessionAuth) -> Response {
    let user = match &session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
    };

    if !session_auth.is_admin() {
        return Redirect::to("/profile").into_response();
    }

    let template = AdminDashboardTemplate {
        current_username: user.username.clone(),
        current_user_role: session_auth.role_str(),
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

    let target_user: User = match sqlx::query_as::<_, User>(
        "SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, created_at, updated_at FROM users WHERE LOWER(username) = LOWER($1)"
    )
    .bind(&username)
    .fetch_optional(state.db())
    .await {
        Ok(Some(u)) => u,
        _ => return Redirect::to("/works").into_response(),
    };

    let is_owner = session_auth.user.as_ref().map(|u| u.id) == Some(target_user.id);
    if !target_user.likes_list_public && !is_owner {
        return Redirect::to("/works").into_response();
    }

    let liked_raw = likes_service::fetch_user_liked_works(&state, target_user.id)
        .await
        .unwrap_or_default();
    let mut liked_items = Vec::with_capacity(liked_raw.len());
    for w in liked_raw {
        if let Ok(meta) = work_service::fetch_work_full_metadata(&state, w).await {
            liked_items.push(WorkViewItem {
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

    let template = PublicLikesTemplate {
        current_username,
        current_user_role,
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

    let target_user: User = match sqlx::query_as::<_, User>(
        "SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, created_at, updated_at FROM users WHERE LOWER(username) = LOWER($1)"
    )
    .bind(&username)
    .fetch_optional(state.db())
    .await {
        Ok(Some(u)) => u,
        _ => return Redirect::to("/works").into_response(),
    };

    let is_owner = session_auth.user.as_ref().map(|u| u.id) == Some(target_user.id);
    if !target_user.reading_list_public && !is_owner {
        return Redirect::to("/works").into_response();
    }

    let reading_items =
        reading_progress_service::get_user_reading_history(&state, &target_user, None)
            .await
            .unwrap_or_default();

    let template = PublicReadingListTemplate {
        current_username,
        current_user_role,
        profile_username: target_user.username,
        reading_items,
    };

    template.into_response()
}

pub async fn clear_reading_history_web(
    State(state): State<AppState>,
    session_auth: SessionAuth,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
    };

    let _ = reading_progress_service::clear_user_reading_history(&state, user.id).await;
    Redirect::to("/profile").into_response()
}
