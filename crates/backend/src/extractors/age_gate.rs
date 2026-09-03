use crate::extractors::SessionAuth;
use crate::state::AppState;
use axum::{async_trait, extract::FromRequestParts, http::request::Parts};
use shared::{crypto::verify_age_token, AppError};

#[derive(Debug, Clone)]
pub struct AgeGateContext {
    pub is_adult_verified: bool,
    #[allow(dead_code)]
    pub user_id: Option<String>,
}

impl AgeGateContext {
    pub fn require_adult_access(&self) -> Result<(), AppError> {
        if self.is_adult_verified {
            Ok(())
        } else {
            Err(AppError::AgeVerificationRequired)
        }
    }
}

#[async_trait]
impl FromRequestParts<AppState> for AgeGateContext {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // 1. Check if edge token is provided via X-Age-Token header
        if let Some(token_val) = parts
            .headers
            .get("x-age-token")
            .and_then(|v| v.to_str().ok())
        {
            if let Some((user_id, is_adult)) =
                verify_age_token(token_val, &state.config().edge_hmac_secret)
            {
                if is_adult {
                    return Ok(AgeGateContext {
                        is_adult_verified: true,
                        user_id: Some(user_id),
                    });
                }
            }
        }

        // 2. Check active user session
        let session_auth = SessionAuth::from_request_parts(parts, state).await?;
        if let Some(user) = session_auth.user {
            let is_adult = user.is_age_verified && user.adult_content_enabled;
            return Ok(AgeGateContext {
                is_adult_verified: is_adult,
                user_id: Some(user.id.to_string()),
            });
        }

        Ok(AgeGateContext {
            is_adult_verified: false,
            user_id: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_age_gate_requirement() {
        let verified_ctx = AgeGateContext {
            is_adult_verified: true,
            user_id: Some("user_123".to_string()),
        };
        assert!(verified_ctx.require_adult_access().is_ok());

        let unverified_ctx = AgeGateContext {
            is_adult_verified: false,
            user_id: None,
        };
        assert!(unverified_ctx.require_adult_access().is_err());
    }
}
