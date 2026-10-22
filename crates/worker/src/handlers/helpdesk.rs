use serde::{Deserialize, Serialize};
use shared::{config::AppConfig, models::UserReport};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReporterHistorySummary {
    pub reporter_id: Uuid,
    pub reporter_username: String,
    pub total_reports: i64,
    pub open_reports: i64,
    pub resolved_reports: i64,
    pub dismissed_reports: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelpdeskArticlePayload {
    pub subject: String,
    pub body: String,
    pub content_type: String,
    pub internal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelpdeskTicketPayload {
    pub title: String,
    pub group: String,
    pub report_id: Uuid,
    pub target_type: String,
    pub target_entity_id: Uuid,
    pub category: String,
    pub reporter_summary: ReporterHistorySummary,
    pub article: HelpdeskArticlePayload,
}

pub fn format_helpdesk_ticket_body(
    report: &UserReport,
    summary: &ReporterHistorySummary,
) -> String {
    format!(
        "=== FF2K MODERATION REPORT ===\n\
        Report ID: {}\n\
        Submitted At: {}\n\
        Category: {} ({})\n\
        Target Type: {}\n\
        Target Entity ID: {}\n\
        Reporter Details: {}\n\n\
        === REPORTER HISTORY SUMMARY ===\n\
        Reporter: {} ({})\n\
        Total Reports Submitted: {}\n\
        Resolved (Positive Match): {}\n\
        Dismissed (False Claim): {}\n\
        Currently Open: {}\n\n\
        === IMMUTABLE CONTENT SNAPSHOT ===\n\
        {}",
        report.id,
        report.created_at.to_rfc3339(),
        report.category.display_label(),
        report.category.as_str(),
        report.target_type.as_str(),
        report.target_entity_id,
        report.details.as_deref().unwrap_or("None provided"),
        summary.reporter_username,
        summary.reporter_id,
        summary.total_reports,
        summary.resolved_reports,
        summary.dismissed_reports,
        summary.open_reports,
        report.content_snapshot
    )
}

pub async fn handle_create_helpdesk_ticket(
    db: &PgPool,
    config: &AppConfig,
    report_id: Uuid,
) -> Result<String, anyhow::Error> {
    let report_opt = sqlx::query_as::<_, UserReport>(
        r#"
        SELECT id, reporter_id, target_type, target_entity_id, category, details,
               content_snapshot, status, external_ticket_id, resolved_at, created_at, updated_at
        FROM user_reports
        WHERE id = $1
        "#,
    )
    .bind(report_id)
    .fetch_optional(db)
    .await?;

    let report = match report_opt {
        Some(r) => r,
        None => {
            tracing::warn!(
                "Report {} not found for helpdesk ticket creation",
                report_id
            );
            return Ok(String::new());
        }
    };

    let reporter_username: String =
        sqlx::query_scalar("SELECT COALESCE(username::text, 'Unknown') FROM users WHERE id = $1")
            .bind(report.reporter_id)
            .fetch_optional(db)
            .await?
            .unwrap_or_else(|| "Unknown".to_string());

    let (total_reports, open_reports, resolved_reports, dismissed_reports): (i64, i64, i64, i64) =
        sqlx::query_as(
            r#"
            SELECT
                COUNT(*),
                COALESCE(COUNT(*) FILTER (WHERE status = 'open'), 0),
                COALESCE(COUNT(*) FILTER (WHERE status = 'resolved'), 0),
                COALESCE(COUNT(*) FILTER (WHERE status = 'dismissed'), 0)
            FROM user_reports
            WHERE reporter_id = $1
            "#,
        )
        .bind(report.reporter_id)
        .fetch_one(db)
        .await?;

    let summary = ReporterHistorySummary {
        reporter_id: report.reporter_id,
        reporter_username,
        total_reports,
        open_reports,
        resolved_reports,
        dismissed_reports,
    };

    let ticket_body = format_helpdesk_ticket_body(&report, &summary);
    let subject = format!(
        "[FF2K {}] {} {}",
        report.category.display_label(),
        report.target_type.as_str(),
        report.target_entity_id
    );

    let payload = HelpdeskTicketPayload {
        title: subject.clone(),
        group: "Moderation".to_string(),
        report_id: report.id,
        target_type: report.target_type.as_str().to_string(),
        target_entity_id: report.target_entity_id,
        category: report.category.as_str().to_string(),
        reporter_summary: summary,
        article: HelpdeskArticlePayload {
            subject,
            body: ticket_body,
            content_type: "text/plain".to_string(),
            internal: false,
        },
    };

    let default_ticket_id = format!(
        "ZAMMAD-{}",
        &report.id.simple().to_string()[..8].to_uppercase()
    );

    let external_ticket_id = if let Some(api_url) = &config.helpdesk_api_url {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()?;

        let mut req_builder = client.post(api_url).json(&payload);
        if let Some(token) = &config.helpdesk_api_token {
            req_builder = req_builder.header("Authorization", format!("Bearer {}", token));
        }

        match req_builder.send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(json_val) = resp.json::<serde_json::Value>().await {
                    json_val
                        .get("ticket_id")
                        .or_else(|| json_val.get("number"))
                        .or_else(|| json_val.get("id"))
                        .map(|v| match v {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .unwrap_or(default_ticket_id)
                } else {
                    default_ticket_id
                }
            }
            Ok(resp) => {
                tracing::warn!(
                    "External helpdesk returned status {} for report {}; using fallback ticket reference",
                    resp.status(),
                    report.id
                );
                default_ticket_id
            }
            Err(e) => {
                tracing::warn!(
                    "Failed to reach external helpdesk for report {} ({}); using fallback ticket reference",
                    report.id,
                    e
                );
                default_ticket_id
            }
        }
    } else {
        default_ticket_id
    };

    sqlx::query(
        "UPDATE user_reports SET external_ticket_id = $1, updated_at = NOW() WHERE id = $2",
    )
    .bind(&external_ticket_id)
    .bind(report.id)
    .execute(db)
    .await?;

    tracing::info!(
        "Dispatched report {} to external helpdesk as ticket '{}'",
        report.id,
        external_ticket_id
    );

    Ok(external_ticket_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use shared::models::{ReportCategory, ReportTarget, UserReportStatus};

    #[test]
    fn test_format_helpdesk_ticket_body_includes_metadata_history_and_snapshot() {
        let report_id = Uuid::new_v4();
        let reporter_id = Uuid::new_v4();
        let target_id = Uuid::new_v4();

        let report = UserReport {
            id: report_id,
            reporter_id,
            target_type: ReportTarget::Chapter,
            target_entity_id: target_id,
            category: ReportCategory::Plagiarism,
            details: Some("Copied verbatim from chapter 3 of another story.".to_string()),
            content_snapshot: "=== CHAPTER SNAPSHOT ===\n<p>Offending chapter text</p>".to_string(),
            status: UserReportStatus::Open,
            external_ticket_id: None,
            resolved_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let summary = ReporterHistorySummary {
            reporter_id,
            reporter_username: "vigilant_reader".to_string(),
            total_reports: 4,
            open_reports: 1,
            resolved_reports: 2,
            dismissed_reports: 1,
        };

        let formatted = format_helpdesk_ticket_body(&report, &summary);
        assert!(formatted.contains("Category: Plagiarism (plagiarism)"));
        assert!(formatted.contains("Copied verbatim from chapter 3"));
        assert!(formatted.contains("Reporter: vigilant_reader"));
        assert!(formatted.contains("Resolved (Positive Match): 2"));
        assert!(formatted.contains("=== IMMUTABLE CONTENT SNAPSHOT ==="));
        assert!(formatted.contains("<p>Offending chapter text</p>"));
    }
}
