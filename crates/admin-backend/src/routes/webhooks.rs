use crate::state::AdminState;
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use shared::{
    crypto::verify_webhook_signature,
    models::{ReportTarget, User, UserRole, UserStatus},
    services::moderation_service,
};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct ResolveReportWebhookPayload {
    pub report_id: Option<Uuid>,
    pub agent_email: String,
    pub action: String,
    pub reason: String,
    pub ticket_reference: Option<String>,
    pub target_type: Option<ReportTarget>,
    pub target_entity_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct BanUserWebhookPayload {
    pub target_user_id: Uuid,
    pub agent_email: String,
    pub reason: String,
    pub ticket_reference: Option<String>,
    pub nuke_content: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct WebhookActionResponse {
    pub status: &'static str,
    pub action_type: String,
    pub audit_log_id: Uuid,
    pub actor_id: Uuid,
}

struct WebhookError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl WebhookError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    fn into_response(self) -> Response {
        json_error(self.status, self.code, self.message)
    }
}

fn json_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let msg = message.into();
    (
        status,
        Json(json!({
            "error": {
                "code": code,
                "message": msg,
                "status": status.as_u16()
            }
        })),
    )
        .into_response()
}

fn verify_hmac_header(headers: &HeaderMap, body: &[u8], secret: &str) -> Result<(), WebhookError> {
    let sig_header = headers
        .get("x-helpdesk-signature")
        .or_else(|| headers.get("x-webhook-signature"))
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| {
            WebhookError::new(
                StatusCode::UNAUTHORIZED,
                "MISSING_WEBHOOK_SIGNATURE",
                "Missing X-Helpdesk-Signature or X-Webhook-Signature header.",
            )
        })?;

    if !verify_webhook_signature(body, sig_header, secret) {
        return Err(WebhookError::new(
            StatusCode::UNAUTHORIZED,
            "INVALID_WEBHOOK_SIGNATURE",
            "Invalid HMAC-SHA256 webhook payload signature.",
        ));
    }

    Ok(())
}

async fn resolve_acting_moderator(
    state: &AdminState,
    agent_email: &str,
) -> Result<User, WebhookError> {
    let clean_email = agent_email.trim().to_lowercase();
    if clean_email.is_empty() {
        return Err(WebhookError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_AGENT_EMAIL",
            "agent_email is required in the webhook payload.",
        ));
    }

    let user_opt = moderation_service::find_user_by_email(state.db(), &clean_email)
        .await
        .map_err(|e| {
            tracing::error!(
                "Database error resolving acting moderator identity: {:?}",
                e
            );
            WebhookError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DATABASE_ERROR",
                "Failed to resolve moderator identity.",
            )
        })?;

    let user = user_opt.ok_or_else(|| {
        WebhookError::new(
            StatusCode::FORBIDDEN,
            "MODERATOR_NOT_FOUND",
            format!(
                "Acting agent '{}' does not match any registered internal staff account.",
                clean_email
            ),
        )
    })?;

    if user.status == UserStatus::Banned || user.status == UserStatus::Suspended {
        return Err(WebhookError::new(
            StatusCode::FORBIDDEN,
            "MODERATOR_SUSPENDED",
            "Acting moderator account is suspended or banned.",
        ));
    }

    if !user.is_staff() {
        return Err(WebhookError::new(
            StatusCode::FORBIDDEN,
            "INSUFFICIENT_PRIVILEGES",
            "Acting user does not hold Moderator or Administrator privileges.",
        ));
    }

    Ok(user)
}

/// Handles `POST /api/admin/webhooks/resolve-report`.
/// Supports standard helpdesk resolution macros:
/// - **False Claim / Dismiss** (`action`: `"dismiss_report"` | `"false_claim"` | `"dismiss"`)
/// - **Content Removal (Positive Match)** (`action`: `"quarantine_work"` | `"content_removal"` | `"quarantine"`)
pub async fn resolve_report_webhook_handler(
    State(state): State<AdminState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(err) = verify_hmac_header(&headers, &body, &state.config().webhook_hmac_secret) {
        return err.into_response();
    }

    let payload: ResolveReportWebhookPayload = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(e) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "INVALID_JSON",
                format!("Invalid webhook JSON payload: {}", e),
            );
        }
    };

    let reason = payload.reason.trim();
    if reason.is_empty() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "REASON_REQUIRED",
            "A non-empty reason / macro justification is required.",
        );
    }

    let actor = match resolve_acting_moderator(&state, &payload.agent_email).await {
        Ok(u) => u,
        Err(err) => return err.into_response(),
    };

    let normalized_action = payload.action.trim().to_lowercase();

    match normalized_action.as_str() {
        "dismiss_report" | "false_claim" | "dismiss" => {
            let report_id = match payload.report_id {
                Some(id) => id,
                None => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        "MISSING_REPORT_ID",
                        "report_id is required when dismissing a report.",
                    );
                }
            };

            match moderation_service::dismiss_report_tx(
                state.db(),
                actor.id,
                report_id,
                reason,
                payload.ticket_reference.as_deref(),
            )
            .await
            {
                Ok(Some(audit_log)) => (
                    StatusCode::OK,
                    Json(WebhookActionResponse {
                        status: "ok",
                        action_type: audit_log.action_type.as_str().to_string(),
                        audit_log_id: audit_log.id,
                        actor_id: actor.id,
                    }),
                )
                    .into_response(),
                Ok(None) => json_error(
                    StatusCode::NOT_FOUND,
                    "REPORT_NOT_FOUND",
                    format!("Report '{}' not found", report_id),
                ),
                Err(e) => {
                    tracing::error!("Database error in dismiss_report_tx: {:?}", e);
                    json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "DATABASE_ERROR",
                        "Failed to execute atomic report dismissal.",
                    )
                }
            }
        }
        "quarantine_work" | "content_removal" | "quarantine" | "quarantine_content" => {
            let explicit_target = payload.target_type.zip(payload.target_entity_id);
            if payload.report_id.is_none() && explicit_target.is_none() {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    "MISSING_TARGET",
                    "Either report_id or (target_type, target_entity_id) must be provided.",
                );
            }

            match moderation_service::quarantine_content_tx(
                state.db(),
                actor.id,
                payload.report_id,
                explicit_target,
                reason,
                payload.ticket_reference.as_deref(),
            )
            .await
            {
                Ok(Some(audit_log)) => (
                    StatusCode::OK,
                    Json(WebhookActionResponse {
                        status: "ok",
                        action_type: audit_log.action_type.as_str().to_string(),
                        audit_log_id: audit_log.id,
                        actor_id: actor.id,
                    }),
                )
                    .into_response(),
                Ok(None) => json_error(
                    StatusCode::NOT_FOUND,
                    "TARGET_NOT_FOUND",
                    "Target report or entity not found.",
                ),
                Err(e) => {
                    tracing::error!("Database error in quarantine_content_tx: {:?}", e);
                    json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "DATABASE_ERROR",
                        "Failed to execute atomic content quarantine.",
                    )
                }
            }
        }
        other => json_error(
            StatusCode::BAD_REQUEST,
            "UNSUPPORTED_ACTION",
            format!("Unsupported resolve-report macro action: '{}'", other),
        ),
    }
}

