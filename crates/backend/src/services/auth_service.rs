use crate::state::AppState;
use chrono::{Datelike, Utc};
use deadpool_redis::redis::AsyncCommands;
use shared::{
    crypto::{generate_secure_token, hash_identity_peppered, hash_password, verify_password},
    models::{AuthResponse, LoginRequest, RegisterRequest, User, UserRole, UserStatus},
    AppError, AppResult,
};
use sqlx::Row;
use uuid::Uuid;
use validator::Validate;

const SESSION_TTL_SECONDS: u64 = 60 * 60 * 24 * 30; // 30 days
const ANONYMOUS_USER_ID: Uuid = Uuid::nil();

pub fn calculate_age(date_of_birth: chrono::NaiveDate, today: chrono::NaiveDate) -> i32 {
    today.year()
        - date_of_birth.year()
        - if (today.month(), today.day()) < (date_of_birth.month(), date_of_birth.day()) {
            1
        } else {
            0
        }
}

pub async fn register_user(
    state: &AppState,
    req: RegisterRequest,
    default_country: Option<String>,
) -> AppResult<AuthResponse> {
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

    // Validate password is not solely whitespace and within 8..=128 Unicode characters
    if req.password.trim().is_empty() {
        return Err(AppError::ValidationError(
            "Password cannot consist solely of whitespace.".to_string(),
        ));
    }
    let password_chars = req.password.chars().count();
    if !(8..=128).contains(&password_chars) {
        return Err(AppError::ValidationError(
            "Password must be between 8 and 128 characters.".to_string(),
        ));
    }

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
    let email_ban_hash = hash_identity_peppered(&req.email, pepper);

    let is_banned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = $1)",
    )
    .bind(&email_ban_hash)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    if is_banned {
        // Silently reject banned registration
        return Err(AppError::BannedRegistration);
    }

    // 3. Check for existing username or email (case-insensitive)
    let user_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(username) = LOWER($1) OR LOWER(email) = LOWER($2))",
    )
    .bind(&req.username)
    .bind(&req.email)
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

    // 5. Hash password with Argon2id
    let password_hash =
        hash_password(&req.password).map_err(|e| AppError::InternalServerError(e.to_string()))?;

    // 6. Begin transaction
    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;
    let user_id = Uuid::new_v4();
    let country = req
        .country_code
        .or(default_country)
        .unwrap_or_else(|| "US".to_string());

    sqlx::query(
        r#"
        INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status)
        VALUES ($1, $2, $3, 'reader', $4, $5, FALSE, $6, 'active')
        "#
    )
    .bind(user_id)
    .bind(&req.username)
    .bind(&req.email)
    .bind(req.date_of_birth)
    .bind(is_age_verified)
    .bind(&country)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    sqlx::query(
        r#"
        INSERT INTO user_identities (user_id, provider, provider_sub_id, password_hash)
        VALUES ($1, 'email', $2, $3)
        "#,
    )
    .bind(user_id)
    .bind(&req.email)
    .bind(password_hash)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;

    // 6. Create session in Redis
    let session_id = generate_secure_token(32);
    let redis_key = format!("session:{}", session_id);
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let _: () = redis_conn
        .set_ex(&redis_key, user_id.to_string(), SESSION_TTL_SECONDS)
        .await
        .map_err(AppError::RedisError)?;

    Ok(AuthResponse {
        user_id,
        username: req.username,
        email: Some(req.email),
        role: "reader".to_string(),
        is_age_verified,
        adult_content_enabled: false,
        session_id,
        theme_preference: "auto".to_string(),
    })
}

