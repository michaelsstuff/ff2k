use crate::state::AppState;
use chrono::{Datelike, Duration, Utc};
use deadpool_redis::redis::AsyncCommands;
use sha2::{Digest, Sha256};
use shared::{
    crypto::{generate_secure_token, hash_identity_peppered, hash_password, verify_password},
    mailer::TransactionalEmailKind,
    models::{
        AuthResponse, LoginRequest, RegisterPendingResponse, RegisterRequest, User, UserRole,
        UserStatus,
    },
    AppError, AppResult, BackgroundJob,
};
use sqlx::Row;
use std::sync::{Arc, OnceLock};
use tokio::sync::Semaphore;
use uuid::Uuid;
use validator::Validate;

pub const SESSION_TTL_SECONDS: u64 = 60 * 60 * 24 * 30; // 30 days
const ANONYMOUS_USER_ID: Uuid = Uuid::nil();
const VERIFICATION_TOKEN_TTL_HOURS: i64 = 24;
const PASSWORD_RESET_TOKEN_TTL_HOURS: i64 = 1;
const EMAIL_ACTION_COOLDOWN_SECONDS: u64 = 60;
const SUBNET_EMAIL_ACTION_HOURLY_LIMIT: i64 = 10;

/// Bounds concurrent Argon2id operations (~19 MiB RAM each) to prevent OOM
/// and keep CPU-heavy password hashing off Tokio's async worker threads.
fn argon2_semaphore() -> &'static Arc<Semaphore> {
    static SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| {
        let permits = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 16);
        Arc::new(Semaphore::new(permits))
    })
}

pub async fn hash_password_async(password: String) -> AppResult<String> {
    let _permit = argon2_semaphore()
        .acquire()
        .await
        .map_err(|e| AppError::InternalServerError(format!("Argon2 semaphore closed: {}", e)))?;

    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|e| AppError::InternalServerError(format!("Argon2 task panicked: {}", e)))?
        .map_err(|e| AppError::InternalServerError(e.to_string()))
}

pub async fn verify_password_async(password: String, password_hash: String) -> AppResult<bool> {
    let _permit = argon2_semaphore()
        .acquire()
        .await
        .map_err(|e| AppError::InternalServerError(format!("Argon2 semaphore closed: {}", e)))?;

    tokio::task::spawn_blocking(move || verify_password(&password, &password_hash))
        .await
        .map_err(|e| AppError::InternalServerError(format!("Argon2 task panicked: {}", e)))
}

/// Validates and normalizes an ISO 3166-1 alpha-2 country code (e.g. `"US"`, `"DE"`, `"ZZ"`).
/// Maps legacy `"OTHER"` selection to `"ZZ"` (ISO 3166-1 user-assigned unknown territory)
/// and rejects invalid values with `422 ValidationError` instead of hitting a PostgreSQL VARCHAR(2) 500.
pub fn normalize_country_code(raw: Option<String>, fallback: Option<String>) -> AppResult<String> {
    let candidate = raw
        .or(fallback)
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty());

    match candidate.as_deref() {
        None => Ok("US".to_string()),
        Some("OTHER") => Ok("ZZ".to_string()),
        Some(code) if code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()) => {
            Ok(code.to_string())
        }
        Some(_) => Err(AppError::ValidationError(
            "Country code must be a valid 2-letter ISO 3166-1 alpha-2 code.".to_string(),
        )),
    }
}

#[derive(Debug)]
pub enum RegisterOutcome {
    VerifiedSession(AuthResponse),
    VerificationPending(RegisterPendingResponse),
}

#[derive(Debug)]
pub struct ActionTokenPreview {
    pub purpose: String,
    pub target_email: String,
    pub username: String,
}

#[derive(Debug)]
pub enum VerifyEmailOutcome {
    AccountVerified(AuthResponse),
    EmailChanged { user_id: Uuid, new_email: String },
}

pub fn calculate_age(date_of_birth: chrono::NaiveDate, today: chrono::NaiveDate) -> i32 {
    today.year()
        - date_of_birth.year()
        - if (today.month(), today.day()) < (date_of_birth.month(), date_of_birth.day()) {
            1
        } else {
            0
        }
}