/// Handles `POST /api/admin/webhooks/ban-user` (**Ban User** / **Ban & Nuke User** macro).
/// Atomically suspends the offending user account, computes their peppered identity hash,
/// optionally soft-deletes/quarantines their content when `nuke_content` is `true` (default),
/// resolves associated open reports, and records an immutable `ban_user` or `ban_and_nuke_user`
/// audit log entry.
pub async fn ban_user_webhook_handler(
    State(state): State<AdminState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(err) = verify_hmac_header(&headers, &body, &state.config().webhook_hmac_secret) {
        return err.into_response();
    }

    let payload: BanUserWebhookPayload = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(e) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "INVALID_JSON",
                format!("Invalid webhook JSON payload: {}", e),
            );
        }
    };

    let reason = payload.reason.trim();
    if reason.is_empty() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "REASON_REQUIRED",
            "A non-empty ban reason is required.",
        );
    }

    if payload.target_user_id.is_nil() {
        return json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_TARGET_USER",
            "Cannot ban the system Anonymous user.",
        );
    }

    let actor = match resolve_acting_moderator(&state, &payload.agent_email).await {
        Ok(u) => u,
        Err(err) => return err.into_response(),
    };

    if payload.target_user_id == actor.id {
        return json_error(
            StatusCode::BAD_REQUEST,
            "CANNOT_BAN_SELF",
            "Cannot ban your own moderator account.",
        );
    }

    let target_user =
        match moderation_service::find_user_by_id(state.db(), payload.target_user_id).await {
            Ok(Some(u)) => u,
            Ok(None) => {
                return json_error(
                    StatusCode::NOT_FOUND,
                    "USER_NOT_FOUND",
                    format!("Target user '{}' not found", payload.target_user_id),
                );
            }
            Err(e) => {
                tracing::error!("Database error looking up target user: {:?}", e);
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "DATABASE_ERROR",
                    "Failed to query target user.",
                );
            }
        };

    if target_user.role == UserRole::Admin {
        return json_error(
            StatusCode::FORBIDDEN,
            "CANNOT_BAN_ADMIN",
            "Cannot ban an Administrator account.",
        );
    }

    if target_user.role == UserRole::Moderator && actor.role != UserRole::Admin {
        return json_error(
            StatusCode::FORBIDDEN,
            "CANNOT_BAN_MODERATOR",
            "Only Administrators can ban Moderator accounts.",
        );
    }

    let nuke_content = payload.nuke_content.unwrap_or(true);
    let ban_result = if nuke_content {
        moderation_service::ban_and_nuke_user_tx(
            state.db(),
            actor.id,
            payload.target_user_id,
            reason,
            payload.ticket_reference.as_deref(),
            &state.config().pepper_secret,
        )
        .await
    } else {
        moderation_service::ban_user_tx(
            state.db(),
            actor.id,
            payload.target_user_id,
            reason,
            payload.ticket_reference.as_deref(),
            &state.config().pepper_secret,
        )
        .await
    };

    match ban_result {
        Ok(Some(audit_log)) => (
            StatusCode::OK,
            Json(WebhookActionResponse {
                status: "ok",
                action_type: audit_log.action_type.as_str().to_string(),
                audit_log_id: audit_log.id,
                actor_id: actor.id,
            }),
        )
            .into_response(),
        Ok(None) => json_error(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            format!("Target user '{}' not found", payload.target_user_id),
        ),
        Err(e) => {
            tracing::error!("Database error in ban webhook handler: {:?}", e);
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DATABASE_ERROR",
                "Failed to execute atomic user ban.",
            )
        }
    }
}
