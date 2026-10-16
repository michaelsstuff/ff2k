use crate::state::AppState;
use shared::{
    models::{User, UserRole, Work},
    AppError, AppResult,
};
use uuid::Uuid;

pub async fn get_user_by_id(state: &AppState, user_id: Uuid) -> AppResult<User> {
    sqlx::query_as::<_, User>(
        r#"
        SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
               country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled,
               reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
        FROM users
        WHERE id = $1
        "#,
    )
    .bind(user_id)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))
}

pub async fn get_user_by_username(state: &AppState, username: &str) -> AppResult<User> {
    sqlx::query_as::<_, User>(
        r#"
        SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
               country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled,
               reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
        FROM users
        WHERE LOWER(username) = LOWER($1)
        "#,
    )
    .bind(username)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))
}

#[derive(Debug, Default)]
pub struct UpdateUserParams {
    pub email: Option<String>,
    pub bio: Option<String>,
    pub avatar_url: Option<String>,
    pub adult_content_enabled: Option<bool>,
    pub likes_list_public: Option<bool>,
    pub reading_history_enabled: Option<bool>,
    pub reading_list_public: Option<bool>,
    pub reading_speed_wpm: Option<i32>,
    pub theme_preference: Option<String>,
    pub new_password: Option<String>,
}

pub async fn update_user_profile(
    state: &AppState,
    user_id: Uuid,
    params: UpdateUserParams,
) -> AppResult<User> {
    let current_user = get_user_by_id(state, user_id).await?;

    let adult_enabled = params
        .adult_content_enabled
        .unwrap_or(current_user.adult_content_enabled);

    if adult_enabled && !current_user.is_age_verified {
        return Err(AppError::AgeVerificationRequired);
    }

    // 1. Email validation and uniqueness check
    let target_email = if let Some(ref new_email) = params.email {
        let trimmed_email = new_email.trim();
        if !trimmed_email.is_empty()
            && current_user
                .email
                .as_deref()
                .map(|e| !e.eq_ignore_ascii_case(trimmed_email))
                .unwrap_or(true)
        {
            if !validator::ValidateEmail::validate_email(&trimmed_email) {
                return Err(AppError::ValidationError(
                    "Invalid email format".to_string(),
                ));
            }

            let pepper = &state.config().pepper_secret;
            let ban_hash = shared::crypto::hash_identity_peppered(trimmed_email, pepper);
            let is_banned: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = $1)",
            )
            .bind(&ban_hash)
            .fetch_one(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

            if is_banned {
                return Err(AppError::BadRequest(
                    "Unable to update email address.".to_string(),
                ));
            }

            let email_exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(email) = LOWER($1) AND id != $2)",
            )
            .bind(trimmed_email)
            .bind(user_id)
            .fetch_one(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

            if email_exists {
                return Err(AppError::BadRequest(
                    "Email address is already in use by another account.".to_string(),
                ));
            }

            Some(trimmed_email.to_string())
        } else {
            current_user.email
        }
    } else {
        current_user.email
    };

    // 2. Password validation, HIBP breach check, and Argon2id hashing
    // Do not strip leading/trailing whitespace; reject passwords composed solely of whitespace.
    let mut new_password_hash = None;
    if let Some(ref pwd) = params.new_password {
        if !pwd.is_empty() {
            if pwd.trim().is_empty() {
                return Err(AppError::ValidationError(
                    "New password cannot consist solely of whitespace.".to_string(),
                ));
            }

            let pwd_chars = pwd.chars().count();
            if !(8..=128).contains(&pwd_chars) {
                return Err(AppError::ValidationError(
                    "New password must be between 8 and 128 characters long.".to_string(),
                ));
            }

            crate::services::hibp_service::check_password_pwned(state, pwd).await?;

            let hash = shared::crypto::hash_password(pwd)
                .map_err(|e| AppError::InternalServerError(e.to_string()))?;
            new_password_hash = Some(hash);
        }
    }

    let bio = params.bio.or(current_user.bio);
    let avatar_url = params.avatar_url.or(current_user.avatar_url);
    let likes_public = params
        .likes_list_public
        .unwrap_or(current_user.likes_list_public);
    let reading_history = params
        .reading_history_enabled
        .unwrap_or(current_user.reading_history_enabled);
    let reading_public = params
        .reading_list_public
        .unwrap_or(current_user.reading_list_public);
    let reading_speed = params
        .reading_speed_wpm
        .unwrap_or(current_user.reading_speed_wpm)
        .clamp(50, 1000);
    let theme_preference = match params.theme_preference {
        Some(t) if t == "dark" || t == "light" || t == "auto" => t,
        _ => current_user.theme_preference,
    };

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let updated_user = sqlx::query_as::<_, User>(
        r#"
        UPDATE users
        SET email = $1,
            bio = $2,
            avatar_url = $3,
            adult_content_enabled = $4,
            likes_list_public = $5,
            reading_history_enabled = $6,
            reading_list_public = $7,
            reading_speed_wpm = $8,
            theme_preference = $9,
            updated_at = NOW()
        WHERE id = $10
        RETURNING id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
                  country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled,
                  reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
        "#,
    )
    .bind(target_email)
    .bind(bio)
    .bind(avatar_url)
    .bind(adult_enabled)
    .bind(likes_public)
    .bind(reading_history)
    .bind(reading_public)
    .bind(reading_speed)
    .bind(theme_preference)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    if let Some(pwd_hash) = new_password_hash {
        sqlx::query(
            "UPDATE user_identities SET password_hash = $1, updated_at = NOW() WHERE user_id = $2 AND provider = 'email'"
        )
        .bind(pwd_hash)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }

    tx.commit().await.map_err(AppError::DatabaseError)?;

    Ok(updated_user)
}

