use crate::{auth::AdminUser, error::AdminError, state::AdminState};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Query, State},
    response::Response,
};
use serde::Deserialize;
use shared::{models::ModerationActionType, services::moderation_service};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct AuditLogsQuery {
    pub action: Option<String>,
    pub page: Option<i64>,
}

pub struct AuditLogViewItem {
    pub id: Uuid,
    pub actor_username: String,
    pub actor_email: String,
    pub target_user_id: Option<Uuid>,
    pub target_username: Option<String>,
    pub target_entity_id: Option<Uuid>,
    pub target_entity_label: Option<String>,
    pub action_type: String,
    pub action_label: String,
    pub reason: String,
    pub ticket_reference: Option<String>,
    pub created_at: String,
}

#[derive(Template)]
#[template(path = "audit_logs.html")]
pub struct AuditLogsTemplate {
    pub active_tab: &'static str,
    pub current_user_email: String,
    pub current_user_role: &'static str,
    pub current_filter: String,
    pub page: i64,
    pub has_prev_page: bool,
    pub has_next_page: bool,
    pub logs: Vec<AuditLogViewItem>,
}

pub async fn list_audit_logs_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Query(query): Query<AuditLogsQuery>,
) -> Result<Response, AdminError> {
    let filter_action = query
        .action
        .as_deref()
        .and_then(|s| s.parse::<ModerationActionType>().ok());

    let page = query.page.unwrap_or(1).max(1);
    let limit = 50;
    let offset = (page - 1) * limit;

    let mut logs_db =
        moderation_service::list_audit_logs(state.db(), filter_action, limit + 1, offset).await?;

    let has_next_page = logs_db.len() > limit as usize;
    if has_next_page {
        logs_db.truncate(limit as usize);
    }
    let has_prev_page = page > 1;

    let logs = logs_db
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
            created_at: entry.created_at.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        })
        .collect();

    let template = AuditLogsTemplate {
        active_tab: "audit_logs",
        current_user_email: admin_user.email,
        current_user_role: admin_user.user.role.as_str(),
        current_filter: query.action.unwrap_or_default(),
        page,
        has_prev_page,
        has_next_page,
        logs,
    };

    Ok(template.into_response())
}