pub fn hash_action_token(raw_token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_token.trim().as_bytes());
    hex::encode(hasher.finalize())
}

pub fn validate_password_rules(password: &str) -> AppResult<()> {
    if password.trim().is_empty() {
        return Err(AppError::ValidationError(
            "Password cannot consist solely of whitespace.".to_string(),
        ));
    }
    let password_chars = password.chars().count();
    if !(8..=128).contains(&password_chars) {
        return Err(AppError::ValidationError(
            "Password must be between 8 and 128 characters.".to_string(),
        ));
    }
    Ok(())
}

pub async fn create_session_for_user(state: &AppState, user_id: Uuid) -> AppResult<String> {
    let session_id = generate_secure_token(32);
    let redis_key = format!("session:{}", session_id);
    let user_sessions_key = format!("user_sessions:{}", user_id);

    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let _: () = redis_conn
        .set_ex(&redis_key, user_id.to_string(), SESSION_TTL_SECONDS)
        .await
        .map_err(AppError::RedisError)?;
    let _: () = redis_conn
        .sadd(&user_sessions_key, &session_id)
        .await
        .map_err(AppError::RedisError)?;
    let _: () = redis_conn
        .expire(&user_sessions_key, SESSION_TTL_SECONDS as i64)
        .await
        .map_err(AppError::RedisError)?;

    Ok(session_id)
}

pub async fn revoke_all_user_sessions(state: &AppState, user_id: Uuid) -> AppResult<()> {
    let user_sessions_key = format!("user_sessions:{}", user_id);
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let session_ids: Vec<String> = redis_conn
        .smembers(&user_sessions_key)
        .await
        .unwrap_or_default();

    for sid in session_ids {
        let redis_key = format!("session:{}", sid);
        let _: Result<(), _> = redis_conn.del(&redis_key).await;
    }
    let _: Result<(), _> = redis_conn.del(&user_sessions_key).await;
    Ok(())
}

pub async fn build_auth_response_for_user(
    state: &AppState,
    user: &User,
) -> AppResult<AuthResponse> {
    let session_id = create_session_for_user(state, user.id).await?;
    Ok(AuthResponse {
        user_id: user.id,
        username: user.username.clone(),
        email: user.email.clone(),
        role: user.role.as_str().to_string(),
        is_age_verified: user.is_age_verified,
        adult_content_enabled: user.adult_content_enabled,
        session_id,
        theme_preference: user.theme_preference.clone(),
    })
}

pub async fn issue_action_token_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    purpose: &str,
    target_email: &str,
    ttl_hours: i64,
) -> AppResult<String> {
    // Invalidate previous unconsumed tokens for this user & purpose
    sqlx::query(
        r#"
        UPDATE auth_action_tokens
        SET consumed_at = NOW()
        WHERE user_id = $1
          AND purpose = $2::auth_token_purpose
          AND consumed_at IS NULL
        "#,
    )
    .bind(user_id)
    .bind(purpose)
    .execute(&mut **tx)
    .await
    .map_err(AppError::DatabaseError)?;

    let raw_token = generate_secure_token(32);
    let token_hash = hash_action_token(&raw_token);
    let expires_at = Utc::now() + Duration::hours(ttl_hours);

    sqlx::query(
        r#"
        INSERT INTO auth_action_tokens (user_id, purpose, token_hash, target_email, expires_at)
        VALUES ($1, $2::auth_token_purpose, $3, $4, $5)
        "#,
    )
    .bind(user_id)
    .bind(purpose)
    .bind(&token_hash)
    .bind(target_email.trim())
    .bind(expires_at)
    .execute(&mut **tx)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(raw_token)
}

