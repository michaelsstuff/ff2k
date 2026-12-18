use crate::{services::auth_service, state::AppState};
use shared::{
    mailer::TransactionalEmailKind,
    models::{AuthProvider, LinkedIdentitySummary, User, UserIdentity, Work},
    AppError, AppResult, BackgroundJob,
};
use uuid::Uuid;

const EMAIL_CHANGE_TOKEN_TTL_HOURS: i64 = 24;

pub async fn get_user_by_id(state: &AppState, user_id: Uuid) -> AppResult<User> {
    sqlx::query_as::<_, User>(
        r#"
        SELECT id, username, email, email_verified_at, role, date_of_birth, is_age_verified,
               adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public,
               reading_history_enabled, reading_list_public, reading_speed_wpm, theme_preference,
               created_at, updated_at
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
        SELECT id, username, email, email_verified_at, role, date_of_birth, is_age_verified,
               adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public,
               reading_history_enabled, reading_list_public, reading_speed_wpm, theme_preference,
               created_at, updated_at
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
    pub base_url: Option<String>,
}

#[derive(Debug)]
pub struct UpdateProfileOutcome {
    pub user: User,
    pub email_change_pending: Option<String>,
}

pub async fn update_user_profile(
    state: &AppState,
    user_id: Uuid,
    params: UpdateUserParams,
) -> AppResult<UpdateProfileOutcome> {
    let current_user = get_user_by_id(state, user_id).await?;

    let adult_enabled = params
        .adult_content_enabled
        .unwrap_or(current_user.adult_content_enabled);

    if adult_enabled && !current_user.is_age_verified {
        return Err(AppError::AgeVerificationRequired);
    }

    // 1. Detect email change request — require confirmation link before swapping users.email
    let mut pending_email_change: Option<String> = None;
    let mut direct_email_update = current_user.email.clone();

    if let Some(ref new_email) = params.email {
        let trimmed_email = new_email.trim();
        let is_different = !trimmed_email.is_empty()
            && current_user
                .email
                .as_deref()
                .map(|e| !e.eq_ignore_ascii_case(trimmed_email))
                .unwrap_or(true);

        if is_different {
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

            if state.config().require_email_verification {
                pending_email_change = Some(trimmed_email.to_string());
            } else {
                direct_email_update = Some(trimmed_email.to_string());
            }
        }
    }

    // 2. Password validation, HIBP breach check, and Argon2id hashing
    let mut new_password_hash = None;
    if let Some(ref pwd) = params.new_password {
        if !pwd.is_empty() {
            auth_service::validate_password_rules(pwd)?;
            crate::services::hibp_service::check_password_pwned(state, pwd).await?;

            let hash = auth_service::hash_password_async(pwd.clone()).await?;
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
        RETURNING id, username, email, email_verified_at, role, date_of_birth, is_age_verified,
                  adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public,
                  reading_history_enabled, reading_list_public, reading_speed_wpm, theme_preference,
                  created_at, updated_at
        "#,
    )
    .bind(&direct_email_update)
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

    // Upsert 'email' identity so both password users and OAuth-only users can set/update password
    if let Some(pwd_hash) = new_password_hash {
        let email_sub = updated_user
            .email
            .clone()
            .unwrap_or_else(|| format!("user:{}", user_id));
        sqlx::query(
            r#"
            INSERT INTO user_identities (user_id, provider, provider_sub_id, provider_email, password_hash)
            VALUES ($1, 'email', $2, $3, $4)
            ON CONFLICT (user_id, provider)
            DO UPDATE SET password_hash = EXCLUDED.password_hash,
                          provider_sub_id = EXCLUDED.provider_sub_id,
                          provider_email = EXCLUDED.provider_email,
                          updated_at = NOW()
            "#,
        )
        .bind(user_id)
        .bind(&email_sub)
        .bind(&updated_user.email)
        .bind(pwd_hash)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    }

    let email_change_token = if let Some(ref new_email) = pending_email_change {
        Some(
            auth_service::issue_action_token_tx(
                &mut tx,
                user_id,
                "email_change",
                new_email,
                EMAIL_CHANGE_TOKEN_TTL_HOURS,
            )
            .await?,
        )
    } else {
        None
    };

    tx.commit().await.map_err(AppError::DatabaseError)?;

    if let (Some(new_email), Some(raw_token)) = (pending_email_change.as_ref(), email_change_token)
    {
        let resolved_base = params
            .base_url
            .as_deref()
            .unwrap_or(&state.config().base_url)
            .trim_end_matches('/');
        let verify_url = format!("{}/verify-email?token={}", resolved_base, raw_token);

        state
            .dispatcher()
            .dispatch(BackgroundJob::SendTransactionalEmail {
                to_email: new_email.clone(),
                kind: TransactionalEmailKind::VerifyEmailChange {
                    username: updated_user.username.clone(),
                    new_email: new_email.clone(),
                    verify_url,
                },
                retry_count: 0,
            })
            .await?;
    }

    Ok(UpdateProfileOutcome {
        user: updated_user,
        email_change_pending: pending_email_change,
    })
}

pub async fn list_user_identities(state: &AppState, user_id: Uuid) -> AppResult<Vec<UserIdentity>> {
    sqlx::query_as::<_, UserIdentity>(
        r#"
        SELECT id, user_id, provider, provider_sub_id, provider_email, password_hash, created_at, updated_at
        FROM user_identities
        WHERE user_id = $1
        ORDER BY created_at ASC
        "#,
    )
    .bind(user_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)
}

pub async fn get_linked_identity_summaries(
    state: &AppState,
    user_id: Uuid,
) -> AppResult<(bool, Vec<LinkedIdentitySummary>)> {
    let identities = list_user_identities(state, user_id).await?;
    let has_password = identities
        .iter()
        .any(|i| i.provider == AuthProvider::Email && i.password_hash.is_some());

    let mut summaries = Vec::new();
    for provider in [AuthProvider::Google, AuthProvider::Apple] {
        let found = identities.iter().find(|i| i.provider == provider);
        summaries.push(LinkedIdentitySummary {
            provider: provider.as_str().to_string(),
            provider_email: found.and_then(|i| i.provider_email.clone()),
            connected: found.is_some(),
            connected_at: found.map(|i| i.created_at.format("%Y-%m-%d").to_string()),
        });
    }

    Ok((has_password, summaries))
}

pub async fn unlink_oauth_identity(
    state: &AppState,
    user_id: Uuid,
    provider: AuthProvider,
) -> AppResult<()> {
    if provider == AuthProvider::Email {
        return Err(AppError::BadRequest(
            "Email & password login cannot be unlinked here.".to_string(),
        ));
    }

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let identities = sqlx::query_as::<_, UserIdentity>(
        r#"
        SELECT id, user_id, provider, provider_sub_id, provider_email, password_hash, created_at, updated_at
        FROM user_identities
        WHERE user_id = $1
        FOR UPDATE
        "#,
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    let has_target = identities.iter().any(|i| i.provider == provider);
    if !has_target {
        return Err(AppError::NotFound(format!(
            "{} is not connected to your account.",
            provider.display_name()
        )));
    }

    let usable_login_methods = identities
        .iter()
        .filter(|i| match i.provider {
            AuthProvider::Email => i.password_hash.is_some(),
            AuthProvider::Google | AuthProvider::Apple => i.provider_sub_id.is_some(),
        })
        .count();

    if usable_login_methods <= 1 {
        return Err(AppError::BadRequest(
            "You cannot disconnect your only sign-in method. Set a password or connect another provider first."
                .to_string(),
        ));
    }

    sqlx::query("DELETE FROM user_identities WHERE user_id = $1 AND provider = $2")
        .bind(user_id)
        .bind(provider)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;
    Ok(())
}

/// Promotes a `reader` account to `author`. Does not modify `author`, `moderator`, or `admin` roles.
pub async fn promote_reader_to_author(state: &AppState, user_id: Uuid) -> AppResult<bool> {
    let result = sqlx::query(
        "UPDATE users SET role = 'author', updated_at = NOW() WHERE id = $1 AND role = 'reader'",
    )
    .bind(user_id)
    .execute(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(result.rows_affected() > 0)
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
