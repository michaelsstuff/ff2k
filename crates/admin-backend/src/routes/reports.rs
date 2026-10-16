use crate::{auth::AdminUser, error::AdminError, state::AdminState};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, Query, State},
    response::{Redirect, Response},
    Form,
};
use serde::Deserialize;
use shared::{models::ReportStatus, services::moderation_service};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct ReportsQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ResolveReportForm {
    pub status: String,
    pub notes: Option<String>,
    pub current_filter: Option<String>,
    pub page: Option<i64>,
}

pub struct ReportViewItem {
    pub id: Uuid,
    pub target_type: String,
    pub target_id: Uuid,
    pub reason: String,
    pub status: String,
    pub moderator_notes: Option<String>,
    pub created_at: String,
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
    pub reports: Vec<ReportViewItem>,
}

pub async fn list_reports_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Query(query): Query<ReportsQuery>,
) -> Result<Response, AdminError> {
    let filter_status = query
        .status
        .as_deref()
        .and_then(|s| s.parse::<ReportStatus>().ok());

    let page = query.page.unwrap_or(1).max(1);
    let limit = 50;
    let offset = (page - 1) * limit;

    let mut reports_db =
        moderation_service::list_moderation_reports(state.db(), filter_status, limit + 1, offset)
            .await?;

    let has_next_page = reports_db.len() > limit as usize;
    if has_next_page {
        reports_db.truncate(limit as usize);
    }
    let has_prev_page = page > 1;

    let reports = reports_db
        .into_iter()
        .map(|r| ReportViewItem {
            id: r.id,
            target_type: r.target_type.as_str().to_string(),
            target_id: r.target_id,
            reason: r.reason,
            status: r.status.as_str().to_string(),
            moderator_notes: r.moderator_notes,
            created_at: r.created_at.format("%Y-%m-%d %H:%M").to_string(),
        })
        .collect();

    let template = ReportsTemplate {
        active_tab: "reports",
        current_user_email: admin_user.email,
        current_user_role: admin_user.user.role.as_str(),
        current_filter: query.status.unwrap_or_default(),
        page,
        has_prev_page,
        has_next_page,
        reports,
    };

    Ok(template.into_response())
}

pub async fn resolve_report_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Path(report_id): Path<Uuid>,
    Form(form): Form<ResolveReportForm>,
) -> Result<Response, AdminError> {
    let status: ReportStatus = form
        .status
        .parse()
        .map_err(|_| AdminError::BadRequest("Invalid report resolution status".to_string()))?;

    let clean_notes = form
        .notes
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());

    let updated = moderation_service::resolve_report(
        state.db(),
        report_id,
        admin_user.user.id,
        status,
        clean_notes,
    )
    .await?;

    if !updated {
        return Err(AdminError::NotFound(format!(
            "Report '{}' not found",
            report_id
        )));
    }

    let mut redirect_url = "/reports".to_string();
    let mut params = Vec::new();
    if let Some(f) = form.current_filter.as_deref().filter(|s| !s.is_empty()) {
        params.push(format!("status={}", urlencoding::encode(f)));
    }
    if let Some(p) = form.page.filter(|p| *p > 1) {
        params.push(format!("page={}", p));
    }
    if !params.is_empty() {
        redirect_url = format!("/reports?{}", params.join("&"));
    }

    Ok(Redirect::to(&redirect_url).into_response())
}