async fn check_email_action_rate_limit(
    state: &AppState,
    scope: &str,
    email: &str,
    ip_subnet: Option<&str>,
) -> AppResult<()> {
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let email_hash = hash_identity_peppered(email, &state.config().pepper_secret);
    let email_key = format!("ratelimit:auth:{}:email:{}", scope, email_hash);

    let set_result: Option<String> = deadpool_redis::redis::cmd("SET")
        .arg(&email_key)
        .arg("1")
        .arg("NX")
        .arg("EX")
        .arg(EMAIL_ACTION_COOLDOWN_SECONDS)
        .query_async(&mut redis_conn)
        .await
        .map_err(AppError::RedisError)?;

    if set_result.is_none() {
        return Err(AppError::RateLimitExceeded);
    }

    if let Some(subnet) = ip_subnet {
        let subnet_key = format!("ratelimit:auth:{}:subnet:{}", scope, subnet);
        let count: i64 = redis_conn
            .incr(&subnet_key, 1)
            .await
            .map_err(AppError::RedisError)?;
        if count == 1 {
            let _: () = redis_conn
                .expire(&subnet_key, 3600)
                .await
                .map_err(AppError::RedisError)?;
        }
        if count > SUBNET_EMAIL_ACTION_HOURLY_LIMIT {
            return Err(AppError::RateLimitExceeded);
        }
    }

    Ok(())
}

pub async fn register_user(
    state: &AppState,
    req: RegisterRequest,
    default_country: Option<String>,
    base_url: Option<&str>,
) -> AppResult<RegisterOutcome> {
    req.validate().map_err(|e| {
        let msg = e
            .field_errors()
            .into_iter()
            .next()
            .and_then(|(_field, errors)| errors.first())
            .and_then(|err| err.message.as_ref())
            .map(|m| m.to_string())
            .unwrap_or_else(|| e.to_string());
        AppError::ValidationError(msg)
    })?;

    validate_password_rules(&req.password)?;

    let clean_username = req.username.trim().to_string();
    let clean_email = req.email.trim().to_string();

    // 1. Calculate user age
    let today = Utc::now().date_naive();
    let age = calculate_age(req.date_of_birth, today);

    if age < 13 {
        return Err(AppError::ValidationError(
            "Users must be at least 13 years old to register.".to_string(),
        ));
    }
    let is_age_verified = age >= 18;

    // 2. GDPR-Compliant Peppered HMAC Ban List Check
    let pepper = &state.config().pepper_secret;
    let email_ban_hash = hash_identity_peppered(&clean_email, pepper);

    let is_banned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = $1)",
    )
    .bind(&email_ban_hash)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    if is_banned {
        return Err(AppError::BannedRegistration);
    }

    // 3. Check for existing username or email (case-insensitive)
    let user_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(username) = LOWER($1) OR LOWER(email) = LOWER($2))",
    )
    .bind(&clean_username)
    .bind(&clean_email)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    if user_exists {
        return Err(AppError::BadRequest(
            "Username or email already in use".to_string(),
        ));
    }

    // 4. HaveIBeenPwned password breach check
    crate::services::hibp_service::check_password_pwned(state, &req.password).await?;

    // 5. Hash password with Argon2id on blocking pool
    let password_hash = hash_password_async(req.password.clone()).await?;

    let require_verification = state.config().require_email_verification;
    let verified_at = if require_verification {
        None
    } else {
        Some(Utc::now())
    };

    let country = normalize_country_code(req.country_code, default_country)?;

    // 6. Begin transaction
    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;
    let user_id = Uuid::new_v4();

    sqlx::query(
        r#"
        INSERT INTO users (id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status)
        VALUES ($1, $2, $3, $4, 'reader', $5, $6, FALSE, $7, 'active')
        "#
    )
    .bind(user_id)
    .bind(&clean_username)
    .bind(&clean_email)
    .bind(verified_at)
    .bind(req.date_of_birth)
    .bind(is_age_verified)
    .bind(&country)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    sqlx::query(
        r#"
        INSERT INTO user_identities (user_id, provider, provider_sub_id, provider_email, password_hash)
        VALUES ($1, 'email', $2, $2, $3)
        "#,
    )
    .bind(user_id)
    .bind(&clean_email)
    .bind(password_hash)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    let verification_token = if require_verification {
        Some(
            issue_action_token_tx(
                &mut tx,
                user_id,
                "email_verification",
                &clean_email,
                VERIFICATION_TOKEN_TTL_HOURS,
            )
            .await?,
        )
    } else {
        None
    };

    tx.commit().await.map_err(AppError::DatabaseError)?;

    if let Some(raw_token) = verification_token {
        let resolved_base = base_url
            .unwrap_or(&state.config().base_url)
            .trim_end_matches('/');
        let verify_url = format!("{}/verify-email?token={}", resolved_base, raw_token);
        state
            .dispatcher()
            .dispatch(BackgroundJob::SendTransactionalEmail {
                to_email: clean_email.clone(),
                kind: TransactionalEmailKind::VerifyEmail {
                    username: clean_username.clone(),
                    verify_url,
                },
                retry_count: 0,
            })
            .await?;

        return Ok(RegisterOutcome::VerificationPending(
            RegisterPendingResponse {
                user_id,
                username: clean_username,
                email: clean_email,
                verification_required: true,
                message:
                    "Account created. Please check your inbox to verify your email before signing in."
                        .to_string(),
            },
        ));
    }

    let session_id = create_session_for_user(state, user_id).await?;

    Ok(RegisterOutcome::VerifiedSession(AuthResponse {
        user_id,
        username: clean_username,
        email: Some(clean_email),
        role: "reader".to_string(),
        is_age_verified,
        adult_content_enabled: false,
        session_id,
        theme_preference: "auto".to_string(),
    }))
}