pub async fn login_user(state: &AppState, req: LoginRequest) -> AppResult<AuthResponse> {
    let row = sqlx::query(
        r#"
        SELECT u.id, u.username, u.email, u.role, u.is_age_verified, u.adult_content_enabled, u.theme_preference, u.status, ui.password_hash
        FROM users u
        JOIN user_identities ui ON u.id = ui.user_id AND ui.provider = 'email'
        WHERE (u.email = $1 OR u.username = $1)
        "#
    )
    .bind(&req.email_or_username)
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

    let password_hash: Option<String> = row.try_get("password_hash").ok();
    let is_valid = match password_hash {
        Some(hash) => verify_password(&req.password, &hash),
        None => false,
    };

    if !is_valid {
        return Err(AppError::Unauthorized(
            "Invalid username/email or password".to_string(),
        ));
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

    let session_id = generate_secure_token(32);
    let redis_key = format!("session:{}", session_id);
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let _: () = redis_conn
        .set_ex(&redis_key, user_id.to_string(), SESSION_TTL_SECONDS)
        .await
        .map_err(AppError::RedisError)?;

    let role_str = match role {
        UserRole::Reader => "reader",
        UserRole::Author => "author",
        UserRole::Moderator => "moderator",
        UserRole::Admin => "admin",
    };

    Ok(AuthResponse {
        user_id,
        username,
        email,
        role: role_str.to_string(),
        is_age_verified,
        adult_content_enabled,
        session_id,
        theme_preference,
    })
}

pub async fn logout_user(state: &AppState, session_id: &str) -> AppResult<()> {
    let redis_key = format!("session:{}", session_id);
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let _: () = redis_conn
        .del(&redis_key)
        .await
        .map_err(AppError::RedisError)?;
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

    // 3. Delete personal tokens and subscriptions
    sqlx::query("DELETE FROM personal_access_tokens WHERE user_id = $1")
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
        SET username = $1, email = NULL, bio = NULL, avatar_url = NULL, status = 'orphaned', updated_at = NOW()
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

    Ok(())
}

pub async fn hard_delete_user_account(state: &AppState, user: &User) -> AppResult<()> {
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user.id)
        .execute(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn test_age_calculation_under_13() {
        let today = NaiveDate::from_ymd_opt(2025, 6, 15).unwrap();

        // 12 years old (birthday tomorrow -> still 12)
        let dob_almost_13 = NaiveDate::from_ymd_opt(2012, 6, 16).unwrap();
        assert_eq!(calculate_age(dob_almost_13, today), 12);

        // 10 years old
        let dob_10 = NaiveDate::from_ymd_opt(2015, 6, 15).unwrap();
        assert_eq!(calculate_age(dob_10, today), 10);
    }

    #[test]
    fn test_age_calculation_adult() {
        let today = NaiveDate::from_ymd_opt(2025, 6, 15).unwrap();

        // Exactly 18 today
        let dob_18_today = NaiveDate::from_ymd_opt(2007, 6, 15).unwrap();
        assert_eq!(calculate_age(dob_18_today, today), 18);

        // Turns 18 tomorrow -> currently 17
        let dob_18_tomorrow = NaiveDate::from_ymd_opt(2007, 6, 16).unwrap();
        assert_eq!(calculate_age(dob_18_tomorrow, today), 17);

        // Turned 18 yesterday -> 18
        let dob_18_yesterday = NaiveDate::from_ymd_opt(2007, 6, 14).unwrap();
        assert_eq!(calculate_age(dob_18_yesterday, today), 18);

        // Leap year birthday test: born Feb 29, 2004
        let leap_dob = NaiveDate::from_ymd_opt(2004, 2, 29).unwrap();
        let feb_28_2024 = NaiveDate::from_ymd_opt(2024, 2, 28).unwrap();
        let feb_29_2024 = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        let mar_01_2024 = NaiveDate::from_ymd_opt(2024, 3, 1).unwrap();
        assert_eq!(calculate_age(leap_dob, feb_28_2024), 19);
        assert_eq!(calculate_age(leap_dob, feb_29_2024), 20);
        assert_eq!(calculate_age(leap_dob, mar_01_2024), 20);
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

        // Password too short (< 8)
        let mut short_req = base_req.clone();
        short_req.password = "short7!".to_string();
        assert!(short_req.validate().is_err());

        // Password too long (> 128)
        let mut long_req = base_req.clone();
        long_req.password = "a".repeat(129);
        assert!(long_req.validate().is_err());

        // Password exactly 128 chars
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
            redis_url: "redis://127.0.0.1:6379".to_string(),
            server_host: "127.0.0.1".to_string(),
            server_port: 3000,
            base_url: "http://localhost:3000".to_string(),
            pepper_secret: "pepper".to_string(),
            session_secret: "session".to_string(),
            edge_hmac_secret: "edge".to_string(),
            s3_endpoint: None,
            s3_external_endpoint: None,
            s3_bucket: "dummy".to_string(),
            s3_region: "us-east-1".to_string(),
            s3_access_key: "dummy".to_string(),
            s3_secret_key: "dummy".to_string(),
            hibp_enabled: false,
            hibp_api_base_url: "http://127.0.0.1:9".to_string(),
            hibp_timeout_ms: 1000,
            helpdesk_api_url: None,
            helpdesk_api_token: None,
            turnstile_site_key: None,
            turnstile_secret_key: None,
            turnstile_verify_url: "https://challenges.cloudflare.com/turnstile/v0/siteverify"
                .to_string(),
            embedding_service_url: None,
            embedding_model: "intfloat/multilingual-e5-small".to_string(),
            embedding_timeout_ms: 15000,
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

        let res = register_user(&state, ws_req, None).await;
        assert!(res.is_err());
        match res.unwrap_err() {
            AppError::ValidationError(msg) => {
                assert!(msg.contains("whitespace"));
            }
            other => panic!("Expected ValidationError, got {:?}", other),
        }
    }
}
