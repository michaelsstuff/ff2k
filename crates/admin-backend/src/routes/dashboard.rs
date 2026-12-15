use crate::{
    auth::AdminUser, error::AdminError, routes::audit_logs::AuditLogViewItem, state::AdminState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{extract::State, response::Response};
use shared::services::moderation_service::{self, ModerationStats};

#[derive(Template)]
#[template(path = "dashboard.html")]
pub struct DashboardTemplate {
    pub active_tab: &'static str,
    pub current_user_email: String,
    pub current_user_role: &'static str,
    pub stats: ModerationStats,
    pub recent_audit_logs: Vec<AuditLogViewItem>,
}

pub async fn dashboard_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
) -> Result<Response, AdminError> {
    let stats = moderation_service::get_moderation_stats(state.db()).await?;
    let logs_db = moderation_service::list_audit_logs(state.db(), None, 8, 0).await?;

    let recent_audit_logs = logs_db
        .into_iter()
        .map(|entry| AuditLogViewItem {
            id: entry.id,
            actor_username: entry.actor_username,
            actor_email: entry.actor_email.unwrap_or_else(|| "N/A".to_string()),
            target_user_id: entry.target_user_id,
            target_username: entry.target_username,
            target_entity_id: entry.target_entity_id,
            target_entity_label: entry.target_entity_label,
            action_type: entry.action_type.as_str().to_string(),
            action_label: entry.action_type.display_label().to_string(),
            reason: entry.reason,
            ticket_reference: entry.ticket_reference,
            created_at: entry.created_at.format("%Y-%m-%d %H:%M UTC").to_string(),
        })
        .collect();

    let template = DashboardTemplate {
        active_tab: "dashboard",
        current_user_email: admin_user.email,
        current_user_role: admin_user.user.role.as_str(),
        stats,
        recent_audit_logs,
    };

    Ok(template.into_response())
}
