use crate::state::AppState;
use shared::{
    content::sanitize_html,
    models::{CreateUserReportRequest, ReportCategory, ReportTarget, User, UserReport},
    AppError, AppResult, BackgroundJob,
};
use std::time::Duration;
use uuid::Uuid;
use validator::Validate;

async fn verify_turnstile_token(state: &AppState, token: Option<&str>) -> AppResult<()> {
    let secret = match &state.config().turnstile_secret_key {
        Some(s) if !s.trim().is_empty() => s.trim(),
        _ => return Ok(()),
    };

    let response_token = token
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            AppError::ValidationError(
                "Please complete the Cloudflare Turnstile security check.".to_string(),
            )
        })?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let resp = client
        .post(&state.config().turnstile_verify_url)
        .form(&[("secret", secret), ("response", response_token)])
        .send()
        .await
        .map_err(|_| {
            AppError::ValidationError(
                "Unable to verify security captcha at this time. Please try again.".to_string(),
            )
        })?;

    let json_val: serde_json::Value = resp.json().await.unwrap_or_default();
    if json_val.get("success").and_then(|v| v.as_bool()) != Some(true) {
        return Err(AppError::ValidationError(
            "Security captcha verification failed. Please try again.".to_string(),
        ));
    }

    Ok(())
}