pub async fn login_user(state: &AppState, req: LoginRequest) -> AppResult<AuthResponse> {
    let row = sqlx::query(
        r#"
        SELECT u.id, u.username, u.email, u.email_verified_at, u.role, u.is_age_verified, u.adult_content_enabled, u.theme_preference, u.status, ui.password_hash
        FROM users u
        JOIN user_identities ui ON u.id = ui.user_id AND ui.provider = 'email'
        WHERE (u.email = $1 OR u.username = $1)
        "#
    )
    .bind(req.email_or_username.trim())
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::Unauthorized("Invalid username/email or password".to_string()))?;

    let status: UserStatus = row
        .try_get("status")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    if status == UserStatus::Banned || status == UserStatus::Suspended {
        return Err(AppError::Forbidden(
            "Account is suspended or banned".to_string(),
        ));
    }
    if status == UserStatus::Orphaned {
        return Err(AppError::Unauthorized(
            "This account has been orphaned and closed".to_string(),
        ));
    }

    // Verify password BEFORE revealing email verification state to prevent account enumeration
    let password_hash: Option<String> = row.try_get("password_hash").ok();
    let is_valid = match password_hash {
        Some(hash) => verify_password_async(req.password.clone(), hash).await?,
        None => false,
    };

    if !is_valid {
        return Err(AppError::Unauthorized(
            "Invalid username/email or password".to_string(),
        ));
    }

    let email_verified_at: Option<chrono::DateTime<Utc>> =
        row.try_get("email_verified_at").unwrap_or(None);
    if state.config().require_email_verification && email_verified_at.is_none() {
        return Err(AppError::EmailVerificationRequired);
    }

    let user_id: Uuid = row
        .try_get("id")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let username: String = row
        .try_get("username")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let email: Option<String> = row.try_get("email").ok();
    let role: UserRole = row
        .try_get("role")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let is_age_verified: bool = row.try_get("is_age_verified").unwrap_or(false);
    let adult_content_enabled: bool = row.try_get("adult_content_enabled").unwrap_or(false);
    let theme_preference: String = row
        .try_get("theme_preference")
        .unwrap_or_else(|_| "auto".to_string());

    let session_id = create_session_for_user(state, user_id).await?;

    Ok(AuthResponse {
        user_id,
        username,
        email,
        role: role.as_str().to_string(),
        is_age_verified,
        adult_content_enabled,
        session_id,
        theme_preference,
    })
}

