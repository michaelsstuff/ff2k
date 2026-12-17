use crate::models::{
    ModerationActionType, ModerationAuditLog, ModerationAuditLogEntry, ModerationReport,
    ReportStatus, ReportTarget, ReporterHistorySummary, User, UserRole,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModerationStats {
    pub open_reports: i64,
    pub resolved_reports: i64,
    pub dismissed_reports: i64,
    pub total_banned_users: i64,
    pub total_staff_users: i64,
    pub total_audit_logs: i64,
}

pub async fn find_user_by_email(pool: &PgPool, email: &str) -> Result<Option<User>, sqlx::Error> {
    sqlx::query_as::<_, User>(
        r#"
        SELECT id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled,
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
        SELECT id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled,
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
            username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled,
            country_code, status, bio
        )
        VALUES ($1, $2, NOW(), 'admin', '1990-01-01', TRUE, TRUE, 'US', 'active', 'Platform Administrator (JIT Provisioned)')
        ON CONFLICT (email) DO UPDATE SET role = 'admin', email_verified_at = COALESCE(users.email_verified_at, NOW()), updated_at = NOW()
        RETURNING id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled,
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

/// Internal helper that inserts an immutable audit log record inside the active transaction.
/// If this insert fails, the caller's transaction rolls back automatically.
async fn insert_audit_log(
    tx: &mut Transaction<'_, Postgres>,
    actor_id: Uuid,
    target_user_id: Option<Uuid>,
    target_entity_id: Option<Uuid>,
    action_type: ModerationActionType,
    reason: &str,
    ticket_reference: Option<&str>,
) -> Result<ModerationAuditLog, sqlx::Error> {
    let clean_ticket = ticket_reference.map(|s| s.trim()).filter(|s| !s.is_empty());

    sqlx::query_as::<_, ModerationAuditLog>(
        r#"
        INSERT INTO moderation_audit_logs (
            actor_id, target_user_id, target_entity_id, action_type, reason, ticket_reference
        )
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id, actor_id, target_user_id, target_entity_id, action_type, reason, ticket_reference, created_at
        "#,
    )
    .bind(actor_id)
    .bind(target_user_id)
    .bind(target_entity_id)
    .bind(action_type)
    .bind(reason.trim())
    .bind(clean_ticket)
    .fetch_one(&mut **tx)
    .await
}

/// Atomically updates a user's role and appends a `role_change` record to `moderation_audit_logs`.
pub async fn update_user_role_tx(
    pool: &PgPool,
    actor_id: Uuid,
    target_user_id: Uuid,
    role: UserRole,
    reason: &str,
    ticket_reference: Option<&str>,
) -> Result<Option<ModerationAuditLog>, sqlx::Error> {
    if target_user_id.is_nil() {
        return Ok(None);
    }

    let mut tx = pool.begin().await?;

    let res = sqlx::query(
        "UPDATE users SET role = $1, updated_at = NOW() WHERE id = $2 AND id != '00000000-0000-0000-0000-000000000000'",
    )
    .bind(role)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(None);
    }

    let audit_log = insert_audit_log(
        &mut tx,
        actor_id,
        Some(target_user_id),
        Some(target_user_id),
        ModerationActionType::RoleChange,
        reason,
        ticket_reference,
    )
    .await?;

    tx.commit().await?;
    Ok(Some(audit_log))
}

/// Non-audited role update used only for internal system bootstrap (e.g., super-admin env sync).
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

/// Atomically dismisses a report (False Claim / Dismiss macro), updating `user_reports`
/// to `dismissed` and writing a `dismiss_report` audit record.
pub async fn dismiss_report_tx(
    pool: &PgPool,
    actor_id: Uuid,
    report_id: Uuid,
    reason: &str,
    ticket_reference: Option<&str>,
) -> Result<Option<ModerationAuditLog>, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let clean_ticket = ticket_reference.map(|s| s.trim()).filter(|s| !s.is_empty());

    let row_opt: Option<(ReportTarget, Uuid)> = sqlx::query_as(
        r#"
        UPDATE user_reports
        SET status = 'dismissed',
            resolved_at = NOW(),
            updated_at = NOW(),
            external_ticket_id = COALESCE($1, external_ticket_id)
        WHERE id = $2
        RETURNING target_type, target_entity_id
        "#,
    )
    .bind(clean_ticket)
    .bind(report_id)
    .fetch_optional(&mut *tx)
    .await?;

    let (target_type, target_entity_id) = match row_opt {
        Some(pair) => pair,
        None => {
            tx.rollback().await?;
            return Ok(None);
        }
    };

    let target_user_id = resolve_target_owner_tx(&mut tx, target_type, target_entity_id).await?;

    let audit_log = insert_audit_log(
        &mut tx,
        actor_id,
        target_user_id,
        Some(target_entity_id),
        ModerationActionType::DismissReport,
        reason,
        ticket_reference,
    )
    .await?;

    tx.commit().await?;
    Ok(Some(audit_log))
}

