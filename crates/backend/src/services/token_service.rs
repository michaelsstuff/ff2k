use crate::state::AppState;
use chrono::{TimeDelta, Utc};
use sha2::{Digest, Sha256};
use shared::{
    crypto::generate_secure_token,
    models::{
        CreatePatRequest, PatCreatedResponse, PatListItem, PersonalAccessToken, User, UserRole,
    },
    AppError, AppResult,
};
use std::collections::HashSet;
use uuid::Uuid;
use validator::Validate;

const MAX_PAT_EXPIRY_DAYS: i64 = 365;
const MAX_PAT_SCOPES: usize = 20;
const MAX_ACTIVE_PATS_PER_USER: i64 = 50;

const STANDARD_PAT_SCOPES: &[&str] = &[
    "read:user",
    "write:user",
    "read:works",
    "write:works",
    "write:likes",
    "read:progress",
    "write:progress",
    "read:recommendations",
    "write:recommendations",
    "read:reports",
    "write:reports",
];

const MODERATOR_PAT_SCOPES: &[&str] = &["moderate:reports"];
const ADMIN_PAT_SCOPES: &[&str] = &["admin", "*"];

/// Validates requested PAT scopes against a strict per-role allowlist and deduplicates them.
pub fn validate_pat_scopes(role: UserRole, requested: &[String]) -> AppResult<Vec<String>> {
    if requested.is_empty() {
        return Err(AppError::ValidationError(
            "At least one valid API token scope is required.".to_string(),
        ));
    }
    if requested.len() > MAX_PAT_SCOPES {
        return Err(AppError::ValidationError(format!(
            "A token may specify at most {} scopes.",
            MAX_PAT_SCOPES
        )));
    }

    let mut seen = HashSet::with_capacity(requested.len());
    let mut normalized = Vec::with_capacity(requested.len());

    for raw_scope in requested {
        let scope = raw_scope.trim();
        if scope.is_empty() {
            return Err(AppError::ValidationError(
                "Token scopes cannot be empty.".to_string(),
            ));
        }

        let is_standard = STANDARD_PAT_SCOPES.contains(&scope);
        let is_mod_scope = MODERATOR_PAT_SCOPES.contains(&scope);
        let is_admin_scope = ADMIN_PAT_SCOPES.contains(&scope);

        if is_standard {
            // Allowed for all active roles
        } else if is_mod_scope {
            if !matches!(role, UserRole::Moderator | UserRole::Admin) {
                return Err(AppError::Forbidden(format!(
                    "Insufficient privileges to request scope '{}'.",
                    scope
                )));
            }
        } else if is_admin_scope {
            if !matches!(role, UserRole::Admin) {
                return Err(AppError::Forbidden(format!(
                    "Insufficient privileges to request scope '{}'.",
                    scope
                )));
            }
        } else {
            return Err(AppError::ValidationError(format!(
                "Unknown API token scope: '{}'.",
                scope
            )));
        }

        if seen.insert(scope.to_string()) {
            normalized.push(scope.to_string());
        }
    }

    Ok(normalized)
}

/// Computes a bounded PAT expiration timestamp without panicking on overflow or negative inputs.
pub fn compute_pat_expiry(
    now: chrono::DateTime<Utc>,
    expires_in_days: Option<i64>,
) -> AppResult<Option<chrono::DateTime<Utc>>> {
    match expires_in_days {
        None => Ok(None),
        Some(days) if (1..=MAX_PAT_EXPIRY_DAYS).contains(&days) => {
            let delta = TimeDelta::try_days(days).ok_or_else(|| {
                AppError::ValidationError("Invalid token expiration duration.".to_string())
            })?;
            let exp = now.checked_add_signed(delta).ok_or_else(|| {
                AppError::ValidationError("Token expiration timestamp overflow.".to_string())
            })?;
            Ok(Some(exp))
        }
        Some(_) => Err(AppError::ValidationError(format!(
            "expires_in_days must be between 1 and {} days.",
            MAX_PAT_EXPIRY_DAYS
        ))),
    }
}

