use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

#[derive(Debug, Clone, Deserialize, Validate, ToSchema)]
pub struct RegisterRequest {
    #[validate(length(
        min = 3,
        max = 30,
        message = "Username must be between 3 and 30 characters"
    ))]
    pub username: String,

    #[validate(email(message = "Invalid email format"))]
    pub email: String,

    #[validate(length(
        min = 8,
        max = 128,
        message = "Password must be between 8 and 128 characters"
    ))]
    pub password: String,

    pub date_of_birth: NaiveDate,

    pub country_code: Option<String>,

    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct LoginRequest {
    pub email_or_username: String,
    pub password: String,

    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthResponse {
    pub user_id: Uuid,
    pub username: String,
    pub email: Option<String>,
    pub role: String,
    pub is_age_verified: bool,
    pub adult_content_enabled: bool,
    pub session_id: String,
    pub theme_preference: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RegisterPendingResponse {
    pub user_id: Uuid,
    pub username: String,
    pub email: String,
    pub verification_required: bool,
    pub message: String,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct VerifyEmailRequest {
    #[validate(length(min = 16, max = 256, message = "Invalid verification token"))]
    pub token: String,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct ResendVerificationRequest {
    #[validate(email(message = "Invalid email format"))]
    pub email: String,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct ForgotPasswordRequest {
    #[validate(email(message = "Invalid email format"))]
    pub email: String,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct ResetPasswordRequest {
    #[validate(length(min = 16, max = 256, message = "Invalid reset token"))]
    pub token: String,

    #[validate(length(
        min = 8,
        max = 128,
        message = "Password must be between 8 and 128 characters"
    ))]
    pub new_password: String,
}

#[derive(Debug, Clone, Deserialize, Validate, ToSchema)]
pub struct OAuthCompleteRequest {
    #[validate(length(
        min = 3,
        max = 30,
        message = "Username must be between 3 and 30 characters"
    ))]
    pub username: String,

    pub date_of_birth: NaiveDate,

    pub country_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LinkedIdentitySummary {
    pub provider: String,
    pub provider_email: Option<String>,
    pub connected: bool,
    pub connected_at: Option<String>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct CreatePatRequest {
    #[validate(length(
        min = 1,
        max = 50,
        message = "Token name must be between 1 and 50 characters"
    ))]
    pub name: String,
    pub scopes: Vec<String>,
    pub expires_in_days: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PatCreatedResponse {
    pub id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub raw_token: String,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PatListItem {
    pub id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub last_used_at: Option<chrono::DateTime<chrono::Utc>>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdatePreferencesRequest {
    pub adult_content_enabled: Option<bool>,
    pub bio: Option<String>,
    pub avatar_url: Option<String>,
    pub reading_history_enabled: Option<bool>,
    pub reading_list_public: Option<bool>,
    pub reading_speed_wpm: Option<i32>,
    pub theme_preference: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateThemePreferenceRequest {
    pub theme: String,
}