/// Atomically quarantines/soft-deletes reported content (Content Removal / Positive Match macro),
/// notifies the author(s), marks associated open reports as `resolved`, and writes a
/// `quarantine_work` audit log record.
pub async fn quarantine_content_tx(
    pool: &PgPool,
    actor_id: Uuid,
    report_id: Option<Uuid>,
    explicit_target: Option<(ReportTarget, Uuid)>,
    reason: &str,
    ticket_reference: Option<&str>,
) -> Result<Option<ModerationAuditLog>, sqlx::Error> {
    let mut tx = pool.begin().await?;

    let clean_ticket = ticket_reference.map(|s| s.trim()).filter(|s| !s.is_empty());

    let (target_type, target_entity_id) = if let Some(report_uuid) = report_id {
        let row_opt: Option<(ReportTarget, Uuid)> = sqlx::query_as(
            r#"
            UPDATE user_reports
            SET status = 'resolved',
                resolved_at = NOW(),
                updated_at = NOW(),
                external_ticket_id = COALESCE($1, external_ticket_id)
            WHERE id = $2
            RETURNING target_type, target_entity_id
            "#,
        )
        .bind(clean_ticket)
        .bind(report_uuid)
        .fetch_optional(&mut *tx)
        .await?;

        match row_opt.or(explicit_target) {
            Some(pair) => pair,
            None => {
                tx.rollback().await?;
                return Ok(None);
            }
        }
    } else if let Some(pair) = explicit_target {
        pair
    } else {
        tx.rollback().await?;
        return Ok(None);
    };

    // Also resolve any other open duplicate/clustered reports for the same entity
    sqlx::query(
        r#"
        UPDATE user_reports
        SET status = 'resolved',
            resolved_at = NOW(),
            updated_at = NOW(),
            external_ticket_id = COALESCE($1, external_ticket_id)
        WHERE target_type = $2 AND target_entity_id = $3 AND status = 'open'
        "#,
    )
    .bind(clean_ticket)
    .bind(target_type)
    .bind(target_entity_id)
    .execute(&mut *tx)
    .await?;

    let mut author_ids: Vec<Uuid> = Vec::new();

    match target_type {
        ReportTarget::Work => {
            sqlx::query(
                "UPDATE works SET status = 'held_for_review', updated_at = NOW() WHERE id = $1",
            )
            .bind(target_entity_id)
            .execute(&mut *tx)
            .await?;

            author_ids = sqlx::query_scalar(
                "SELECT user_id FROM work_authors WHERE work_id = $1 AND status = 'accepted'",
            )
            .bind(target_entity_id)
            .fetch_all(&mut *tx)
            .await?;
        }
        ReportTarget::Chapter => {
            let work_id_opt: Option<Uuid> = sqlx::query_scalar(
                r#"
                UPDATE chapters
                SET is_quarantined = TRUE, published_at = NULL, updated_at = NOW()
                WHERE id = $1
                RETURNING work_id
                "#,
            )
            .bind(target_entity_id)
            .fetch_optional(&mut *tx)
            .await?;

            if let Some(work_id) = work_id_opt {
                author_ids = sqlx::query_scalar(
                    "SELECT user_id FROM work_authors WHERE work_id = $1 AND status = 'accepted'",
                )
                .bind(work_id)
                .fetch_all(&mut *tx)
                .await?;
            }
        }
        ReportTarget::Comment => {
            let comment_user_opt: Option<Uuid> = sqlx::query_scalar(
                r#"
                UPDATE comments
                SET is_deleted = TRUE, updated_at = NOW()
                WHERE id = $1
                RETURNING user_id
                "#,
            )
            .bind(target_entity_id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();

            if let Some(uid) = comment_user_opt {
                author_ids.push(uid);
            }
        }
        ReportTarget::User => {
            sqlx::query(
                "UPDATE users SET status = 'suspended', updated_at = NOW() WHERE id = $1 AND id != '00000000-0000-0000-0000-000000000000'",
            )
            .bind(target_entity_id)
            .execute(&mut *tx)
            .await?;
            author_ids.push(target_entity_id);
        }
    }

    // Notify affected authors transactionally
    for author_id in &author_ids {
        if !author_id.is_nil() {
            sqlx::query(
                r#"
                INSERT INTO author_moderation_notices (
                    author_id, target_type, target_entity_id, reason, ticket_reference
                )
                VALUES ($1, $2, $3, $4, $5)
                "#,
            )
            .bind(author_id)
            .bind(target_type)
            .bind(target_entity_id)
            .bind(reason.trim())
            .bind(clean_ticket)
            .execute(&mut *tx)
            .await?;
        }
    }

    let primary_target_user = author_ids.first().copied();

    let audit_log = insert_audit_log(
        &mut tx,
        actor_id,
        primary_target_user,
        Some(target_entity_id),
        ModerationActionType::QuarantineWork,
        reason,
        ticket_reference,
    )
    .await?;

    tx.commit().await?;
    Ok(Some(audit_log))
}

async fn suspend_and_hash_user_identity(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    target_user_id: Uuid,
    reason: &str,
    pepper: &str,
) -> Result<bool, sqlx::Error> {
    let user_row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT email FROM users WHERE id = $1 AND id != '00000000-0000-0000-0000-000000000000'",
    )
    .bind(target_user_id)
    .fetch_optional(&mut **tx)
    .await?;

    let email = match user_row {
        Some((email_opt,)) => email_opt,
        None => return Ok(false),
    };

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
        .bind(reason.trim())
        .execute(&mut **tx)
        .await?;
    }

    let provider_subs: Vec<String> = sqlx::query_scalar(
        "SELECT provider_sub_id FROM user_identities WHERE user_id = $1 AND provider_sub_id IS NOT NULL",
    )
    .bind(target_user_id)
    .fetch_all(&mut **tx)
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
        .bind(reason.trim())
        .execute(&mut **tx)
        .await?;
    }

    sqlx::query(
        "UPDATE users SET status = 'banned', updated_at = NOW() WHERE id = $1 AND id != '00000000-0000-0000-0000-000000000000'",
    )
    .bind(target_user_id)
    .execute(&mut **tx)
    .await?;

    sqlx::query("DELETE FROM personal_access_tokens WHERE user_id = $1")
        .bind(target_user_id)
        .execute(&mut **tx)
        .await?;

    Ok(true)
}

