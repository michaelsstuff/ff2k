use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use thiserror::Error;

pub type AppResult<T> = Result<T, AppError>;

#[derive(Error, Debug)]
pub enum AppError {
    #[error("Database error: {0}")]
    DatabaseError(#[from] sqlx::Error),

    #[error("Redis error: {0}")]
    RedisError(#[from] redis::RedisError),

    #[error("Entity not found: {0}")]
    NotFound(String),

    #[error("Bad request: {0}")]
    BadRequest(String),

    #[error("Validation error: {0}")]
    ValidationError(String),

    #[error("Unauthorized: {0}")]
    Unauthorized(String),

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Age verification required to view this content")]
    AgeVerificationRequired,

    #[error("Email verification required")]
    EmailVerificationRequired,

    #[error("Registration rejected")]
    BannedRegistration,

    #[error("Internal server error: {0}")]
    InternalServerError(String),

    #[error("Rate limit exceeded")]
    RateLimitExceeded,

    #[error("S3 storage error: {0}")]
    StorageError(String),
}

impl AppError {
    pub fn status_code(&self) -> StatusCode {
        match self {
            AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::ValidationError(_) => StatusCode::UNPROCESSABLE_ENTITY,
            AppError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            AppError::Forbidden(_)
            | AppError::AgeVerificationRequired
            | AppError::EmailVerificationRequired
            | AppError::BannedRegistration => StatusCode::FORBIDDEN,
            AppError::RateLimitExceeded => StatusCode::TOO_MANY_REQUESTS,
            AppError::DatabaseError(_)
            | AppError::RedisError(_)
            | AppError::StorageError(_)
            | AppError::InternalServerError(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn error_code(&self) -> &'static str {
        match self {
            AppError::NotFound(_) => "NOT_FOUND",
            AppError::BadRequest(_) => "BAD_REQUEST",
            AppError::ValidationError(_) => "VALIDATION_ERROR",
            AppError::Unauthorized(_) => "UNAUTHORIZED",
            AppError::Forbidden(_) => "FORBIDDEN",
            AppError::AgeVerificationRequired => "AGE_VERIFICATION_REQUIRED",
            AppError::EmailVerificationRequired => "EMAIL_VERIFICATION_REQUIRED",
            AppError::BannedRegistration => "REGISTRATION_REJECTED",
            AppError::RateLimitExceeded => "RATE_LIMIT_EXCEEDED",
            AppError::DatabaseError(_) => "DATABASE_ERROR",
            AppError::RedisError(_) => "REDIS_ERROR",
            AppError::StorageError(_) => "STORAGE_ERROR",
            AppError::InternalServerError(_) => "INTERNAL_ERROR",
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            AppError::NotFound(msg)
            | AppError::BadRequest(msg)
            | AppError::ValidationError(msg)
            | AppError::Unauthorized(msg)
            | AppError::Forbidden(msg) => msg.clone(),
            AppError::AgeVerificationRequired => {
                "Age verification is required to view explicit or adult content.".to_string()
            }
            AppError::EmailVerificationRequired => {
                "Please verify your email address before signing in.".to_string()
            }
            AppError::BannedRegistration => "Unable to complete registration.".to_string(),
            AppError::RateLimitExceeded => {
                "Rate limit exceeded. Please try again later.".to_string()
            }
            AppError::DatabaseError(e) => {
                tracing::error!("Database Error: {:?}", e);
                "Internal database error".to_string()
            }
            AppError::RedisError(e) => {
                tracing::error!("Redis Error: {:?}", e);
                "Cache service error".to_string()
            }
            AppError::StorageError(e) => {
                tracing::error!("Storage Error: {:?}", e);
                "Storage service error".to_string()
            }
            AppError::InternalServerError(e) => {
                tracing::error!("Internal Error: {:?}", e);
                "An unexpected error occurred".to_string()
            }
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status_code();
        let error_code = self.error_code();
        let message = self.user_message();

        let body = Json(json!({
            "error": {
                "code": error_code,
                "message": message,
                "status": status.as_u16(),
            }
        }));

        (status, body).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_error_status_codes_and_codes() {
        assert_eq!(
            AppError::NotFound("item".into()).status_code(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(AppError::NotFound("item".into()).error_code(), "NOT_FOUND");

        assert_eq!(
            AppError::BadRequest("bad".into()).status_code(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            AppError::BadRequest("bad".into()).error_code(),
            "BAD_REQUEST"
        );

        assert_eq!(
            AppError::ValidationError("invalid".into()).status_code(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            AppError::ValidationError("invalid".into()).error_code(),
            "VALIDATION_ERROR"
        );

        assert_eq!(
            AppError::Unauthorized("denied".into()).status_code(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            AppError::Unauthorized("denied".into()).error_code(),
            "UNAUTHORIZED"
        );

        assert_eq!(
            AppError::Forbidden("forbidden".into()).status_code(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            AppError::Forbidden("forbidden".into()).error_code(),
            "FORBIDDEN"
        );

        assert_eq!(
            AppError::AgeVerificationRequired.status_code(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            AppError::AgeVerificationRequired.error_code(),
            "AGE_VERIFICATION_REQUIRED"
        );

        assert_eq!(
            AppError::BannedRegistration.status_code(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            AppError::BannedRegistration.error_code(),
            "REGISTRATION_REJECTED"
        );

        assert_eq!(
            AppError::RateLimitExceeded.status_code(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            AppError::RateLimitExceeded.error_code(),
            "RATE_LIMIT_EXCEEDED"
        );

        assert_eq!(
            AppError::InternalServerError("crash".into()).status_code(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            AppError::InternalServerError("crash".into()).error_code(),
            "INTERNAL_ERROR"
        );

        assert_eq!(
            AppError::StorageError("s3 failure".into()).status_code(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            AppError::StorageError("s3 failure".into()).error_code(),
            "STORAGE_ERROR"
        );
    }

    #[tokio::test]
    async fn test_app_error_into_response_structure() {
        use axum::body::to_bytes;

        let err = AppError::NotFound("Story not found".into());
        let response = err.into_response();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let body_bytes = to_bytes(response.into_body(), 1024 * 16).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();

        assert_eq!(json["error"]["code"], "NOT_FOUND");
        assert_eq!(json["error"]["message"], "Story not found");
        assert_eq!(json["error"]["status"], 404);
    }

    #[test]
    fn test_app_error_user_message() {
        let not_found = AppError::NotFound("Not found".to_string());
        assert_eq!(not_found.user_message(), "Not found");

        let val_err = AppError::ValidationError("Invalid input".to_string());
        assert_eq!(val_err.user_message(), "Invalid input");

        let age_err = AppError::AgeVerificationRequired;
        assert_eq!(
            age_err.user_message(),
            "Age verification is required to view explicit or adult content."
        );

        let banned_err = AppError::BannedRegistration;
        assert_eq!(
            banned_err.user_message(),
            "Unable to complete registration."
        );

        let rate_err = AppError::RateLimitExceeded;
        assert_eq!(
            rate_err.user_message(),
            "Rate limit exceeded. Please try again later."
        );

        let internal_err = AppError::InternalServerError("secret db crash details".to_string());
        assert_eq!(internal_err.user_message(), "An unexpected error occurred");
    }
}
