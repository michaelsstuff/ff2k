use crate::models::{ModerationReport, ReportStatus, User, UserRole};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModerationStats {
    pub pending_reports: i64,
    pub investigating_reports: i64,
    pub resolved_reports: i64,
    pub total_banned_users: i64,
    pub total_staff_users: i64,
}

pub async fn find_user_by_email(pool: &PgPool, email: &str) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as::<_, User>(
        r#"
        SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
               country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled,
               reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
        FROM users
        WHERE email = $1
        "#,
    )
    .bind(email.trim())
    .fetch_optional(pool)
    .await
}

pub async fn find_user_by_id(pool: &PgPool, user_id: Uuid) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as::<_, User>(
        r#"
        SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
               country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled,
               reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
        FROM users
        WHERE id = $1
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn jit_provision_admin(pool: &PgPool, email: &str) -> Result<User, sqlx::Error> {
    let clean_email = email.trim();
    if let Some(mut existing) = find_user_by_email(pool, clean_email).await? {
        if existing.role != UserRole::Admin {
            sqlx::query("UPDATE users SET role = 'admin', updated_at = NOW() WHERE id = $1")
                .bind(existing.id)
                .execute(pool)
                .await?;
            existing.role = UserRole::Admin;
        }
        return Ok(existing);
    }

    let base_username = clean_email.split('@').next().unwrap_or("admin").to_string();
    let sanitized_username: String = base_username
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    let username_prefix = if sanitized_username.is_empty() {
        "admin".to_string()
    } else {
        sanitized_username
    };

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE username = $1")
        .bind(&username_prefix)
        .fetch_one(pool)
        .await
        .unwrap_or(0);

    let final_username = if count > 0 {
        format!("{}_{}", username_prefix, &Uuid::new_v4().to_string()[..6])
    } else {
        username_prefix
    };

    let user = sqlx::query_as::<_, User>(
        r#"
        INSERT INTO users (
            username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
            country_code, status, bio
        )
        VALUES ($1, $2, 'admin', '1990-01-01', TRUE, TRUE, 'US', 'active', 'Platform Administrator (JIT Provisioned)')
        ON CONFLICT (email) DO UPDATE SET role = 'admin', updated_at = NOW()
        RETURNING id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
                  country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled,
                  reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
        "#,
    )
    .bind(final_username)
    .bind(clean_email)
    .fetch_one(pool)
    .await?;

    Ok(user)
}

pub async fn update_user_role(
    pool: &PgPool,
    user_id: Uuid,
    role: UserRole,
) -> Result<bool, sqlx::Error> {
    if user_id.is_nil() {
        return Ok(false);
    }

    let res = sqlx::query(
        "UPDATE users SET role = $1, updated_at = NOW() WHERE id = $2 AND id != '00000000-0000-0000-0000-000000000000'",
    )
    .bind(role)
    .bind(user_id)
    .execute(pool)
    .await?;

    Ok(res.rows_affected() > 0)
}

pub async fn ban_user(
    pool: &PgPool,
    user_id: Uuid,
    reason: &str,
    pepper: &str,
) -> Result<(), sqlx::Error> {
    if user_id.is_nil() {
        return Ok(());
    }

    let mut tx = pool.begin().await?;

    let email: Option<String> = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();

    if let Some(email) = email {
        let ban_hash = crate::crypto::hash_identity_peppered(&email, pepper);
        sqlx::query(
            r#"
            INSERT INTO banned_identity_hashes (identity_hash, reason)
            VALUES ($1, $2)
            ON CONFLICT (identity_hash) DO UPDATE SET reason = $2
            "#,
        )
        .bind(ban_hash)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
    }

    // Also hash all OAuth / linked provider sub IDs into banned identities (filtering NULLs)
    let provider_subs: Vec<String> = sqlx::query_scalar(
        "SELECT provider_sub_id FROM user_identities WHERE user_id = $1 AND provider_sub_id IS NOT NULL",
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;

    for sub_id in provider_subs {
        let ban_hash = crate::crypto::hash_identity_peppered(&sub_id, pepper);
        sqlx::query(
            r#"
            INSERT INTO banned_identity_hashes (identity_hash, reason)
            VALUES ($1, $2)
            ON CONFLICT (identity_hash) DO UPDATE SET reason = $2
            "#,
        )
        .bind(ban_hash)
        .bind(reason)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query("UPDATE users SET status = 'banned', updated_at = NOW() WHERE id = $1 AND id != '00000000-0000-0000-0000-000000000000'")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    // Immediately revoke all personal access tokens for the banned user
    sqlx::query("DELETE FROM personal_access_tokens WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

pub async fn list_moderation_reports(
    pool: &PgPool,
    status: Option<ReportStatus>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ModerationReport>, sqlx::Error> {
    if let Some(status) = status {
        sqlx::query_as::<_, ModerationReport>(
            r#"
            SELECT id, reporter_id, target_type, target_id, reason, status, moderator_notes,
                   resolved_by, resolved_at, created_at
            FROM moderation_reports
            WHERE status = $1
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(status)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as::<_, ModerationReport>(
            r#"
            SELECT id, reporter_id, target_type, target_id, reason, status, moderator_notes,
                   resolved_by, resolved_at, created_at
            FROM moderation_reports
            ORDER BY created_at DESC
            LIMIT $1 OFFSET $2
            "#,
        )
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    }
}

pub async fn resolve_report(
    pool: &PgPool,
    report_id: Uuid,
    resolved_by: Uuid,
    status: ReportStatus,
    notes: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        r#"
        UPDATE moderation_reports
        SET status = $1, resolved_by = $2, resolved_at = NOW(), moderator_notes = $3
        WHERE id = $4
        "#,
    )
    .bind(status)
    .bind(resolved_by)
    .bind(notes)
    .bind(report_id)
    .execute(pool)
    .await?;

    Ok(res.rows_affected() > 0)
}

pub async fn list_users_for_admin(
    pool: &PgPool,
    search: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<User>, sqlx::Error> {
    let clean_search = search.map(|s| s.trim()).filter(|s| !s.is_empty());

    if let Some(term) = clean_search {
        // Escape SQL LIKE/ILIKE special characters: \, %, _
        let escaped = term
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{}%", escaped);

        sqlx::query_as::<_, User>(
            r#"
            SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
                   country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled,
                   reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
            FROM users
            WHERE id != '00000000-0000-0000-0000-000000000000'
              AND (username ILIKE $1 OR email ILIKE $1)
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(pattern)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as::<_, User>(
            r#"
            SELECT id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled,
               country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled,
               reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
            FROM users
            WHERE id != '00000000-0000-0000-0000-000000000000'
            ORDER BY created_at DESC
            LIMIT $1 OFFSET $2
            "#,
        )
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await
    }
}

pub async fn get_moderation_stats(pool: &PgPool) -> Result<ModerationStats, sqlx::Error> {
    let (pending_reports, investigating_reports, resolved_reports): (i64, i64, i64) =
        sqlx::query_as(
            r#"
            SELECT
                COALESCE(COUNT(*) FILTER (WHERE status = 'pending'), 0) AS pending_reports,
                COALESCE(COUNT(*) FILTER (WHERE status = 'investigating'), 0) AS investigating_reports,
                COALESCE(COUNT(*) FILTER (WHERE status = 'resolved'), 0) AS resolved_reports
            FROM moderation_reports
            "#,
        )
        .fetch_one(pool)
        .await?;

    let (total_banned_users, total_staff_users): (i64, i64) = sqlx::query_as(
        r#"
        SELECT
            COALESCE(COUNT(*) FILTER (WHERE status = 'banned' AND id != '00000000-0000-0000-0000-000000000000'), 0) AS total_banned_users,
            COALESCE(COUNT(*) FILTER (WHERE role IN ('moderator', 'admin') AND id != '00000000-0000-0000-0000-000000000000'), 0) AS total_staff_users
        FROM users
        "#,
    )
    .fetch_one(pool)
    .await?;

    Ok(ModerationStats {
        pending_reports,
        investigating_reports,
        resolved_reports,
        total_banned_users,
        total_staff_users,
    })
}
