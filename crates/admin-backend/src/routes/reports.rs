use crate::{auth::AdminUser, error::AdminError, state::AdminState};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, Query, State},
    response::{Redirect, Response},
    Form,
};
use serde::Deserialize;
use shared::{models::UserReportStatus, services::moderation_service};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct ReportsQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ReportActionForm {
    pub reason: String,
    pub current_filter: Option<String>,
    pub page: Option<i64>,
}

pub struct AdminReportViewItem {
    pub id: Uuid,
    pub reporter_id: Uuid,
    pub reporter_username: String,
    pub reporter_email: String,
    pub target_type: String,
    pub target_entity_id: Uuid,
    pub target_entity_label: Option<String>,
    pub category: String,
    pub category_label: String,
    pub details: Option<String>,
    pub plagiarism_source_url: Option<String>,
    pub content_snapshot: String,
    pub status: String,
    pub external_ticket_id: Option<String>,
    pub created_at: String,
    pub is_open: bool,
    pub can_quarantine: bool,
}

#[derive(Template)]
#[template(path = "reports.html")]
pub struct ReportsTemplate {
    pub active_tab: &'static str,
    pub current_user_email: String,
    pub current_user_role: &'static str,
    pub current_filter: String,
    pub page: i64,
    pub has_prev_page: bool,
    pub has_next_page: bool,
    pub reports: Vec<AdminReportViewItem>,
}

fn build_reports_redirect(filter: Option<&str>, page: Option<i64>) -> String {
    let clean_filter = filter.unwrap_or("open").trim();
    let page_num = page.unwrap_or(1).max(1);
    let mut params = Vec::new();
    if !clean_filter.is_empty() && clean_filter != "open" {
        params.push(format!("status={}", clean_filter));
    }
    if page_num > 1 {
        params.push(format!("page={}", page_num));
    }
    if params.is_empty() {
        "/reports".to_string()
    } else {
        format!("/reports?{}", params.join("&"))
    }
}

pub async fn list_reports_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Query(query): Query<ReportsQuery>,
) -> Result<Response, AdminError> {
    let raw_filter = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("open");

    let (filter_status, current_filter) = if raw_filter.eq_ignore_ascii_case("all") {
        (None, "all".to_string())
    } else {
        match raw_filter.parse::<UserReportStatus>() {
            Ok(parsed) => (Some(parsed), parsed.as_str().to_string()),
            Err(_) => (Some(UserReportStatus::Open), "open".to_string()),
        }
    };

    let page = query.page.unwrap_or(1).max(1);
    let limit = 25;
    let offset = (page - 1) * limit;

    let mut rows = moderation_service::list_user_reports_for_admin(
        state.db(),
        filter_status,
        limit + 1,
        offset,
    )
    .await?;

    let has_next_page = rows.len() > limit as usize;
    if has_next_page {
        rows.truncate(limit as usize);
    }
    let has_prev_page = page > 1;

    let reports = rows
        .into_iter()
        .map(|entry| {
            let is_open = entry.status == UserReportStatus::Open;
            let can_quarantine = is_open
                && matches!(
                    entry.target_type,
                    shared::models::ReportTarget::Work | shared::models::ReportTarget::Chapter
                );
            AdminReportViewItem {
                id: entry.id,
                reporter_id: entry.reporter_id,
                reporter_username: entry.reporter_username,
                reporter_email: entry.reporter_email.unwrap_or_else(|| "N/A".to_string()),
                target_type: entry.target_type.as_str().to_string(),
                target_entity_id: entry.target_entity_id,
                target_entity_label: entry.target_entity_label,
                category: entry.category.as_str().to_string(),
                category_label: entry.category.display_label().to_string(),
                details: entry.details,
                plagiarism_source_url: entry.plagiarism_source_url,
                content_snapshot: entry.content_snapshot,
                status: entry.status.as_str().to_string(),
                external_ticket_id: entry.external_ticket_id,
                created_at: entry.created_at.format("%Y-%m-%d %H:%M UTC").to_string(),
                is_open,
                can_quarantine,
            }
        })
        .collect();

    let template = ReportsTemplate {
        active_tab: "reports",
        current_user_email: admin_user.email,
        current_user_role: admin_user.user.role.as_str(),
        current_filter,
        page,
        has_prev_page,
        has_next_page,
        reports,
    };

    Ok(template.into_response())
}

pub async fn dismiss_report_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Path(report_id): Path<Uuid>,
    Form(form): Form<ReportActionForm>,
) -> Result<Response, AdminError> {
    let reason = form.reason.trim();
    if reason.is_empty() {
        return Err(AdminError::BadRequest(
            "A dismissal reason is required for the audit trail.".to_string(),
        ));
    }

    let updated = moderation_service::dismiss_report_tx(
        state.db(),
        admin_user.user.id,
        report_id,
        reason,
        None,
    )
    .await?;

    if updated.is_none() {
        return Err(AdminError::NotFound(format!(
            "Report '{}' not found",
            report_id
        )));
    }

    Ok(Redirect::to(&build_reports_redirect(
        form.current_filter.as_deref(),
        form.page,
    ))
    .into_response())
}

pub async fn quarantine_report_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Path(report_id): Path<Uuid>,
    Form(form): Form<ReportActionForm>,
) -> Result<Response, AdminError> {
    let reason = form.reason.trim();
    if reason.is_empty() {
        return Err(AdminError::BadRequest(
            "A quarantine justification is required for the audit trail.".to_string(),
        ));
    }

    let updated = moderation_service::quarantine_content_tx(
        state.db(),
        admin_user.user.id,
        Some(report_id),
        None,
        reason,
        None,
    )
    .await?;

    if updated.is_none() {
        return Err(AdminError::NotFound(format!(
            "Report '{}' not found",
            report_id
        )));
    }

    Ok(Redirect::to(&build_reports_redirect(
        form.current_filter.as_deref(),
        form.page,
    ))
    .into_response())
}
