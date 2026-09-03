use crate::{extractors::ApiAuth, state::AppState};
use axum::{extract::State, Json};
use serde::Serialize;
use shared::{
    models::{UpdatePreferencesRequest, User, UserRole, UserStatus},
    AppError, AppResult,
};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct UserProfileResponse {
    pub id: Uuid,
    pub username: String,
    pub email: Option<String>,
    pub role: UserRole,
    pub is_age_verified: bool,
    pub adult_content_enabled: bool,
    pub country_code: String,
    pub status: UserStatus,
    pub bio: Option<String>,
    pub avatar_url: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl From<User> for UserProfileResponse {
    fn from(u: User) -> Self {
        Self {
            id: u.id,
            username: u.username,
            email: u.email,
            role: u.role,
            is_age_verified: u.is_age_verified,
            adult_content_enabled: u.adult_content_enabled,
            country_code: u.country_code,
            status: u.status,
            bio: u.bio,
            avatar_url: u.avatar_url,
            created_at: u.created_at,
        }
    }
}

pub async fn get_current_user(
    State(_state): State<AppState>,
    auth: ApiAuth,
) -> AppResult<Json<UserProfileResponse>> {
    auth.require_scope("read:user")?;
    Ok(Json(UserProfileResponse::from(auth.user)))
}

pub async fn update_user_preferences(
    State(state): State<AppState>,
    auth: ApiAuth,
    Json(req): Json<UpdatePreferencesRequest>,
) -> AppResult<Json<UserProfileResponse>> {
    auth.require_scope("write:user")?;

    let adult_enabled = req
        .adult_content_enabled
        .unwrap_or(auth.user.adult_content_enabled);

    // If attempting to enable adult content, must be age verified
    if adult_enabled && !auth.user.is_age_verified {
        return Err(AppError::AgeVerificationRequired);
    }

    let bio = req.bio.or(auth.user.bio);
    let avatar_url = req.avatar_url.or(auth.user.avatar_url);

    let updated_user: User = sqlx::query_as::<_, User>(
        r#"
        UPDATE users
        SET adult_content_enabled = $1, bio = $2, avatar_url = $3, updated_at = NOW()
        WHERE id = $4
        RETURNING id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, created_at, updated_at
        "#
    )
    .bind(adult_enabled)
    .bind(bio)
    .bind(avatar_url)
    .bind(auth.user.id)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(Json(UserProfileResponse::from(updated_user)))
}

