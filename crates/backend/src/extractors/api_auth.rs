use crate::state::AppState;
use axum::{
    async_trait,
    extract::FromRequestParts,
    http::{header, request::Parts},
};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use shared::{
    models::{User, UserStatus},
    AppError,
};
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ApiAuth {
    pub user: User,
    pub scopes: Vec<String>,
    #[allow(dead_code)]
    pub token_id: Uuid,
}

impl ApiAuth {
    pub fn has_scope(&self, required_scope: &str) -> bool {
        self.scopes.iter().any(|s| s == required_scope || s == "*")
    }

    pub fn require_scope(&self, required_scope: &str) -> Result<(), AppError> {
        if self.has_scope(required_scope) {
            Ok(())
        } else {
            Err(AppError::Forbidden(format!(
                "Token lacks required scope: '{}'",
                required_scope
            )))
        }
    }
}

#[derive(Debug, Clone)]
pub struct OptionalApiAuth(pub Option<ApiAuth>);

#[async_trait]
impl FromRequestParts<AppState> for OptionalApiAuth {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth = ApiAuth::from_request_parts(parts, state).await.ok();
        Ok(OptionalApiAuth(auth))
    }
}

#[async_trait]
impl FromRequestParts<AppState> for ApiAuth {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth_header = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .ok_or_else(|| AppError::Unauthorized("Missing Authorization header".to_string()))?;

        let token = if let Some(stripped) = auth_header.strip_prefix("Bearer ") {
            stripped.trim()
        } else {
            return Err(AppError::Unauthorized(
                "Authorization header must use Bearer scheme".to_string(),
            ));
        };

        // Hash token with SHA256 to lookup in personal_access_tokens
        let mut hasher = Sha256::new();
        hasher.update(token.as_bytes());
        let token_hash = hex::encode(hasher.finalize());

        // Check PAT in database
        let row = sqlx::query(
            r#"
            SELECT pat.id, pat.user_id, pat.scopes, pat.expires_at,
                   u.id as u_id, u.username, u.email, u.email_verified_at, u.role,
                   u.date_of_birth, u.is_age_verified, u.adult_content_enabled,
                   u.country_code, u.status, u.bio, u.avatar_url, u.likes_list_public,
                   u.reading_history_enabled, u.reading_list_public, u.reading_speed_wpm,
                   u.theme_preference,
                   u.created_at as u_created_at, u.updated_at as u_updated_at
            FROM personal_access_tokens pat
            JOIN users u ON pat.user_id = u.id
            WHERE pat.token_hash = $1
            "#,
        )
        .bind(token_hash)
        .fetch_optional(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

        let row = match row {
            Some(r) => r,
            None => {
                return Err(AppError::Unauthorized(
                    "Invalid or expired API token".to_string(),
                ))
            }
        };

        let expires_at: Option<DateTime<Utc>> = row.try_get("expires_at").ok();
        if let Some(exp) = expires_at {
            if exp < chrono::Utc::now() {
                return Err(AppError::Unauthorized("API token has expired".to_string()));
            }
        }

        let pat_id: Uuid = row
            .try_get("id")
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        let scopes: Vec<String> = row.try_get("scopes").unwrap_or_default();

        // Asynchronously update last_used_at
        let db_clone = state.db().clone();
        tokio::spawn(async move {
            let _ =
                sqlx::query("UPDATE personal_access_tokens SET last_used_at = NOW() WHERE id = $1")
                    .bind(pat_id)
                    .execute(&db_clone)
                    .await;
        });

        let user = User {
            id: row
                .try_get("u_id")
                .map_err(|e| AppError::InternalServerError(e.to_string()))?,
            username: row
                .try_get("username")
                .map_err(|e| AppError::InternalServerError(e.to_string()))?,
            email: row.try_get("email").ok(),
            email_verified_at: row.try_get("email_verified_at").ok(),
            role: row
                .try_get("role")
                .map_err(|e| AppError::InternalServerError(e.to_string()))?,
            date_of_birth: row
                .try_get("date_of_birth")
                .map_err(|e| AppError::InternalServerError(e.to_string()))?,
            is_age_verified: row.try_get("is_age_verified").unwrap_or(false),
            adult_content_enabled: row.try_get("adult_content_enabled").unwrap_or(false),
            country_code: row
                .try_get("country_code")
                .unwrap_or_else(|_| "US".to_string()),
            status: row
                .try_get("status")
                .map_err(|e| AppError::InternalServerError(e.to_string()))?,
            bio: row.try_get("bio").ok(),
            avatar_url: row.try_get("avatar_url").ok(),
            likes_list_public: row.try_get("likes_list_public").unwrap_or(false),
            reading_history_enabled: row.try_get("reading_history_enabled").unwrap_or(true),
            reading_list_public: row.try_get("reading_list_public").unwrap_or(false),
            reading_speed_wpm: row.try_get("reading_speed_wpm").unwrap_or(200),
            theme_preference: row
                .try_get("theme_preference")
                .unwrap_or_else(|_| "auto".to_string()),
            created_at: row
                .try_get("u_created_at")
                .map_err(|e| AppError::InternalServerError(e.to_string()))?,
            updated_at: row
                .try_get("u_updated_at")
                .map_err(|e| AppError::InternalServerError(e.to_string()))?,
        };

        if user.status != UserStatus::Active {
            return Err(AppError::Forbidden(
                "Account is suspended or banned".to_string(),
            ));
        }

        Ok(ApiAuth {
            user,
            scopes,
            token_id: pat_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scope_matching() {
        let user = User {
            id: Uuid::new_v4(),
            username: "author1".to_string(),
            email: None,
            email_verified_at: None,
            role: shared::models::UserRole::Author,
            date_of_birth: chrono::NaiveDate::from_ymd_opt(1995, 5, 20).unwrap(),
            is_age_verified: true,
            adult_content_enabled: true,
            country_code: "US".to_string(),
            status: shared::models::UserStatus::Active,
            bio: None,
            avatar_url: None,
            likes_list_public: false,
            reading_history_enabled: true,
            reading_list_public: false,
            reading_speed_wpm: 200,
            theme_preference: "auto".to_string(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };

        let auth_specific = ApiAuth {
            user: user.clone(),
            scopes: vec!["read:works".to_string(), "write:works".to_string()],
            token_id: Uuid::new_v4(),
        };

        assert!(auth_specific.has_scope("read:works"));
        assert!(auth_specific.has_scope("write:works"));
        assert!(!auth_specific.has_scope("admin"));
        assert!(auth_specific.require_scope("read:works").is_ok());
        assert!(auth_specific.require_scope("admin").is_err());

        let auth_wildcard = ApiAuth {
            user,
            scopes: vec!["*".to_string()],
            token_id: Uuid::new_v4(),
        };

        assert!(auth_wildcard.has_scope("read:works"));
        assert!(auth_wildcard.has_scope("admin"));
        assert!(auth_wildcard.require_scope("any:action").is_ok());
    }
}
