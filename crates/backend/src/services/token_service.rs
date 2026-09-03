use crate::state::AppState;
use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use shared::{
    crypto::generate_secure_token,
    models::{CreatePatRequest, PatCreatedResponse, PatListItem, PersonalAccessToken, User},
    AppError, AppResult,
};
use uuid::Uuid;
use validator::Validate;

pub async fn create_token(
    state: &AppState,
    user: &User,
    req: CreatePatRequest,
) -> AppResult<PatCreatedResponse> {
    req.validate()
        .map_err(|e| AppError::ValidationError(e.to_string()))?;

    let raw_token = format!("ff2k_pat_{}", generate_secure_token(32));

    let mut hasher = Sha256::new();
    hasher.update(raw_token.as_bytes());
    let token_hash = hex::encode(hasher.finalize());

    let token_id = Uuid::new_v4();
    let now = Utc::now();
    let expires_at = req.expires_in_days.map(|days| now + Duration::days(days));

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
    .bind(&req.scopes)
    .bind(expires_at)
    .bind(now)
    .execute(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(PatCreatedResponse {
        id: token_id,
        name: req.name,
        scopes: req.scopes,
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
}
