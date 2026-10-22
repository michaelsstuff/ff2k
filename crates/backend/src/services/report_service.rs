use crate::state::AppState;
use shared::{
    content::sanitize_html,
    models::{CreateUserReportRequest, ReportTarget, User, UserReport},
    AppError, AppResult, BackgroundJob,
};
use uuid::Uuid;
use validator::Validate;

pub async fn create_user_report(
    state: &AppState,
    reporter: &User,
    req: CreateUserReportRequest,
) -> AppResult<UserReport> {
    req.validate()
        .map_err(|e| AppError::ValidationError(e.to_string()))?;

    if req.target_type == ReportTarget::User && req.target_entity_id == reporter.id {
        return Err(AppError::BadRequest(
            "You cannot submit a report against your own profile.".to_string(),
        ));
    }

    // Check for duplicate open report from the same user for the same entity
    let existing_open: bool = sqlx::query_scalar(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM user_reports
            WHERE reporter_id = $1
              AND target_type = $2
              AND target_entity_id = $3
              AND status = 'open'
        )
        "#,
    )
    .bind(reporter.id)
    .bind(req.target_type)
    .bind(req.target_entity_id)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    if existing_open {
        return Err(AppError::ValidationError(
            "You already have an open report for this item.".to_string(),
        ));
    }

    // Capture an immutable text snapshot of the target content at the exact moment of reporting
    let content_snapshot =
        capture_content_snapshot(state, req.target_type, req.target_entity_id).await?;

    let clean_details = req
        .details
        .as_deref()
        .map(|d| sanitize_html(d.trim()))
        .filter(|d| !d.is_empty());

    let report_res = sqlx::query_as::<_, UserReport>(
        r#"
        INSERT INTO user_reports (
            reporter_id, target_type, target_entity_id, category, details, content_snapshot, status
        )
        VALUES ($1, $2, $3, $4, $5, $6, 'open')
        RETURNING id, reporter_id, target_type, target_entity_id, category, details,
                  content_snapshot, status, external_ticket_id, resolved_at, created_at, updated_at
        "#,
    )
    .bind(reporter.id)
    .bind(req.target_type)
    .bind(req.target_entity_id)
    .bind(req.category)
    .bind(clean_details)
    .bind(content_snapshot)
    .fetch_one(state.db())
    .await;

    let report = match report_res {
        Ok(r) => r,
        Err(sqlx::Error::Database(db_err)) if db_err.code().as_deref() == Some("23505") => {
            return Err(AppError::ValidationError(
                "You already have an open report for this item.".to_string(),
            ));
        }
        Err(e) => return Err(AppError::DatabaseError(e)),
    };

    // Immediately dispatch background job to create external helpdesk ticket
    if let Err(e) = state
        .dispatcher()
        .dispatch(BackgroundJob::CreateHelpdeskTicket {
            report_id: report.id,
        })
        .await
    {
        tracing::warn!(
            "Failed to enqueue CreateHelpdeskTicket job for report {}: {:?}",
            report.id,
            e
        );
    }

    Ok(report)
}