/// Atomically executes the standard "Ban User" action (preserving works, chapters, and comments):
/// 1. Suspends/bans the offending user account (`status = 'banned'`).
/// 2. Computes their peppered identity hash (email + OAuth `sub` IDs) into `banned_identity_hashes`.
/// 3. Revokes all active personal access tokens.
/// 4. Marks open profile-level reports against the user (`target_type = 'user'`) as `resolved`.
/// 5. Inserts an immutable `ban_user` record into `moderation_audit_logs`.
pub async fn ban_user_tx(
    pool: &PgPool,
    actor_id: Uuid,
    target_user_id: Uuid,
    reason: &str,
    ticket_reference: Option<&str>,
    pepper: &str,
) -> Result<Option<ModerationAuditLog>, sqlx::Error> {
    if target_user_id.is_nil() {
        return Ok(None);
    }

    let mut tx = pool.begin().await?;

    if !suspend_and_hash_user_identity(&mut tx, target_user_id, reason, pepper).await? {
        tx.rollback().await?;
        return Ok(None);
    }

    let clean_ticket = ticket_reference.map(|s| s.trim()).filter(|s| !s.is_empty());

    // Mark open user-profile reports as resolved, leaving works/chapters/comments untouched
    sqlx::query(
        r#"
        UPDATE user_reports
        SET status = 'resolved',
            resolved_at = NOW(),
            updated_at = NOW(),
            external_ticket_id = COALESCE($2, external_ticket_id)
        WHERE status = 'open'
          AND target_type = 'user'
          AND target_entity_id = $1
        "#,
    )
    .bind(target_user_id)
    .bind(clean_ticket)
    .execute(&mut *tx)
    .await?;

    let audit_log = insert_audit_log(
        &mut tx,
        actor_id,
        Some(target_user_id),
        Some(target_user_id),
        ModerationActionType::BanUser,
        reason,
        ticket_reference,
    )
    .await?;

    tx.commit().await?;
    Ok(Some(audit_log))
}