pub async fn preview_action_token(
    state: &AppState,
    raw_token: &str,
    allowed_purposes: &[&str],
) -> AppResult<ActionTokenPreview> {
    let token_hash = hash_action_token(raw_token);
    let row = sqlx::query(
        r#"
        SELECT t.purpose::text AS purpose, t.target_email::text AS target_email, u.username::text AS username, u.status
        FROM auth_action_tokens t
        JOIN users u ON u.id = t.user_id
        WHERE t.token_hash = $1
          AND t.consumed_at IS NULL
          AND t.expires_at > NOW()
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| {
        AppError::BadRequest("This link is invalid or has expired. Please request a new one.".to_string())
    })?;

    let status: UserStatus = row
        .try_get("status")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    if status != UserStatus::Active {
        return Err(AppError::Forbidden(
            "This account is not active.".to_string(),
        ));
    }

    let purpose: String = row
        .try_get("purpose")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    if !allowed_purposes.iter().any(|p| *p == purpose) {
        return Err(AppError::BadRequest(
            "This link is not valid for this action.".to_string(),
        ));
    }

    Ok(ActionTokenPreview {
        purpose,
        target_email: row.try_get("target_email").unwrap_or_default(),
        username: row.try_get("username").unwrap_or_default(),
    })
}

pub async fn consume_email_verification_token(
    state: &AppState,
    raw_token: &str,
) -> AppResult<VerifyEmailOutcome> {
    let token_hash = hash_action_token(raw_token);
    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let row = sqlx::query(
        r#"
        UPDATE auth_action_tokens
        SET consumed_at = NOW()
        WHERE token_hash = $1
          AND purpose IN ('email_verification', 'email_change')
          AND consumed_at IS NULL
          AND expires_at > NOW()
        RETURNING user_id, purpose::text AS purpose, target_email::text AS target_email
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| {
        AppError::BadRequest(
            "Verification link is invalid, expired, or has already been used.".to_string(),
        )
    })?;

    let user_id: Uuid = row
        .try_get("user_id")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let purpose: String = row
        .try_get("purpose")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let target_email: String = row
        .try_get("target_email")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let user = sqlx::query_as::<_, User>(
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
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    if user.status != UserStatus::Active {
        return Err(AppError::Forbidden(
            "Account is suspended, banned, or closed.".to_string(),
        ));
    }

    if purpose == "email_change" {
        let pepper = &state.config().pepper_secret;
        let ban_hash = hash_identity_peppered(&target_email, pepper);
        let is_banned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = $1)",
        )
        .bind(&ban_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
        if is_banned {
            return Err(AppError::BadRequest(
                "Unable to update email address.".to_string(),
            ));
        }

        let in_use: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(email) = LOWER($1) AND id != $2)",
        )
        .bind(&target_email)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
        if in_use {
            return Err(AppError::BadRequest(
                "That email address is already in use by another account.".to_string(),
            ));
        }

        sqlx::query(
            "UPDATE users SET email = $1, email_verified_at = NOW(), updated_at = NOW() WHERE id = $2",
        )
        .bind(&target_email)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

        sqlx::query(
            r#"
            UPDATE user_identities
            SET provider_sub_id = $1, provider_email = $1, updated_at = NOW()
            WHERE user_id = $2 AND provider = 'email'
            "#,
        )
        .bind(&target_email)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

        tx.commit().await.map_err(AppError::DatabaseError)?;
        return Ok(VerifyEmailOutcome::EmailChanged {
            user_id,
            new_email: target_email,
        });
    }

    // Standard email_verification
    let updated_user = sqlx::query_as::<_, User>(
        r#"
        UPDATE users
        SET email_verified_at = COALESCE(email_verified_at, NOW()), updated_at = NOW()
        WHERE id = $1
        RETURNING id, username, email, email_verified_at, role, date_of_birth, is_age_verified,
                  adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public,
                  reading_history_enabled, reading_list_public, reading_speed_wpm, theme_preference,
                  created_at, updated_at
        "#,
    )
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;

    let auth_res = build_auth_response_for_user(state, &updated_user).await?;
    Ok(VerifyEmailOutcome::AccountVerified(auth_res))
}