pub async fn create_token(
    state: &AppState,
    user: &User,
    req: CreatePatRequest,
) -> AppResult<PatCreatedResponse> {
    req.validate()
        .map_err(|e| AppError::ValidationError(e.to_string()))?;

    let validated_scopes = validate_pat_scopes(user.role, &req.scopes)?;
    let now = Utc::now();
    let expires_at = compute_pat_expiry(now, req.expires_in_days)?;

    let active_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM personal_access_tokens WHERE user_id = $1 AND (expires_at IS NULL OR expires_at > NOW())",
    )
    .bind(user.id)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    if active_count >= MAX_ACTIVE_PATS_PER_USER {
        return Err(AppError::ValidationError(format!(
            "Maximum of {} active personal access tokens reached. Please revoke an unused token first.",
            MAX_ACTIVE_PATS_PER_USER
        )));
    }

    let raw_token = format!("ff2k_pat_{}", generate_secure_token(32));

    let mut hasher = Sha256::new();
    hasher.update(raw_token.as_bytes());
    let token_hash = hex::encode(hasher.finalize());

    let token_id = Uuid::new_v4();

    sqlx::query(
        r#"
        INSERT INTO personal_access_tokens (id, user_id, name, token_hash, scopes, expires_at, created_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#
    )
    .bind(token_id)
    .bind(user.id)
    .bind(&req.name)
    .bind(&token_hash)
    .bind(&validated_scopes)
    .bind(expires_at)
    .bind(now)
    .execute(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(PatCreatedResponse {
        id: token_id,
        name: req.name,
        scopes: validated_scopes,
        raw_token,
        expires_at,
        created_at: now,
    })
}

pub async fn list_tokens(state: &AppState, user_id: Uuid) -> AppResult<Vec<PatListItem>> {
    let tokens: Vec<PersonalAccessToken> = sqlx::query_as::<_, PersonalAccessToken>(
        r#"
        SELECT id, user_id, name, token_hash, scopes, last_used_at, expires_at, created_at
        FROM personal_access_tokens
        WHERE user_id = $1
        ORDER BY created_at DESC
        "#,
    )
    .bind(user_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let items = tokens
        .into_iter()
        .map(|t| PatListItem {
            id: t.id,
            name: t.name,
            scopes: t.scopes,
            last_used_at: t.last_used_at,
            expires_at: t.expires_at,
            created_at: t.created_at,
        })
        .collect();

    Ok(items)
}

pub async fn revoke_token(state: &AppState, user_id: Uuid, token_id: Uuid) -> AppResult<()> {
    let result = sqlx::query("DELETE FROM personal_access_tokens WHERE id = $1 AND user_id = $2")
        .bind(token_id)
        .bind(user_id)
        .execute(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "API token not found or already revoked".to_string(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_token_hash_generation() {
        let raw_token = format!("ff2k_pat_{}", generate_secure_token(32));
        assert!(raw_token.starts_with("ff2k_pat_"));

        let mut hasher = Sha256::new();
        hasher.update(raw_token.as_bytes());
        let token_hash = hex::encode(hasher.finalize());

        assert_eq!(token_hash.len(), 64);
    }

    #[test]
    fn test_validate_pat_scopes_enforces_role_allowlist() {
        let ok = validate_pat_scopes(
            UserRole::Reader,
            &[
                "read:works".to_string(),
                "write:likes".to_string(),
                "read:works".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(ok, vec!["read:works", "write:likes"]);

        // Reader cannot request wildcard or admin or moderator scopes
        assert!(matches!(
            validate_pat_scopes(UserRole::Reader, &["*".to_string()]),
            Err(AppError::Forbidden(_))
        ));
        assert!(matches!(
            validate_pat_scopes(UserRole::Reader, &["admin".to_string()]),
            Err(AppError::Forbidden(_))
        ));
        assert!(matches!(
            validate_pat_scopes(UserRole::Author, &["moderate:reports".to_string()]),
            Err(AppError::Forbidden(_))
        ));
        // Unknown scope rejected
        assert!(matches!(
            validate_pat_scopes(UserRole::Admin, &["delete:everything".to_string()]),
            Err(AppError::ValidationError(_))
        ));
        // Moderator can request moderate:reports, Admin can request *
        assert!(
            validate_pat_scopes(UserRole::Moderator, &["moderate:reports".to_string()]).is_ok()
        );
        assert!(validate_pat_scopes(UserRole::Admin, &["*".to_string()]).is_ok());
    }

    #[test]
    fn test_compute_pat_expiry_prevents_overflow_and_negative_days() {
        let now = Utc::now();
        assert!(compute_pat_expiry(now, None).unwrap().is_none());
        assert!(compute_pat_expiry(now, Some(30)).unwrap().is_some());
        assert!(compute_pat_expiry(now, Some(0)).is_err());
        assert!(compute_pat_expiry(now, Some(-10)).is_err());
        assert!(compute_pat_expiry(now, Some(366)).is_err());
        assert!(compute_pat_expiry(now, Some(i64::MAX)).is_err());
    }
}
