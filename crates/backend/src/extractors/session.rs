use crate::state::AppState;
use axum::{async_trait, extract::FromRequestParts, http::request::Parts};
use deadpool_redis::redis::AsyncCommands;
use shared::{models::User, AppError};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct SessionAuth {
    pub user: Option<User>,
    pub session_id: Option<String>,
}

impl SessionAuth {
    pub fn require_user(&self) -> Result<&User, AppError> {
        self.user.as_ref().ok_or_else(|| {
            AppError::Unauthorized("Login required to perform this action".to_string())
        })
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
        let cookie_header = parts.headers.get(axum::http::header::COOKIE);
        let session_id = cookie_header
            .and_then(|h| h.to_str().ok())
            .and_then(|cookies| {
                cookies.split(';').find_map(|cookie| {
                    let (name, value) = cookie.trim().split_once('=')?;
                    if name == "ff2k_session" {
                        Some(value.to_string())
                    } else {
                        None
                    }
                })
            });

        let session_id = match session_id {
            Some(sid) => sid,
            None => {
                return Ok(SessionAuth {
                    user: None,
                    session_id: None,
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
                })
            }
        };

        // Query user from PostgreSQL
        let user: Option<User> = sqlx::query_as::<_, User>(
            "SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, created_at, updated_at FROM users WHERE id = $1"
        )
        .bind(user_id)
        .fetch_optional(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

        Ok(SessionAuth {
            user,
            session_id: Some(session_id),
        })
    }
}
