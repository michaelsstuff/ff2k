use crate::handlers::plagiarism::{classify_plagiarism_similarity, PlagiarismAction};
use serde::{Deserialize, Serialize};
pub use shared::models::{ReporterHistorySummary, ReporterRiskLevel};
use shared::{
    config::AppConfig,
    fingerprint::{
        compute_minhash_signature, deserialize_signature, estimate_similarity, DEFAULT_NUM_HASHES,
    },
    models::{ReportCategory, ReportTarget, UserReport},
    services::moderation_service,
    BlobStorageClient,
};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlagiarismMatchSummary {
    pub matched_work_id: Uuid,
    pub matched_work_title: String,
    pub matched_work_url: String,
    pub similarity_score: f32,
    pub classification: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlagiarismAnalysisSummary {
    pub target_work_id: Uuid,
    pub max_similarity_score: f32,
    pub classification: String,
    pub matches: Vec<PlagiarismMatchSummary>,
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
    pub target_url: Option<String>,
    pub category: String,
    pub claimed_original_url: Option<String>,
    pub claimed_original_work_id: Option<Uuid>,
    pub reporter_summary: ReporterHistorySummary,
    pub plagiarism_analysis: Option<PlagiarismAnalysisSummary>,
    pub article: HelpdeskArticlePayload,
}

fn classification_str(action: PlagiarismAction) -> &'static str {
    match action {
        PlagiarismAction::ConfirmedViolation => "confirmed_violation",
        PlagiarismAction::PendingReview => "pending_review",
        PlagiarismAction::Pass => "pass",
    }
}

