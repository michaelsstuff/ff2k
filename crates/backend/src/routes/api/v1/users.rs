use crate::{extractors::ApiAuth, state::AppState};
use axum::{extract::State, Json};
use serde::Serialize;
use shared::{
    models::{UpdatePreferencesRequest, User, UserRole, UserStatus},
    AppResult,
};
use uuid::Uuid;

#[derive(Debug, Serialize, utoipa::ToSchema)]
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
    pub likes_list_public: bool,
    pub reading_history_enabled: bool,
    pub reading_list_public: bool,
    pub reading_speed_wpm: i32,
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
            likes_list_public: u.likes_list_public,
            reading_history_enabled: u.reading_history_enabled,
            reading_list_public: u.reading_list_public,
            reading_speed_wpm: u.reading_speed_wpm,
            created_at: u.created_at,
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/users/me",
    tag = "Users",
    responses(
        (status = 200, description = "Current authenticated user profile", body = UserProfileResponse),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Missing read:user scope")
    ),
    security(
        ("bearer_auth" = []),
        ("session_cookie" = [])
    )
)]
pub async fn get_current_user(
    State(_state): State<AppState>,
    auth: ApiAuth,
) -> AppResult<Json<UserProfileResponse>> {
    auth.require_scope("read:user")?;
    Ok(Json(UserProfileResponse::from(auth.user)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/users/me",
    tag = "Users",
    request_body = UpdatePreferencesRequest,
    responses(
        (status = 200, description = "Updated user profile", body = UserProfileResponse),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Missing write:user scope"),
        (status = 422, description = "Unprocessable request payload")
    ),
    security(
        ("bearer_auth" = []),
        ("session_cookie" = [])
    )
)]
pub async fn update_user_preferences(
    State(state): State<AppState>,
    auth: ApiAuth,
    Json(req): Json<UpdatePreferencesRequest>,
) -> AppResult<Json<UserProfileResponse>> {
    auth.require_scope("write:user")?;

    let updated_user = crate::services::user_service::update_user_profile(
        &state,
        auth.user.id,
        crate::services::user_service::UpdateUserParams {
            email: None,
            bio: req.bio,
            avatar_url: req.avatar_url,
            adult_content_enabled: req.adult_content_enabled,
            likes_list_public: None,
            reading_history_enabled: req.reading_history_enabled,
            reading_list_public: req.reading_list_public,
            reading_speed_wpm: req.reading_speed_wpm,
            new_password_hash: None,
        },
    )
    .await?;

    Ok(Json(UserProfileResponse::from(updated_user)))
}