pub async fn set_user_role(state: &AppState, user_id: Uuid, role: UserRole) -> AppResult<()> {
    sqlx::query("UPDATE users SET role = $1, updated_at = NOW() WHERE id = $2")
        .bind(role)
        .bind(user_id)
        .execute(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

    Ok(())
}

pub struct AuthorDashboardData {
    pub works: Vec<Work>,
    pub total_words: i32,
    pub total_chapters: i32,
    pub works_count: usize,
    pub subscribers_count: i64,
}

pub async fn get_author_dashboard_data(
    state: &AppState,
    author_id: Uuid,
) -> AppResult<AuthorDashboardData> {
    let works: Vec<Work> = sqlx::query_as::<_, Work>(
        r#"
        SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating, w.language, w.word_count, w.chapter_count,
               w.likes_count, w.views_count, w.bayesian_score, w.status, w.completion_status, w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
        FROM works w
        JOIN work_authors wa ON w.id = wa.work_id
        WHERE wa.user_id = $1
        ORDER BY w.created_at DESC
        "#,
    )
    .bind(author_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let total_words: i32 = works.iter().map(|w| w.word_count).sum();
    let total_chapters: i32 = works.iter().map(|w| w.chapter_count).sum();
    let works_count = works.len();

    let subscribers_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE target_type = 'author' AND target_id = $1",
    )
    .bind(author_id)
    .fetch_one(state.db())
    .await
    .unwrap_or(0);

    Ok(AuthorDashboardData {
        works,
        total_words,
        total_chapters,
        works_count,
        subscribers_count,
    })
}

pub async fn update_user_theme(state: &AppState, user_id: Uuid, theme: &str) -> AppResult<()> {
    if theme != "auto" && theme != "dark" && theme != "light" {
        return Err(AppError::BadRequest(
            "Invalid theme preference. Must be 'auto', 'dark', or 'light'.".to_string(),
        ));
    }
    sqlx::query("UPDATE users SET theme_preference = $1, updated_at = NOW() WHERE id = $2")
        .bind(theme)
        .bind(user_id)
        .execute(state.db())
        .await
        .map_err(AppError::DatabaseError)?;
    Ok(())
}
