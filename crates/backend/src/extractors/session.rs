use crate::state::AppState;
use axum::{async_trait, extract::FromRequestParts, http::request::Parts};
use deadpool_redis::redis::AsyncCommands;
use shared::{
    models::{User, UserRole, UserStatus},
    AppError,
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct SessionAuth {
    pub user: Option<User>,
    pub session_id: Option<String>,
    pub theme: String,
    pub original_uri: String,
}

impl SessionAuth {
    pub fn require_user_web(&self) -> Result<&User, axum::response::Redirect> {
        self.user.as_ref().ok_or_else(|| {
            let encoded = urlencoding::encode(&self.original_uri);
            axum::response::Redirect::to(&format!("/login?next={}", encoded))
        })
    }

    pub fn require_user(&self) -> Result<&User, AppError> {
        self.user.as_ref().ok_or_else(|| {
            AppError::Unauthorized("Login required to perform this action".to_string())
        })
    }

    pub fn username(&self) -> String {
        self.user
            .as_ref()
            .map(|u| u.username.clone())
            .unwrap_or_default()
    }

    pub fn role_str(&self) -> String {
        self.user
            .as_ref()
            .map(|u| u.role.as_str().to_string())
            .unwrap_or_default()
    }

    pub fn theme(&self) -> &str {
        &self.theme
    }

    #[allow(dead_code)]
    pub fn is_author(&self) -> bool {
        self.user
            .as_ref()
            .map(|u| {
                matches!(
                    u.role,
                    UserRole::Author | UserRole::Moderator | UserRole::Admin
                )
            })
            .unwrap_or(false)
    }

    pub fn is_moderator(&self) -> bool {
        self.user
            .as_ref()
            .map(|u| matches!(u.role, UserRole::Moderator | UserRole::Admin))
            .unwrap_or(false)
    }

    pub fn is_admin(&self) -> bool {
        self.user
            .as_ref()
            .map(|u| matches!(u.role, UserRole::Admin))
            .unwrap_or(false)
    }

    #[allow(dead_code)]
    pub fn is_adult(&self) -> bool {
        self.user
            .as_ref()
            .map(|u| u.is_age_verified && u.adult_content_enabled)
            .unwrap_or(false)
    }
}

#[async_trait]
impl FromRequestParts<AppState> for SessionAuth {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let original_uri = parts
            .extensions
            .get::<axum::extract::OriginalUri>()
            .map(|u| u.0.path_and_query().map(|pq| pq.as_str()).unwrap_or("/"))
            .unwrap_or_else(|| {
                parts
                    .uri
                    .path_and_query()
                    .map(|pq| pq.as_str())
                    .unwrap_or("/")
            })
            .to_string();

        let cookie_header = parts.headers.get(axum::http::header::COOKIE);
        let mut session_id = None;
        let mut theme_cookie = None;

        if let Some(cookies) = cookie_header.and_then(|h| h.to_str().ok()) {
            for cookie in cookies.split(';') {
                if let Some((name, value)) = cookie.trim().split_once('=') {
                    if name == "ff2k_session" {
                        session_id = Some(value.to_string());
                    } else if name == "ff2k_theme" {
                        theme_cookie = Some(value.to_string());
                    }
                }
            }
        }

        let fallback_theme = match theme_cookie.as_deref() {
            Some("dark") => "dark".to_string(),
            Some("light") => "light".to_string(),
            _ => "auto".to_string(),
        };

        let session_id = match session_id {
            Some(sid) => sid,
            None => {
                return Ok(SessionAuth {
                    user: None,
                    session_id: None,
                    theme: fallback_theme,
                    original_uri: original_uri.clone(),
                })
            }
        };

        // Lookup session in Redis: key "session:{session_id}" -> "user_id"
        let mut redis_conn = match state.redis().get().await {
            Ok(conn) => conn,
            Err(e) => {
                tracing::warn!("Redis pool error during session lookup: {:?}", e);
                return Ok(SessionAuth {
                    user: None,
                    session_id: Some(session_id),
                    theme: fallback_theme,
                    original_uri: original_uri.clone(),
                });
            }
        };

        let redis_key = format!("session:{}", session_id);
        let user_id_str: Option<String> = redis_conn.get(&redis_key).await.unwrap_or(None);

        let user_id = match user_id_str.and_then(|s| Uuid::parse_str(&s).ok()) {
            Some(uid) => uid,
            None => {
                return Ok(SessionAuth {
                    user: None,
                    session_id: Some(session_id),
                    theme: fallback_theme,
                    original_uri: original_uri.clone(),
                })
            }
        };

        // Query user from PostgreSQL
        let user: Option<User> = sqlx::query_as::<_, User>(
            "SELECT id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at FROM users WHERE id = $1"
        )
        .bind(user_id)
        .fetch_optional(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

        // Immediately revoke and reject sessions for banned, suspended, or orphaned accounts
        let user = match user {
            Some(u) if u.status == UserStatus::Active => Some(u),
            Some(_) => {
                let _: Result<(), _> = redis_conn.del(&redis_key).await;
                None
            }
            None => None,
        };

        let final_theme = if let Some(ref t) = theme_cookie {
            if t == "dark" || t == "light" || t == "auto" {
                t.clone()
            } else if let Some(ref u) = user {
                u.theme_preference.clone()
            } else {
                "auto".to_string()
            }
        } else if let Some(ref u) = user {
            u.theme_preference.clone()
        } else {
            "auto".to_string()
        };

        Ok(SessionAuth {
            user,
            session_id: Some(session_id),
            theme: final_theme,
            original_uri,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, Utc};
    use shared::models::UserStatus;

    fn mock_user_with_role(role: UserRole) -> User {
        User {
            id: Uuid::new_v4(),
            username: "testuser".to_string(),
            email: Some("test@example.com".to_string()),
            email_verified_at: Some(Utc::now()),
            role,
            date_of_birth: NaiveDate::from_ymd_opt(1995, 1, 1).unwrap(),
            is_age_verified: true,
            adult_content_enabled: true,
            country_code: "US".to_string(),
            status: UserStatus::Active,
            bio: Some("Test bio".to_string()),
            avatar_url: None,
            likes_list_public: true,
            reading_history_enabled: true,
            reading_list_public: true,
            reading_speed_wpm: 250,
            theme_preference: "auto".to_string(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn test_session_auth_role_methods() {
        let auth_reader = SessionAuth {
            user: Some(mock_user_with_role(UserRole::Reader)),
            session_id: Some("sess1".to_string()),
            theme: "auto".to_string(),
            original_uri: "/".to_string(),
        };
        assert_eq!(auth_reader.username(), "testuser");
        assert_eq!(auth_reader.role_str(), "reader");
        assert_eq!(auth_reader.theme(), "auto");
        assert!(!auth_reader.is_author());
        assert!(!auth_reader.is_moderator());
        assert!(!auth_reader.is_admin());

        let auth_author = SessionAuth {
            user: Some(mock_user_with_role(UserRole::Author)),
            session_id: Some("sess2".to_string()),
            theme: "dark".to_string(),
            original_uri: "/".to_string(),
        };
        assert_eq!(auth_author.role_str(), "author");
        assert_eq!(auth_author.theme(), "dark");
        assert!(auth_author.is_author());
        assert!(!auth_author.is_moderator());
        assert!(!auth_author.is_admin());

        let auth_moderator = SessionAuth {
            user: Some(mock_user_with_role(UserRole::Moderator)),
            session_id: Some("sess3".to_string()),
            theme: "light".to_string(),
            original_uri: "/".to_string(),
        };
        assert_eq!(auth_moderator.role_str(), "moderator");
        assert_eq!(auth_moderator.theme(), "light");
        assert!(auth_moderator.is_author());
        assert!(auth_moderator.is_moderator());
        assert!(!auth_moderator.is_admin());

        let auth_admin = SessionAuth {
            user: Some(mock_user_with_role(UserRole::Admin)),
            session_id: Some("sess4".to_string()),
            theme: "auto".to_string(),
            original_uri: "/".to_string(),
        };
        assert_eq!(auth_admin.role_str(), "admin");
        assert!(auth_admin.is_author());
        assert!(auth_admin.is_moderator());
        assert!(auth_admin.is_admin());
    }

    #[test]
    fn test_session_auth_empty() {
        let auth_anon = SessionAuth {
            user: None,
            session_id: None,
            theme: "auto".to_string(),
            original_uri: "/".to_string(),
        };
        assert_eq!(auth_anon.username(), "");
        assert_eq!(auth_anon.role_str(), "");
        assert_eq!(auth_anon.theme(), "auto");
        assert!(!auth_anon.is_author());
        assert!(!auth_anon.is_moderator());
        assert!(!auth_anon.is_admin());
    }
}