fn extract_reported_url_from_snapshot(snapshot: &str) -> Option<String> {
    snapshot
        .lines()
        .find_map(|line| line.strip_prefix("Reported URL: "))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn format_helpdesk_ticket_body(
    report: &UserReport,
    summary: &ReporterHistorySummary,
    plagiarism: Option<&PlagiarismAnalysisSummary>,
) -> String {
    let target_url_line = extract_reported_url_from_snapshot(&report.content_snapshot)
        .unwrap_or_else(|| "Not available (see snapshot)".to_string());

    let claimed_source_line = if let Some(ref src_url) = report.plagiarism_source_url {
        if let Some(src_work_id) = report.plagiarism_source_work_id {
            format!(
                "Claimed Original Source Link: {} (FF2K Work ID: {})\n",
                src_url, src_work_id
            )
        } else {
            format!("Claimed Original Source Link: {} (External URL)\n", src_url)
        }
    } else if let Some(src_work_id) = report.plagiarism_source_work_id {
        format!(
            "Claimed Original Source Work ID: /works/{} ({})\n",
            src_work_id, src_work_id
        )
    } else {
        String::new()
    };

    let plagiarism_section = if let Some(analysis) = plagiarism {
        let matches_str = if analysis.matches.is_empty() {
            "None (no overlapping published works detected in corpus)".to_string()
        } else {
            analysis
                .matches
                .iter()
                .map(|m| {
                    format!(
                        "- \"{}\" ({}) [{}]: {:.2}% [{}]",
                        m.matched_work_title,
                        m.matched_work_id,
                        m.matched_work_url,
                        m.similarity_score * 100.0,
                        m.classification
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        format!(
            "=== AUTOMATED PLAGIARISM ANALYSIS (MINHASH) ===\n\
            Target Work ID: {}\n\
            {}\
            Max Similarity Score: {:.2}% ({})\n\
            Matched Works:\n\
            {}\n\n",
            analysis.target_work_id,
            claimed_source_line,
            analysis.max_similarity_score * 100.0,
            analysis.classification,
            matches_str
        )
    } else if !claimed_source_line.is_empty() {
        format!("=== PLAGIARISM CLAIM SOURCE ===\n{}\n", claimed_source_line)
    } else {
        String::new()
    };

    format!(
        "=== FF2K MODERATION REPORT ===\n\
        Report ID: {}\n\
        Submitted At: {}\n\
        Category: {} ({})\n\
        Target Type: {}\n\
        Target Entity ID: {}\n\
        Reported Target Link: {}\n\
        {}\
        Reporter Details: {}\n\n\
        === REPORTER CREDIBILITY & ABUSE TELEMETRY (STAFF ONLY) ===\n\
        Reporter: {} ({})\n\
        Submission Count: Ticket #{} from this user (Last 24h: {} | Last 7d: {})\n\
        Reporter Trust Score: {}/100 [{}]\n\
        False-Claim Rate: {:.1}%\n\
        Total Reports Submitted: {}\n\
        Resolved (Positive Match): {}\n\
        Dismissed (False Claim): {}\n\
        Currently Open: {}\n\
        Moderator Note: To ban this reporter for report abuse, target User ID {}.\n\n\
        {}\
        === IMMUTABLE CONTENT SNAPSHOT ===\n\
        {}",
        report.id,
        report.created_at.to_rfc3339(),
        report.category.display_label(),
        report.category.as_str(),
        report.target_type.as_str(),
        report.target_entity_id,
        target_url_line,
        claimed_source_line,
        report.details.as_deref().unwrap_or("None provided"),
        summary.reporter_username,
        summary.reporter_id,
        summary.total_reports,
        summary.reports_last_24h,
        summary.reports_last_7d,
        summary.trust_score,
        summary.risk_level.display_label().to_uppercase(),
        summary.false_claim_rate_percent,
        summary.total_reports,
        summary.resolved_reports,
        summary.dismissed_reports,
        summary.open_reports,
        summary.reporter_id,
        plagiarism_section,
        report.content_snapshot
    )
}

fn extract_work_id_from_snapshot(snapshot: &str) -> Option<Uuid> {
    snapshot
        .lines()
        .find_map(|line| line.strip_prefix("Work ID: "))
        .and_then(|s| Uuid::parse_str(s.trim()).ok())
}

async fn fetch_work_chapter_bodies(
    db: &PgPool,
    storage: Option<&BlobStorageClient>,
    work_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    let Some(storage) = storage else {
        return Ok(Vec::new());
    };

    let s3_paths: Vec<String> = sqlx::query_scalar(
        "SELECT s3_blob_path FROM chapters WHERE work_id = $1 ORDER BY sequence_number ASC",
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let mut bodies = Vec::with_capacity(s3_paths.len());
    for path in s3_paths {
        if let Ok(html) = storage.fetch_chapter_html(&path).await {
            if !html.trim().is_empty() {
                bodies.push(html);
            }
        }
    }

    Ok(bodies)
}

async fn compute_target_minhash_signature(
    db: &PgPool,
    storage: Option<&BlobStorageClient>,
    work_id: Uuid,
    report: &UserReport,
) -> Result<Vec<u64>, sqlx::Error> {
    if report.target_type == ReportTarget::Chapter && !report.content_snapshot.is_empty() {
        let body = report
            .content_snapshot
            .split_once("--- Body ---\n")
            .map(|(_, b)| b)
            .unwrap_or(&report.content_snapshot);
        return Ok(compute_minhash_signature(body, DEFAULT_NUM_HASHES));
    }

    let stored_sig_opt: Option<Option<String>> =
        sqlx::query_scalar("SELECT minhash_signature FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_optional(db)
            .await?;

    if let Some(Some(sig_str)) = stored_sig_opt {
        let sig = deserialize_signature(&sig_str);
        if !sig.is_empty() {
            return Ok(sig);
        }
    }

    let chapter_bodies = fetch_work_chapter_bodies(db, storage, work_id).await?;

    if !chapter_bodies.is_empty() {
        return Ok(compute_minhash_signature(
            &chapter_bodies.join("\n\n"),
            DEFAULT_NUM_HASHES,
        ));
    }

    if !report.content_snapshot.is_empty() {
        return Ok(compute_minhash_signature(
            &report.content_snapshot,
            DEFAULT_NUM_HASHES,
        ));
    }

    Ok(Vec::new())
}

pub async fn resolve_plagiarism_analysis(
    db: &PgPool,
    storage: Option<&BlobStorageClient>,
    report: &UserReport,
) -> Result<Option<PlagiarismAnalysisSummary>, sqlx::Error> {
    let target_work_id = match report.target_type {
        ReportTarget::Work => Some(report.target_entity_id),
        ReportTarget::Chapter => {
            let db_work_id: Option<Uuid> =
                sqlx::query_scalar("SELECT work_id FROM chapters WHERE id = $1")
                    .bind(report.target_entity_id)
                    .fetch_optional(db)
                    .await?;
            db_work_id.or_else(|| extract_work_id_from_snapshot(&report.content_snapshot))
        }
        ReportTarget::Comment | ReportTarget::User => None,
    };

    let work_id = match target_work_id {
        Some(id) => id,
        None => return Ok(None),
    };

    // 1. Check persisted plagiarism_matches for this work
    let stored_rows: Vec<(Uuid, String, String, f32, String)> = sqlx::query_as(
        r#"
        SELECT
            pm.matched_work_id,
            COALESCE(w.title::text, 'Unknown Work') AS matched_work_title,
            COALESCE(w.slug, '') AS matched_work_slug,
            pm.similarity_score,
            pm.status::text
        FROM plagiarism_matches pm
        LEFT JOIN works w ON pm.matched_work_id = w.id
        WHERE pm.work_id = $1
        ORDER BY pm.similarity_score DESC
        LIMIT 5
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let mut matches: Vec<PlagiarismMatchSummary> = stored_rows
        .into_iter()
        .map(
            |(matched_work_id, matched_work_title, matched_work_slug, similarity_score, status)| {
                let matched_work_url = if matched_work_slug.is_empty() {
                    format!("/works/{}", matched_work_id)
                } else {
                    format!("/works/{}", matched_work_slug)
                };
                PlagiarismMatchSummary {
                    matched_work_id,
                    matched_work_title,
                    matched_work_url,
                    similarity_score,
                    classification: status,
                }
            },
        )
        .collect();

    // 2. If the user explicitly selected an internal FF2K story as the original work,
    // ensure we calculate and include its direct MinHash similarity score and link!
    if let Some(claimed_work_id) = report.plagiarism_source_work_id {
        if claimed_work_id != work_id
            && !matches.iter().any(|m| m.matched_work_id == claimed_work_id)
        {
            let claimed_work_row: Option<(String, String, Option<String>)> = sqlx::query_as(
                "SELECT title::text, slug, minhash_signature FROM works WHERE id = $1",
            )
            .bind(claimed_work_id)
            .fetch_optional(db)
            .await?;

            if let Some((claimed_title, claimed_slug, claimed_sig_opt)) = claimed_work_row {
                let target_sig =
                    compute_target_minhash_signature(db, storage, work_id, report).await?;
                let claimed_sig = if let Some(sig_str) = claimed_sig_opt {
                    let parsed = deserialize_signature(&sig_str);
                    if !parsed.is_empty() {
                        parsed
                    } else {
                        Vec::new()
                    }
                } else {
                    let ch_bodies = fetch_work_chapter_bodies(db, storage, claimed_work_id).await?;
                    if !ch_bodies.is_empty() {
                        compute_minhash_signature(&ch_bodies.join("\n\n"), DEFAULT_NUM_HASHES)
                    } else {
                        Vec::new()
                    }
                };

                let sim = if !target_sig.is_empty() && !claimed_sig.is_empty() {
                    estimate_similarity(&target_sig, &claimed_sig)
                } else {
                    0.0
                };
                let action = classify_plagiarism_similarity(sim);
                matches.push(PlagiarismMatchSummary {
                    matched_work_id: claimed_work_id,
                    matched_work_title: claimed_title,
                    matched_work_url: format!("/works/{}", claimed_slug),
                    similarity_score: sim,
                    classification: classification_str(action).to_string(),
                });
            }
        }
    }

    // 3. If this is explicitly a Plagiarism report and no match row was found yet,
    // run live MinHash comparison across the published corpus.
    if report.category == ReportCategory::Plagiarism && matches.is_empty() {
        let target_sig = compute_target_minhash_signature(db, storage, work_id, report).await?;

        if !target_sig.is_empty() {
            let other_works: Vec<(Uuid, String, String, String)> = sqlx::query_as(
                r#"
                SELECT id, title::text, slug, minhash_signature
                FROM works
                WHERE id != $1 AND minhash_signature IS NOT NULL AND status = 'published'
                "#,
            )
            .bind(work_id)
            .fetch_all(db)
            .await?;

            let mut live_candidates: Vec<PlagiarismMatchSummary> = other_works
                .into_iter()
                .map(|(other_id, other_title, other_slug, other_sig_str)| {
                    let other_sig = deserialize_signature(&other_sig_str);
                    let sim = estimate_similarity(&target_sig, &other_sig);
                    let action = classify_plagiarism_similarity(sim);
                    PlagiarismMatchSummary {
                        matched_work_id: other_id,
                        matched_work_title: other_title,
                        matched_work_url: format!("/works/{}", other_slug),
                        similarity_score: sim,
                        classification: classification_str(action).to_string(),
                    }
                })
                .filter(|m| m.similarity_score > 0.0)
                .collect();

            live_candidates.sort_by(|a, b| {
                b.similarity_score
                    .partial_cmp(&a.similarity_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            live_candidates.truncate(3);
            matches = live_candidates;
        }
    }

    matches.sort_by(|a, b| {
        b.similarity_score
            .partial_cmp(&a.similarity_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    if report.category != ReportCategory::Plagiarism && matches.is_empty() {
        return Ok(None);
    }

    let max_similarity_score = matches.first().map(|m| m.similarity_score).unwrap_or(0.0);
    let classification =
        classification_str(classify_plagiarism_similarity(max_similarity_score)).to_string();

    Ok(Some(PlagiarismAnalysisSummary {
        target_work_id: work_id,
        max_similarity_score,
        classification,
        matches,
    }))
}

pub async fn handle_create_helpdesk_ticket(
    db: &PgPool,
    storage: Option<&BlobStorageClient>,
    config: &AppConfig,
    report_id: Uuid,
) -> Result<String, anyhow::Error> {
    let report_opt = sqlx::query_as::<_, UserReport>(
        r#"
        SELECT id, reporter_id, target_type, target_entity_id, category, details,
               plagiarism_source_work_id, plagiarism_source_url,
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

    let summary = moderation_service::get_reporter_history_summary(db, report.reporter_id).await?;
    let plagiarism_analysis = resolve_plagiarism_analysis(db, storage, &report).await?;

    let ticket_body = format_helpdesk_ticket_body(&report, &summary, plagiarism_analysis.as_ref());

    let risk_tag = if summary.risk_level == ReporterRiskLevel::AbuseSuspect {
        format!(" [ABUSE SUSPECT #{}]", summary.total_reports)
    } else {
        String::new()
    };

    let plagiarism_tag = if let Some(ref analysis) = plagiarism_analysis {
        format!(" [Sim: {:.0}%]", analysis.max_similarity_score * 100.0)
    } else {
        String::new()
    };

    let subject = format!(
        "[FF2K {}]{}{} {} {}",
        report.category.display_label(),
        plagiarism_tag,
        risk_tag,
        report.target_type.as_str(),
        report.target_entity_id
    );

    let payload = HelpdeskTicketPayload {
        title: subject.clone(),
        group: "Moderation".to_string(),
        report_id: report.id,
        target_type: report.target_type.as_str().to_string(),
        target_entity_id: report.target_entity_id,
        target_url: extract_reported_url_from_snapshot(&report.content_snapshot),
        category: report.category.as_str().to_string(),
        claimed_original_url: report.plagiarism_source_url.clone(),
        claimed_original_work_id: report.plagiarism_source_work_id,
        reporter_summary: summary,
        plagiarism_analysis,
        article: HelpdeskArticlePayload {
            subject,
            body: ticket_body,
            content_type: "text/plain".to_string(),
            internal: false,
        },
    };

    let default_ticket_id = format!(
        "ZAMMAD-{}",
        report.id.simple().to_string()[..8].to_uppercase()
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
    fn test_format_helpdesk_ticket_body_includes_metadata_history_plagiarism_and_snapshot() {
        let report_id = Uuid::new_v4();
        let reporter_id = Uuid::new_v4();
        let target_id = Uuid::new_v4();
        let target_work_id = Uuid::new_v4();
        let matched_work_id = Uuid::new_v4();

        let report = UserReport {
            id: report_id,
            reporter_id,
            target_type: ReportTarget::Chapter,
            target_entity_id: target_id,
            category: ReportCategory::Plagiarism,
            details: Some("Copied verbatim from chapter 3 of another story.".to_string()),
            plagiarism_source_work_id: Some(matched_work_id),
            plagiarism_source_url: Some(
                "https://ff2k.example.com/works/original-starlight-odyssey".to_string(),
            ),
            content_snapshot: "=== CHAPTER SNAPSHOT ===\nReported URL: https://ff2k.example.com/works/copied-story/chapters/3\n<p>Offending chapter text</p>".to_string(),
            status: UserReportStatus::Open,
            external_ticket_id: None,
            resolved_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let summary = ReporterHistorySummary::compute(
            reporter_id,
            "vigilant_reader".to_string(),
            4,
            1,
            2,
            1,
            1,
            2,
        );

        let plagiarism = PlagiarismAnalysisSummary {
            target_work_id,
            max_similarity_score: 0.84375,
            classification: "pending_review".to_string(),
            matches: vec![PlagiarismMatchSummary {
                matched_work_id,
                matched_work_title: "Original Starlight Odyssey".to_string(),
                matched_work_url: "/works/original-starlight-odyssey".to_string(),
                similarity_score: 0.84375,
                classification: "pending_review".to_string(),
            }],
        };

        let formatted = format_helpdesk_ticket_body(&report, &summary, Some(&plagiarism));
        assert!(formatted.contains("Category: Plagiarism (plagiarism)"));
        assert!(formatted.contains(
            "Reported Target Link: https://ff2k.example.com/works/copied-story/chapters/3"
        ));
        assert!(formatted.contains(
            "Claimed Original Source Link: https://ff2k.example.com/works/original-starlight-odyssey"
        ));
        assert!(formatted.contains("Copied verbatim from chapter 3"));
        assert!(formatted.contains("=== REPORTER CREDIBILITY & ABUSE TELEMETRY (STAFF ONLY) ==="));
        assert!(formatted.contains("Reporter: vigilant_reader"));
        assert!(formatted.contains("Submission Count: Ticket #4 from this user"));
        assert!(formatted.contains("Reporter Trust Score:"));
        assert!(formatted.contains("Resolved (Positive Match): 2"));
        assert!(formatted.contains("=== AUTOMATED PLAGIARISM ANALYSIS (MINHASH) ==="));
        assert!(formatted.contains("Max Similarity Score: 84.38% (pending_review)"));
        assert!(formatted.contains("\"Original Starlight Odyssey\""));
        assert!(formatted.contains("[/works/original-starlight-odyssey]"));
        assert!(formatted.contains("=== IMMUTABLE CONTENT SNAPSHOT ==="));
        assert!(formatted.contains("<p>Offending chapter text</p>"));
    }

    #[test]
    fn test_format_helpdesk_ticket_body_highlights_report_abuser_500th_ticket() {
        let report_id = Uuid::new_v4();
        let reporter_id = Uuid::new_v4();
        let target_id = Uuid::new_v4();

        let report = UserReport {
            id: report_id,
            reporter_id,
            target_type: ReportTarget::Work,
            target_entity_id: target_id,
            category: ReportCategory::Spam,
            details: Some("Mass false reporting.".to_string()),
            plagiarism_source_work_id: None,
            plagiarism_source_url: None,
            content_snapshot: "=== WORK SNAPSHOT ===\nTitle: Innocent Work".to_string(),
            status: UserReportStatus::Open,
            external_ticket_id: None,
            resolved_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let summary = ReporterHistorySummary::compute(
            reporter_id,
            "serial_abuser".to_string(),
            500,
            2,
            8,
            490,
            18,
            95,
        );

        let formatted = format_helpdesk_ticket_body(&report, &summary, None);
        assert!(formatted
            .contains("Submission Count: Ticket #500 from this user (Last 24h: 18 | Last 7d: 95)"));
        assert!(formatted.contains("[ABUSE SUSPECT]"));
        assert!(formatted.contains("False-Claim Rate: 98.4%"));
        assert!(formatted.contains(&format!(
            "Moderator Note: To ban this reporter for report abuse, target User ID {}.",
            reporter_id
        )));
    }
}