fn extract_internal_work_slug_from_url(url: &str) -> Option<&str> {
    let (_, after_works) = url.split_once("/works/")?;
    let slug = after_works
        .split(['/', '?', '#'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(slug)
}

async fn resolve_plagiarism_source(
    state: &AppState,
    req: &CreateUserReportRequest,
) -> AppResult<(Option<Uuid>, Option<String>, Option<String>)> {
    let target_work_id: Option<Uuid> = match req.target_type {
        ReportTarget::Work => Some(req.target_entity_id),
        ReportTarget::Chapter => sqlx::query_scalar("SELECT work_id FROM chapters WHERE id = $1")
            .bind(req.target_entity_id)
            .fetch_optional(state.db())
            .await
            .map_err(AppError::DatabaseError)?,
        _ => None,
    };

    if let Some(source_work_id) = req.plagiarism_source_work_id {
        if Some(source_work_id) == target_work_id {
            return Err(AppError::BadRequest(
                "You cannot select the same story being reported as the original source."
                    .to_string(),
            ));
        }

        let row: Option<(String, String)> =
            sqlx::query_as("SELECT title::text, slug FROM works WHERE id = $1")
                .bind(source_work_id)
                .fetch_optional(state.db())
                .await
                .map_err(AppError::DatabaseError)?;

        let (src_title, src_slug) = row.ok_or_else(|| {
            AppError::NotFound(format!(
                "Selected original work '{}' not found",
                source_work_id
            ))
        })?;

        let canonical_url = format!("{}/works/{}", state.config().base_url, src_slug);
        let label = format!("\"{}\" ({}) — {}", src_title, source_work_id, canonical_url);
        return Ok((Some(source_work_id), Some(canonical_url), Some(label)));
    }

    if let Some(raw_url) = req
        .plagiarism_source_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !raw_url.starts_with("http://") && !raw_url.starts_with("https://") {
            return Err(AppError::ValidationError(
                "Original story link must be a valid http:// or https:// URL.".to_string(),
            ));
        }

        // If the pasted URL points to a work on FF2K, resolve its work_id as well
        if let Some(slug) = extract_internal_work_slug_from_url(raw_url) {
            let internal_row: Option<(Uuid, String, String)> =
                sqlx::query_as("SELECT id, title::text, slug FROM works WHERE slug = $1")
                    .bind(slug)
                    .fetch_optional(state.db())
                    .await
                    .map_err(AppError::DatabaseError)?;

            if let Some((src_id, src_title, src_slug)) = internal_row {
                if Some(src_id) == target_work_id {
                    return Err(AppError::BadRequest(
                        "You cannot link the same story being reported as the original source."
                            .to_string(),
                    ));
                }
                let canonical_url = format!("{}/works/{}", state.config().base_url, src_slug);
                let label = format!("\"{}\" ({}) — {}", src_title, src_id, canonical_url);
                return Ok((Some(src_id), Some(canonical_url), Some(label)));
            }
        }

        let clean_url = raw_url.to_string();
        return Ok((None, Some(clean_url.clone()), Some(clean_url)));
    }

    if req.category == ReportCategory::Plagiarism {
        return Err(AppError::ValidationError(
            "Plagiarism reports must include either an original FF2K story or an external source URL."
                .to_string(),
        ));
    }

    Ok((None, None, None))
}

pub async fn create_user_report(
    state: &AppState,
    reporter: &User,
    req: CreateUserReportRequest,
) -> AppResult<UserReport> {
    req.validate()
        .map_err(|e| AppError::ValidationError(e.to_string()))?;

    verify_turnstile_token(state, req.cf_turnstile_response.as_deref()).await?;

    if req.target_type == ReportTarget::User && req.target_entity_id == reporter.id {
        return Err(AppError::BadRequest(
            "You cannot submit a report against your own profile.".to_string(),
        ));
    }

    let (plagiarism_source_work_id, plagiarism_source_url, plagiarism_source_label) =
        resolve_plagiarism_source(state, &req).await?;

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
    let content_snapshot = capture_content_snapshot(
        state,
        req.target_type,
        req.target_entity_id,
        plagiarism_source_label.as_deref(),
    )
    .await?;

    let clean_details = req
        .details
        .as_deref()
        .map(|d| sanitize_html(d.trim()))
        .filter(|d| !d.is_empty());

    let report_res = sqlx::query_as::<_, UserReport>(
        r#"
        INSERT INTO user_reports (
            reporter_id, target_type, target_entity_id, category, details,
            content_snapshot, status, plagiarism_source_work_id, plagiarism_source_url
        )
        VALUES ($1, $2, $3, $4, $5, $6, 'open', $7, $8)
        RETURNING id, reporter_id, target_type, target_entity_id, category, details,
                  content_snapshot, status, external_ticket_id,
                  plagiarism_source_work_id, plagiarism_source_url,
                  resolved_at, created_at, updated_at
        "#,
    )
    .bind(reporter.id)
    .bind(req.target_type)
    .bind(req.target_entity_id)
    .bind(req.category)
    .bind(clean_details)
    .bind(content_snapshot)
    .bind(plagiarism_source_work_id)
    .bind(plagiarism_source_url)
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
               content_snapshot, status, external_ticket_id,
               plagiarism_source_work_id, plagiarism_source_url,
               resolved_at, created_at, updated_at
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
    plagiarism_source_label: Option<&str>,
) -> AppResult<String> {
    let base_url = &state.config().base_url;
    let source_line = plagiarism_source_label
        .map(|s| format!("Claimed Original Source: {}\n", s))
        .unwrap_or_default();

    match target_type {
        ReportTarget::Work => {
            #[allow(clippy::type_complexity)]
            let work_row: Option<(
                String,
                String,
                String,
                Option<String>,
                String,
                String,
            )> = sqlx::query_as(
                r#"
                SELECT title::text, slug, summary, authors_note, rating::text, language
                FROM works
                WHERE id = $1
                "#,
            )
            .bind(target_entity_id)
            .fetch_optional(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

            let (title, slug, summary, authors_note, rating, language) =
                work_row.ok_or_else(|| {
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

            let reported_url = format!("{}/works/{}", base_url, slug);

            Ok(format!(
                "=== WORK SNAPSHOT ===\nWork ID: {}\nReported URL: {}\n{}Title: {}\nAuthors: {}\nRating: {}\nLanguage: {}\nSummary:\n{}\nAuthor's Note:\n{}",
                target_entity_id,
                reported_url,
                source_line,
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
                String,
            )> = sqlx::query_as(
                r#"
                SELECT c.work_id, c.sequence_number, c.title, c.s3_blob_path,
                       c.authors_note_before, c.authors_note_after, w.title::text, w.slug
                FROM chapters c
                JOIN works w ON c.work_id = w.id
                WHERE c.id = $1
                "#,
            )
            .bind(target_entity_id)
            .fetch_optional(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

            let (work_id, seq, ch_title, s3_path, note_before, note_after, work_title, work_slug) =
                chapter_row.ok_or_else(|| {
                    AppError::NotFound(format!("Target chapter '{}' not found", target_entity_id))
                })?;

            let chapter_html = state
                .storage()
                .fetch_chapter_html(&s3_path)
                .await
                .unwrap_or_else(|_| "[Chapter S3 blob unavailable at snapshot time]".to_string());

            let story_url = format!("{}/works/{}", base_url, work_slug);
            let chapter_url = format!("{}/works/{}/chapters/{}", base_url, work_slug, seq);

            Ok(format!(
                "=== CHAPTER SNAPSHOT ===\nChapter ID: {}\nWork ID: {}\nReported URL: {}\nStory URL: {}\n{}Work Title: {}\nChapter {}: {}\nNote Before: {}\nNote After: {}\n--- Body ---\n{}",
                target_entity_id,
                work_id,
                chapter_url,
                story_url,
                source_line,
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