/// Atomically executes the "Ban & Nuke User" macro / action:
/// 1. Suspends/bans the offending user account (`status = 'banned'`).
/// 2. Computes their peppered identity hash (email + OAuth `sub` IDs) into `banned_identity_hashes`.
/// 3. Revokes all active personal access tokens.
/// 4. Soft-deletes/quarantines all their authored works, chapters, and comments.
/// 5. Marks all open reports associated with the user or their content as `resolved`.
/// 6. Inserts an immutable `ban_and_nuke_user` record into `moderation_audit_logs`.
pub async fn ban_and_nuke_user_tx(
    pool: &PgPool,
    actor_id: Uuid,
    target_user_id: Uuid,
    reason: &str,
    ticket_reference: Option<&str>,
    pepper: &str,
) -> Result<Option<ModerationAuditLog>, sqlx::Error> {
    if target_user_id.is_nil() {
        return Ok(None);
    }

    let mut tx = pool.begin().await?;

    if !suspend_and_hash_user_identity(&mut tx, target_user_id, reason, pepper).await? {
        tx.rollback().await?;
        return Ok(None);
    }

    // Soft-delete / quarantine all works and chapters authored by the banned user
    sqlx::query(
        r#"
        UPDATE works
        SET status = 'held_for_review', updated_at = NOW()
        WHERE id IN (SELECT work_id FROM work_authors WHERE user_id = $1)
        "#,
    )
    .bind(target_user_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        UPDATE chapters
        SET is_quarantined = TRUE, published_at = NULL, updated_at = NOW()
        WHERE work_id IN (SELECT work_id FROM work_authors WHERE user_id = $1)
        "#,
    )
    .bind(target_user_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query("UPDATE comments SET is_deleted = TRUE, updated_at = NOW() WHERE user_id = $1")
        .bind(target_user_id)
        .execute(&mut *tx)
        .await?;

    let clean_ticket = ticket_reference.map(|s| s.trim()).filter(|s| !s.is_empty());

    // Mark all associated open reports as resolved
    sqlx::query(
        r#"
        UPDATE user_reports
        SET status = 'resolved',
            resolved_at = NOW(),
            updated_at = NOW(),
            external_ticket_id = COALESCE($2, external_ticket_id)
        WHERE status = 'open'
          AND (
              (target_type = 'user' AND target_entity_id = $1)
              OR (target_type = 'work' AND target_entity_id IN (SELECT work_id FROM work_authors WHERE user_id = $1))
              OR (target_type = 'chapter' AND target_entity_id IN (
                  SELECT c.id FROM chapters c JOIN work_authors wa ON c.work_id = wa.work_id WHERE wa.user_id = $1
              ))
              OR (target_type = 'comment' AND target_entity_id IN (SELECT id FROM comments WHERE user_id = $1))
          )
        "#,
    )
    .bind(target_user_id)
    .bind(clean_ticket)
    .execute(&mut *tx)
    .await?;

    let audit_log = insert_audit_log(
        &mut tx,
        actor_id,
        Some(target_user_id),
        Some(target_user_id),
        ModerationActionType::BanAndNukeUser,
        reason,
        ticket_reference,
    )
    .await?;

    tx.commit().await?;
    Ok(Some(audit_log))
}

/// Atomically overrides/reverts a user ban:
/// 1. Restores the user's status to `'active'`.
/// 2. Removes their computed peppered hashes from `banned_identity_hashes`.
/// 3. Inserts an immutable `unban_user` record into `moderation_audit_logs`.
pub async fn unban_user_tx(
    pool: &PgPool,
    actor_id: Uuid,
    target_user_id: Uuid,
    reason: &str,
    ticket_reference: Option<&str>,
    pepper: &str,
) -> Result<Option<ModerationAuditLog>, sqlx::Error> {
    if target_user_id.is_nil() {
        return Ok(None);
    }

    let mut tx = pool.begin().await?;

    let user_row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT email FROM users WHERE id = $1 AND id != '00000000-0000-0000-0000-000000000000'",
    )
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let email = match user_row {
        Some((email_opt,)) => email_opt,
        None => {
            tx.rollback().await?;
            return Ok(None);
        }
    };

    if let Some(email) = email {
        let ban_hash = crate::crypto::hash_identity_peppered(&email, pepper);
        sqlx::query("DELETE FROM banned_identity_hashes WHERE identity_hash = $1")
            .bind(ban_hash)
            .execute(&mut *tx)
            .await?;
    }

    let provider_subs: Vec<String> = sqlx::query_scalar(
        "SELECT provider_sub_id FROM user_identities WHERE user_id = $1 AND provider_sub_id IS NOT NULL",
    )
    .bind(target_user_id)
    .fetch_all(&mut *tx)
    .await?;

    for sub_id in provider_subs {
        let ban_hash = crate::crypto::hash_identity_peppered(&sub_id, pepper);
        sqlx::query("DELETE FROM banned_identity_hashes WHERE identity_hash = $1")
            .bind(ban_hash)
            .execute(&mut *tx)
            .await?;
    }

    sqlx::query(
        "UPDATE users SET status = 'active', updated_at = NOW() WHERE id = $1 AND id != '00000000-0000-0000-0000-000000000000'",
    )
    .bind(target_user_id)
    .execute(&mut *tx)
    .await?;

    let audit_log = insert_audit_log(
        &mut tx,
        actor_id,
        Some(target_user_id),
        Some(target_user_id),
        ModerationActionType::UnbanUser,
        reason,
        ticket_reference,
    )
    .await?;

    tx.commit().await?;
    Ok(Some(audit_log))
}

