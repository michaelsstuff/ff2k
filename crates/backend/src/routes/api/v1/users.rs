use crate::{
    extractors::{ApiAuth, SessionAuth},
    state::AppState,
};
use axum::{
    extract::State,
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;
use shared::{
    models::{UpdatePreferencesRequest, UpdateThemePreferenceRequest, User, UserRole, UserStatus},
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
    pub theme_preference: String,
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
            theme_preference: u.theme_preference,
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
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Missing read:user scope", body = shared::models::ApiErrorResponse)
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
        (status = 401, description = "Authentication required", body = shared::models::ApiErrorResponse),
        (status = 403, description = "Missing write:user scope", body = shared::models::ApiErrorResponse),
        (status = 422, description = "Unprocessable request payload", body = shared::models::ApiErrorResponse)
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

    let outcome = crate::services::user_service::update_user_profile(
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
            theme_preference: req.theme_preference,
            new_password: None,
            base_url: None,
        },
    )
    .await?;

    Ok(Json(UserProfileResponse::from(outcome.user)))
}

#[utoipa::path(
    post,
    path = "/api/v1/users/preferences/theme",
    tag = "Users",
    request_body = UpdateThemePreferenceRequest,
    responses(
        (status = 200, description = "Theme preference updated successfully"),
        (status = 400, description = "Invalid theme value", body = shared::models::ApiErrorResponse)
    ),
    security(
        ("session_cookie" = []),
        ("bearer_auth" = [])
    )
)]
pub async fn update_theme_preference(
    State(state): State<AppState>,
    session_auth: SessionAuth,
    Json(req): Json<UpdateThemePreferenceRequest>,
) -> AppResult<Response> {
    let theme = req.theme.to_lowercase();
    if theme != "auto" && theme != "dark" && theme != "light" {
        return Err(shared::AppError::BadRequest(
            "Invalid theme preference. Must be 'auto', 'dark', or 'light'.".to_string(),
        ));
    }

    if let Some(user) = &session_auth.user {
        crate::services::user_service::update_user_theme(&state, user.id, &theme).await?;
    }

    let cookie_val = format!(
        "ff2k_theme={}; Path=/; SameSite=Lax; Max-Age={}",
        theme,
        365 * 24 * 60 * 60
    );

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::SET_COOKIE,
        cookie_val
            .parse()
            .map_err(|e: axum::http::header::InvalidHeaderValue| {
                shared::AppError::InternalServerError(e.to_string())
            })?,
    );

    let body = Json(serde_json::json!({
        "status": "ok",
        "theme": theme
    }));

    Ok((headers, body).into_response())
}