pub async fn resend_verification_email(
    state: &AppState,
    email: &str,
    ip_subnet: Option<&str>,
    base_url: Option<&str>,
) -> AppResult<()> {
    let clean_email = email.trim();
    if !validator::ValidateEmail::validate_email(&clean_email) {
        return Err(AppError::ValidationError(
            "Invalid email format".to_string(),
        ));
    }

    check_email_action_rate_limit(state, "verify_resend", clean_email, ip_subnet).await?;

    let row = sqlx::query(
        r#"
        SELECT id, username::text AS username, email::text AS email, email_verified_at, status
        FROM users
        WHERE LOWER(email) = LOWER($1)
        "#,
    )
    .bind(clean_email)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let Some(row) = row else {
        // Silently succeed to avoid leaking whether an email is registered
        return Ok(());
    };

    let status: UserStatus = row
        .try_get("status")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let email_verified_at: Option<chrono::DateTime<Utc>> =
        row.try_get("email_verified_at").unwrap_or(None);

    if status != UserStatus::Active || email_verified_at.is_some() {
        return Ok(());
    }

    let user_id: Uuid = row
        .try_get("id")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let username: String = row.try_get("username").unwrap_or_default();
    let stored_email: String = row
        .try_get("email")
        .unwrap_or_else(|_| clean_email.to_string());

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;
    let raw_token = issue_action_token_tx(
        &mut tx,
        user_id,
        "email_verification",
        &stored_email,
        VERIFICATION_TOKEN_TTL_HOURS,
    )
    .await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;

    let resolved_base = base_url
        .unwrap_or(&state.config().base_url)
        .trim_end_matches('/');
    let verify_url = format!("{}/verify-email?token={}", resolved_base, raw_token);

    state
        .dispatcher()
        .dispatch(BackgroundJob::SendTransactionalEmail {
            to_email: stored_email,
            kind: TransactionalEmailKind::VerifyEmail {
                username,
                verify_url,
            },
            retry_count: 0,
        })
        .await?;

    Ok(())
}

pub async fn request_password_reset(
    state: &AppState,
    email: &str,
    ip_subnet: Option<&str>,
    base_url: Option<&str>,
) -> AppResult<()> {
    let clean_email = email.trim();
    if !validator::ValidateEmail::validate_email(&clean_email) {
        return Err(AppError::ValidationError(
            "Invalid email format".to_string(),
        ));
    }

    check_email_action_rate_limit(state, "password_reset", clean_email, ip_subnet).await?;

    let row = sqlx::query(
        r#"
        SELECT id, username::text AS username, email::text AS email, email_verified_at, status
        FROM users
        WHERE LOWER(email) = LOWER($1)
        "#,
    )
    .bind(clean_email)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let Some(row) = row else {
        return Ok(());
    };

    let status: UserStatus = row
        .try_get("status")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let email_verified_at: Option<chrono::DateTime<Utc>> =
        row.try_get("email_verified_at").unwrap_or(None);

    if status != UserStatus::Active || email_verified_at.is_none() {
        return Ok(());
    }

    let user_id: Uuid = row
        .try_get("id")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let username: String = row.try_get("username").unwrap_or_default();
    let stored_email: String = row
        .try_get("email")
        .unwrap_or_else(|_| clean_email.to_string());

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;
    let raw_token = issue_action_token_tx(
        &mut tx,
        user_id,
        "password_reset",
        &stored_email,
        PASSWORD_RESET_TOKEN_TTL_HOURS,
    )
    .await?;
    tx.commit().await.map_err(AppError::DatabaseError)?;

    let resolved_base = base_url
        .unwrap_or(&state.config().base_url)
        .trim_end_matches('/');
    let reset_url = format!("{}/reset-password?token={}", resolved_base, raw_token);

    state
        .dispatcher()
        .dispatch(BackgroundJob::SendTransactionalEmail {
            to_email: stored_email,
            kind: TransactionalEmailKind::ResetPassword {
                username,
                reset_url,
            },
            retry_count: 0,
        })
        .await?;

    Ok(())
}

