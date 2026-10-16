use crate::{auth::AdminUser, error::AdminError, state::AdminState};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{extract::State, response::Response};
use shared::services::moderation_service::{self, ModerationStats};
use uuid::Uuid;

pub struct ModerationReportItem {
    pub id: Uuid,
    pub target_type: String,
    pub target_id: Uuid,
    pub reason: String,
    pub status: String,
    pub created_at: String,
}

#[derive(Template)]
#[template(path = "dashboard.html")]
pub struct DashboardTemplate {
    pub active_tab: &'static str,
    pub current_user_email: String,
    pub current_user_role: &'static str,
    pub stats: ModerationStats,
    pub recent_reports: Vec<ModerationReportItem>,
}

pub async fn dashboard_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
) -> Result<Response, AdminError> {
    let stats = moderation_service::get_moderation_stats(state.db()).await?;
    let reports_db = moderation_service::list_moderation_reports(state.db(), None, 5, 0).await?;

    let recent_reports = reports_db
        .into_iter()
        .map(|r| ModerationReportItem {
            id: r.id,
            target_type: r.target_type.as_str().to_string(),
            target_id: r.target_id,
            reason: r.reason,
            status: r.status.as_str().to_string(),
            created_at: r.created_at.format("%Y-%m-%d %H:%M").to_string(),
        })
        .collect();

    let template = DashboardTemplate {
        active_tab: "dashboard",
        current_user_email: admin_user.email,
        current_user_role: admin_user.user.role.as_str(),
        stats,
        recent_reports,
    };

    Ok(template.into_response())
}