pub async fn list_user_reports(state: &AppState, reporter_id: Uuid) -> AppResult<Vec<UserReport>> {
    let reports = sqlx::query_as::<_, UserReport>(
        r#"
        SELECT id, reporter_id, target_type, target_entity_id, category, details,
               content_snapshot, status, external_ticket_id, resolved_at, created_at, updated_at
        FROM user_reports
        WHERE reporter_id = $1
        ORDER BY created_at DESC
        LIMIT 100
        "#,
    )
    .bind(reporter_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(reports)
}

async fn capture_content_snapshot(
    state: &AppState,
    target_type: ReportTarget,
    target_entity_id: Uuid,
) -> AppResult<String> {
    match target_type {
        ReportTarget::Work => {
            let work_row: Option<(String, String, Option<String>, String, String)> =
                sqlx::query_as(
                    r#"
                SELECT title::text, summary, authors_note, rating::text, language
                FROM works
                WHERE id = $1
                "#,
                )
                .bind(target_entity_id)
                .fetch_optional(state.db())
                .await
                .map_err(AppError::DatabaseError)?;

            let (title, summary, authors_note, rating, language) = work_row.ok_or_else(|| {
                AppError::NotFound(format!("Target work '{}' not found", target_entity_id))
            })?;

            let authors: Vec<String> = sqlx::query_scalar(
                r#"
                SELECT u.username::text
                FROM work_authors wa
                JOIN users u ON wa.user_id = u.id
                WHERE wa.work_id = $1
                ORDER BY wa.is_owner DESC
                "#,
            )
            .bind(target_entity_id)
            .fetch_all(state.db())
            .await
            .unwrap_or_default();

            Ok(format!(
                "=== WORK SNAPSHOT ===\nWork ID: {}\nTitle: {}\nAuthors: {}\nRating: {}\nLanguage: {}\nSummary:\n{}\nAuthor's Note:\n{}",
                target_entity_id,
                title,
                if authors.is_empty() {
                    "Unknown".to_string()
                } else {
                    authors.join(", ")
                },
                rating,
                language,
                summary,
                authors_note.unwrap_or_else(|| "None".to_string())
            ))
        }
        ReportTarget::Chapter => {
            #[allow(clippy::type_complexity)]
            let chapter_row: Option<(
                Uuid,
                i32,
                String,
                String,
                Option<String>,
                Option<String>,
                String,
            )> = sqlx::query_as(
                r#"
                SELECT c.work_id, c.sequence_number, c.title, c.s3_blob_path,
                       c.authors_note_before, c.authors_note_after, w.title::text
                FROM chapters c
                JOIN works w ON c.work_id = w.id
                WHERE c.id = $1
                "#,
            )
            .bind(target_entity_id)
            .fetch_optional(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

            let (work_id, seq, ch_title, s3_path, note_before, note_after, work_title) =
                chapter_row.ok_or_else(|| {
                    AppError::NotFound(format!("Target chapter '{}' not found", target_entity_id))
                })?;

            let chapter_html = state
                .storage()
                .fetch_chapter_html(&s3_path)
                .await
                .unwrap_or_else(|_| "[Chapter S3 blob unavailable at snapshot time]".to_string());

            Ok(format!(
                "=== CHAPTER SNAPSHOT ===\nChapter ID: {}\nWork ID: {}\nWork Title: {}\nChapter {}: {}\nNote Before: {}\nNote After: {}\n--- Body ---\n{}",
                target_entity_id,
                work_id,
                work_title,
                seq,
                ch_title,
                note_before.unwrap_or_else(|| "None".to_string()),
                note_after.unwrap_or_else(|| "None".to_string()),
                chapter_html
            ))
        }
        ReportTarget::User => {
            let user_row: Option<(String, String, String, Option<String>)> = sqlx::query_as(
                r#"
                SELECT username::text, role::text, status::text, bio
                FROM users
                WHERE id = $1 AND id != '00000000-0000-0000-0000-000000000000'
                "#,
            )
            .bind(target_entity_id)
            .fetch_optional(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

            let (username, role, status, bio) = user_row.ok_or_else(|| {
                AppError::NotFound(format!("Target user '{}' not found", target_entity_id))
            })?;

            Ok(format!(
                "=== USER PROFILE SNAPSHOT ===\nUser ID: {}\nUsername: {}\nRole: {}\nStatus: {}\nBio:\n{}",
                target_entity_id,
                username,
                role,
                status,
                bio.unwrap_or_else(|| "None".to_string())
            ))
        }
        ReportTarget::Comment => {
            let comment_row: Option<(Uuid, String, String)> = sqlx::query_as(
                r#"
                SELECT c.work_id, COALESCE(u.username::text, 'Anonymous'), c.content
                FROM comments c
                LEFT JOIN users u ON c.user_id = u.id
                WHERE c.id = $1
                "#,
            )
            .bind(target_entity_id)
            .fetch_optional(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

            let (work_id, author_username, content) = comment_row.ok_or_else(|| {
                AppError::NotFound(format!("Target comment '{}' not found", target_entity_id))
            })?;

            Ok(format!(
                "=== COMMENT SNAPSHOT ===\nComment ID: {}\nWork ID: {}\nAuthor: {}\nContent:\n{}",
                target_entity_id, work_id, author_username, content
            ))
        }
    }
}