pub async fn reset_password_with_token(
    state: &AppState,
    raw_token: &str,
    new_password: &str,
) -> AppResult<()> {
    validate_password_rules(new_password)?;
    crate::services::hibp_service::check_password_pwned(state, new_password).await?;

    let password_hash = hash_password_async(new_password.to_string()).await?;
    let token_hash = hash_action_token(raw_token);

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let row = sqlx::query(
        r#"
        UPDATE auth_action_tokens
        SET consumed_at = NOW()
        WHERE token_hash = $1
          AND purpose = 'password_reset'
          AND consumed_at IS NULL
          AND expires_at > NOW()
        RETURNING user_id, target_email::text AS target_email
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| {
        AppError::BadRequest(
            "Password reset link is invalid, expired, or has already been used.".to_string(),
        )
    })?;

    let user_id: Uuid = row
        .try_get("user_id")
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let target_email: String = row.try_get("target_email").unwrap_or_default();

    let status: UserStatus = sqlx::query_scalar("SELECT status FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;
    if status != UserStatus::Active {
        return Err(AppError::Forbidden(
            "Account is suspended, banned, or closed.".to_string(),
        ));
    }

    // Upsert 'email' identity so OAuth-only users resetting password gain password sign-in cleanly
    sqlx::query(
        r#"
        INSERT INTO user_identities (user_id, provider, provider_sub_id, provider_email, password_hash)
        VALUES ($1, 'email', $2, $2, $3)
        ON CONFLICT (user_id, provider)
        DO UPDATE SET password_hash = EXCLUDED.password_hash,
                      provider_sub_id = EXCLUDED.provider_sub_id,
                      provider_email = EXCLUDED.provider_email,
                      updated_at = NOW()
        "#,
    )
    .bind(user_id)
    .bind(&target_email)
    .bind(&password_hash)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;

    // Revoke all existing sessions on password reset
    revoke_all_user_sessions(state, user_id).await?;

    Ok(())
}

pub async fn logout_user(state: &AppState, session_id: &str) -> AppResult<()> {
    let redis_key = format!("session:{}", session_id);
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let user_id_str: Option<String> = redis_conn.get(&redis_key).await.unwrap_or(None);
    let _: () = redis_conn
        .del(&redis_key)
        .await
        .map_err(AppError::RedisError)?;
    if let Some(uid) = user_id_str {
        let user_sessions_key = format!("user_sessions:{}", uid);
        let _: Result<(), _> = redis_conn.srem(&user_sessions_key, session_id).await;
    }
    Ok(())
}

pub async fn orphan_user_account(state: &AppState, user: &User) -> AppResult<()> {
    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;
    let anon_uuid = ANONYMOUS_USER_ID;

    // 1. Reassign works to Anonymous user
    sqlx::query("UPDATE work_authors SET user_id = $1 WHERE user_id = $2")
        .bind(anon_uuid)
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    sqlx::query("UPDATE series_authors SET user_id = $1 WHERE user_id = $2")
        .bind(anon_uuid)
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    // 2. Reassign comments to Anonymous
    sqlx::query("UPDATE comments SET user_id = $1 WHERE user_id = $2")
        .bind(anon_uuid)
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    // 3. Delete personal tokens, auth action tokens, and subscriptions
    sqlx::query("DELETE FROM personal_access_tokens WHERE user_id = $1")
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    sqlx::query("DELETE FROM auth_action_tokens WHERE user_id = $1")
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    sqlx::query("DELETE FROM subscriptions WHERE user_id = $1")
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    // 4. Update user record to orphaned state (purging email and PII)
    let orphaned_username = format!("orphaned_{}", user.id.simple());
    sqlx::query(
        r#"
        UPDATE users
        SET username = $1, email = NULL, email_verified_at = NULL, bio = NULL, avatar_url = NULL, status = 'orphaned', updated_at = NOW()
        WHERE id = $2
        "#
    )
    .bind(orphaned_username)
    .bind(user.id)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    // Delete user identities
    sqlx::query("DELETE FROM user_identities WHERE user_id = $1")
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;
    let _ = revoke_all_user_sessions(state, user.id).await;

    Ok(())
}

pub async fn hard_delete_user_account(state: &AppState, user: &User) -> AppResult<()> {
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user.id)
        .execute(state.db())
        .await
        .map_err(AppError::DatabaseError)?;
    let _ = revoke_all_user_sessions(state, user.id).await;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn test_age_calculation_under_13() {
        let today = NaiveDate::from_ymd_opt(2025, 6, 15).unwrap();

        let dob_almost_13 = NaiveDate::from_ymd_opt(2012, 6, 16).unwrap();
        assert_eq!(calculate_age(dob_almost_13, today), 12);

        let dob_10 = NaiveDate::from_ymd_opt(2015, 6, 15).unwrap();
        assert_eq!(calculate_age(dob_10, today), 10);
    }

    #[test]
    fn test_age_calculation_adult() {
        let today = NaiveDate::from_ymd_opt(2025, 6, 15).unwrap();

        let dob_18_today = NaiveDate::from_ymd_opt(2007, 6, 15).unwrap();
        assert_eq!(calculate_age(dob_18_today, today), 18);

        let dob_18_tomorrow = NaiveDate::from_ymd_opt(2007, 6, 16).unwrap();
        assert_eq!(calculate_age(dob_18_tomorrow, today), 17);

        let dob_18_yesterday = NaiveDate::from_ymd_opt(2007, 6, 14).unwrap();
        assert_eq!(calculate_age(dob_18_yesterday, today), 18);

        let leap_dob = NaiveDate::from_ymd_opt(2004, 2, 29).unwrap();
        let feb_28_2024 = NaiveDate::from_ymd_opt(2024, 2, 28).unwrap();
        let feb_29_2024 = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        let mar_01_2024 = NaiveDate::from_ymd_opt(2024, 3, 1).unwrap();
        assert_eq!(calculate_age(leap_dob, feb_28_2024), 19);
        assert_eq!(calculate_age(leap_dob, feb_29_2024), 20);
        assert_eq!(calculate_age(leap_dob, mar_01_2024), 20);
    }

    #[test]
    fn test_action_token_hashing_deterministic() {
        let h1 = hash_action_token("abc123token");
        let h2 = hash_action_token("  abc123token  ");
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 64);
        assert_ne!(h1, hash_action_token("different"));
    }

    #[test]
    fn test_register_request_password_validation() {
        use validator::Validate;

        let base_req = RegisterRequest {
            username: "validuser".to_string(),
            email: "user@example.com".to_string(),
            password: "password123".to_string(),
            date_of_birth: NaiveDate::from_ymd_opt(2000, 1, 1).unwrap(),
            country_code: Some("US".to_string()),
            next: None,
        };
        assert!(base_req.validate().is_ok());

        let mut short_req = base_req.clone();
        short_req.password = "short7!".to_string();
        assert!(short_req.validate().is_err());

        let mut long_req = base_req.clone();
        long_req.password = "a".repeat(129);
        assert!(long_req.validate().is_err());

        let mut max_req = base_req;
        max_req.password = "a".repeat(128);
        assert!(max_req.validate().is_ok());
    }

    #[tokio::test]
    async fn test_register_all_whitespace_password_rejected() {
        use deadpool_redis::{Config as RedisConfig, Runtime};
        use shared::{config::AppConfig, BlobStorageClient};

        let config = AppConfig {
            database_url: "postgres://postgres:postgres@localhost:5432/dummy".to_string(),
            server_host: "127.0.0.1".to_string(),
            pepper_secret: "pepper".to_string(),
            session_secret: "session".to_string(),
            edge_hmac_secret: "edge".to_string(),
            s3_bucket: "dummy".to_string(),
            s3_access_key: "dummy".to_string(),
            s3_secret_key: "dummy".to_string(),
            hibp_enabled: false,
            hibp_api_base_url: "http://127.0.0.1:9".to_string(),
            hibp_timeout_ms: 1000,
            ..AppConfig::default()
        };

        let db = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://postgres:postgres@localhost:5432/dummy")
            .unwrap();
        let redis = RedisConfig::from_url(&config.redis_url)
            .create_pool(Some(Runtime::Tokio1))
            .unwrap();
        let storage = BlobStorageClient::new(&config).await;
        let state = AppState::new(db, redis, config, storage);

        let ws_req = RegisterRequest {
            username: "validuser".to_string(),
            email: "user@example.com".to_string(),
            password: "        ".to_string(), // 8 spaces
            date_of_birth: NaiveDate::from_ymd_opt(2000, 1, 1).unwrap(),
            country_code: Some("US".to_string()),
            next: None,
        };

        let res = register_user(&state, ws_req, None, None).await;
        assert!(res.is_err());
        match res.unwrap_err() {
            AppError::ValidationError(msg) => {
                assert!(msg.contains("whitespace"));
            }
            other => panic!("Expected ValidationError, got {:?}", other),
        }
    }
}