async fn resolve_target_owner_tx(
    tx: &mut Transaction<'_, Postgres>,
    target_type: ReportTarget,
    target_entity_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    match target_type {
        ReportTarget::User => Ok(Some(target_entity_id)),
        ReportTarget::Work => sqlx::query_scalar(
            "SELECT user_id FROM work_authors WHERE work_id = $1 ORDER BY is_owner DESC LIMIT 1",
        )
        .bind(target_entity_id)
        .fetch_optional(&mut **tx)
        .await,
        ReportTarget::Chapter => {
            sqlx::query_scalar(
                r#"
                SELECT wa.user_id
                FROM chapters c
                JOIN work_authors wa ON c.work_id = wa.work_id
                WHERE c.id = $1
                ORDER BY wa.is_owner DESC
                LIMIT 1
                "#,
            )
            .bind(target_entity_id)
            .fetch_optional(&mut **tx)
            .await
        }
        ReportTarget::Comment => {
            let res: Option<Option<Uuid>> =
                sqlx::query_scalar("SELECT user_id FROM comments WHERE id = $1")
                    .bind(target_entity_id)
                    .fetch_optional(&mut **tx)
                    .await?;
            Ok(res.flatten())
        }
    }
}

pub async fn list_audit_logs(
    pool: &PgPool,
    action_type: Option<ModerationActionType>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ModerationAuditLogEntry>, sqlx::Error> {
    sqlx::query_as::<_, ModerationAuditLogEntry>(
        r#"
        SELECT
            mal.id,
            mal.actor_id,
            actor.username AS actor_username,
            actor.email AS actor_email,
            mal.target_user_id,
            target_u.username AS target_username,
            mal.target_entity_id,
            COALESCE(
                w.title::text,
                CASE
                    WHEN c.id IS NOT NULL AND cw.title IS NOT NULL
                        THEN cw.title::text || ' — Ch. ' || c.sequence_number::text || ': ' || c.title::text
                    WHEN c.id IS NOT NULL
                        THEN 'Ch. ' || c.sequence_number::text || ': ' || c.title::text
                    ELSE NULL
                END
            ) AS target_entity_label,
            mal.action_type,
            mal.reason,
            mal.ticket_reference,
            mal.created_at
        FROM moderation_audit_logs mal
        JOIN users actor ON mal.actor_id = actor.id
        LEFT JOIN users target_u ON mal.target_user_id = target_u.id
        LEFT JOIN works w ON mal.target_entity_id = w.id
        LEFT JOIN chapters c ON mal.target_entity_id = c.id
        LEFT JOIN works cw ON c.work_id = cw.id
        WHERE ($1::moderation_action_type IS NULL OR mal.action_type = $1)
        ORDER BY mal.created_at DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(action_type)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
}

pub async fn list_user_reports_for_admin(
    pool: &PgPool,
    status: Option<crate::models::UserReportStatus>,
    limit: i64,
    offset: i64,
) -> Result<Vec<crate::models::AdminUserReportEntry>, sqlx::Error> {
    sqlx::query_as::<_, crate::models::AdminUserReportEntry>(
        r#"
        SELECT
            ur.id,
            ur.reporter_id,
            reporter.username AS reporter_username,
            reporter.email AS reporter_email,
            ur.target_type,
            ur.target_entity_id,
            COALESCE(
                w.title::text,
                CASE
                    WHEN c.id IS NOT NULL AND cw.title IS NOT NULL
                        THEN cw.title::text || ' — Ch. ' || c.sequence_number::text || ': ' || c.title::text
                    WHEN c.id IS NOT NULL
                        THEN 'Ch. ' || c.sequence_number::text || ': ' || c.title::text
                    ELSE NULL
                END,
                target_u.username
            ) AS target_entity_label,
            ur.category,
            ur.details,
            ur.plagiarism_source_url,
            ur.content_snapshot,
            ur.status,
            ur.external_ticket_id,
            ur.resolved_at,
            ur.created_at
        FROM user_reports ur
        JOIN users reporter ON ur.reporter_id = reporter.id
        LEFT JOIN works w ON ur.target_entity_id = w.id AND ur.target_type = 'work'
        LEFT JOIN chapters c ON ur.target_entity_id = c.id AND ur.target_type = 'chapter'
        LEFT JOIN works cw ON c.work_id = cw.id
        LEFT JOIN users target_u ON ur.target_entity_id = target_u.id AND ur.target_type = 'user'
        WHERE ($1::user_report_status IS NULL OR ur.status = $1)
        ORDER BY ur.created_at DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(status)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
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

pub async fn count_users_for_admin(
    pool: &PgPool,
    search: Option<&str>,
) -> Result<i64, sqlx::Error> {
    let clean_search = search.map(|s| s.trim()).filter(|s| !s.is_empty());

    if let Some(term) = clean_search {
        let escaped = term
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{}%", escaped);

        sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM users
            WHERE id != '00000000-0000-0000-0000-000000000000'
              AND (username ILIKE $1 OR email ILIKE $1)
            "#,
        )
        .bind(pattern)
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_scalar(
            r#"
            SELECT COUNT(*)
            FROM users
            WHERE id != '00000000-0000-0000-0000-000000000000'
            "#,
        )
        .fetch_one(pool)
        .await
    }
}

pub async fn list_users_for_admin(
    pool: &PgPool,
    search: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<User>, sqlx::Error> {
    let clean_search = search.map(|s| s.trim()).filter(|s| !s.is_empty());

    if let Some(term) = clean_search {
        let escaped = term
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{}%", escaped);

        sqlx::query_as::<_, User>(
            r#"
            SELECT id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled,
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
            SELECT id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled,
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
    let (open_reports, resolved_reports, dismissed_reports): (i64, i64, i64) = sqlx::query_as(
        r#"
        SELECT
            COALESCE(COUNT(*) FILTER (WHERE status = 'open'), 0) AS open_reports,
            COALESCE(COUNT(*) FILTER (WHERE status = 'resolved'), 0) AS resolved_reports,
            COALESCE(COUNT(*) FILTER (WHERE status = 'dismissed'), 0) AS dismissed_reports
        FROM user_reports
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

    let total_audit_logs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM moderation_audit_logs")
        .fetch_one(pool)
        .await?;

    Ok(ModerationStats {
        open_reports,
        resolved_reports,
        dismissed_reports,
        total_banned_users,
        total_staff_users,
        total_audit_logs,
    })
}

pub async fn get_reporter_history_summary(
    pool: &PgPool,
    reporter_id: Uuid,
) -> Result<ReporterHistorySummary, sqlx::Error> {
    let reporter_username: String =
        sqlx::query_scalar("SELECT COALESCE(username::text, 'Unknown') FROM users WHERE id = $1")
            .bind(reporter_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or_else(|| "Unknown".to_string());

    #[allow(clippy::type_complexity)]
    let (
        total_reports,
        open_reports,
        resolved_reports,
        dismissed_reports,
        reports_last_24h,
        reports_last_7d,
    ): (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        r#"
        SELECT
            COUNT(*),
            COALESCE(COUNT(*) FILTER (WHERE status = 'open'), 0),
            COALESCE(COUNT(*) FILTER (WHERE status = 'resolved'), 0),
            COALESCE(COUNT(*) FILTER (WHERE status = 'dismissed'), 0),
            COALESCE(COUNT(*) FILTER (WHERE created_at >= NOW() - INTERVAL '24 hours'), 0),
            COALESCE(COUNT(*) FILTER (WHERE created_at >= NOW() - INTERVAL '7 days'), 0)
        FROM user_reports
        WHERE reporter_id = $1
        "#,
    )
    .bind(reporter_id)
    .fetch_one(pool)
    .await?;

    Ok(ReporterHistorySummary::compute(
        reporter_id,
        reporter_username,
        total_reports,
        open_reports,
        resolved_reports,
        dismissed_reports,
        reports_last_24h,
        reports_last_7d,
    ))
}

pub async fn get_reporter_summaries_for_users(
    pool: &PgPool,
    user_ids: &[Uuid],
) -> Result<HashMap<Uuid, ReporterHistorySummary>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }

    #[allow(clippy::type_complexity)]
    let rows: Vec<(Uuid, String, i64, i64, i64, i64, i64, i64)> = sqlx::query_as(
        r#"
        SELECT
            u.id,
            u.username::text,
            COUNT(ur.id) AS total_reports,
            COALESCE(COUNT(ur.id) FILTER (WHERE ur.status = 'open'), 0) AS open_reports,
            COALESCE(COUNT(ur.id) FILTER (WHERE ur.status = 'resolved'), 0) AS resolved_reports,
            COALESCE(COUNT(ur.id) FILTER (WHERE ur.status = 'dismissed'), 0) AS dismissed_reports,
            COALESCE(COUNT(ur.id) FILTER (WHERE ur.created_at >= NOW() - INTERVAL '24 hours'), 0) AS reports_last_24h,
            COALESCE(COUNT(ur.id) FILTER (WHERE ur.created_at >= NOW() - INTERVAL '7 days'), 0) AS reports_last_7d
        FROM users u
        LEFT JOIN user_reports ur ON ur.reporter_id = u.id
        WHERE u.id = ANY($1)
        GROUP BY u.id, u.username
        "#,
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;

    let mut map = HashMap::with_capacity(rows.len());
    for (uid, username, total, open, resolved, dismissed, last_24h, last_7d) in rows {
        map.insert(
            uid,
            ReporterHistorySummary::compute(
                uid, username, total, open, resolved, dismissed, last_24h, last_7d,
            ),
        );
    }

    Ok(map)
}
