use crate::{error::AdminError, state::AdminState};
use axum::{
    async_trait,
    extract::FromRequestParts,
    http::{header::HeaderName, request::Parts},
};
use shared::{
    models::{User, UserRole, UserStatus},
    services::moderation_service,
};

static CF_JWT_HEADER: HeaderName = HeaderName::from_static("cf-access-jwt-assertion");
static MOCK_EMAIL_HEADER: HeaderName = HeaderName::from_static("x-mock-email");

#[derive(Debug, Clone)]
pub struct AdminUser {
    pub user: User,
    pub email: String,
    pub is_super_admin: bool,
}

#[cfg(not(any(debug_assertions, feature = "allow-dev-mode")))]
fn is_dev_mode_allowed(_config: &crate::config::AdminConfig) -> bool {
    false
}

#[cfg(any(debug_assertions, feature = "allow-dev-mode"))]
fn is_dev_mode_allowed(config: &crate::config::AdminConfig) -> bool {
    config.dev_mode
}

#[async_trait]
impl FromRequestParts<AdminState> for AdminUser {
    type Rejection = AdminError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AdminState,
    ) -> Result<Self, Self::Rejection> {
        let config = state.config();
        let db = state.db();

        // 1. Attempt Cloudflare Access JWT validation
        let cf_header_val = parts
            .headers
            .get(&CF_JWT_HEADER)
            .and_then(|h| h.to_str().ok());

        let email = if let Some(token) = cf_header_val {
            let claims = state
                .jwks_cache()
                .verify_token(token, &config.cf_policy_aud)
                .await?;
            claims.email.to_lowercase()
        } else if is_dev_mode_allowed(config) {
            // Local dev mode bypass (strictly only possible in debug builds with DEV_MODE=true)
            let mock_email = parts
                .headers
                .get(&MOCK_EMAIL_HEADER)
                .and_then(|h| h.to_str().ok())
                .unwrap_or("admin@ff2k.local");
            mock_email.to_lowercase()
        } else {
            return Err(AdminError::Unauthorized(
                "Missing Cf-Access-Jwt-Assertion header".to_string(),
            ));
        };

        // 2. Query user from database
        let user_opt = moderation_service::find_user_by_email(db, &email)
            .await
            .map_err(AdminError::DatabaseError)?;

        let is_in_super_admin_list = config.super_admin_emails.contains(&email);

        let user = match user_opt {
            Some(mut u) => {
                // Check user active status
                if u.status == UserStatus::Banned || u.status == UserStatus::Suspended {
                    return Err(AdminError::Forbidden(
                        "Your account has been suspended or banned from administrative access."
                            .to_string(),
                    ));
                }

                // If user is a super admin in env, ensure they have Admin role
                if is_in_super_admin_list && u.role != UserRole::Admin {
                    moderation_service::update_user_role(db, u.id, UserRole::Admin)
                        .await
                        .map_err(AdminError::DatabaseError)?;
                    u.role = UserRole::Admin;
                }

                // Verify user has staff privileges (Admin or Moderator)
                if !u.is_staff() {
                    return Err(AdminError::Forbidden(
                        "Insufficient role privileges. Administrator or Moderator role required."
                            .to_string(),
                    ));
                }

                u
            }
            None => {
                // If user does not exist in DB:
                if is_in_super_admin_list || is_dev_mode_allowed(config) {
                    tracing::info!(
                        "Just-In-Time (JIT) provisioning administrator account for: {}",
                        email
                    );
                    moderation_service::jit_provision_admin(db, &email)
                        .await
                        .map_err(AdminError::DatabaseError)?
                } else {
                    return Err(AdminError::Forbidden(format!(
                        "User '{}' is not registered in the system or authorized for staff access.",
                        email
                    )));
                }
            }
        };

        let is_super_admin = user.role == UserRole::Admin || is_in_super_admin_list;

        Ok(AdminUser {
            user,
            email,
            is_super_admin,
        })
    }
}
