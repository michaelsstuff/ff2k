use crate::{auth::AdminUser, error::AdminError, state::AdminState};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, Query, State},
    response::{Redirect, Response},
    Form,
};
use serde::Deserialize;
use shared::{
    models::{ReporterHistorySummary, UserRole, UserStatus},
    services::moderation_service,
};
use uuid::Uuid;

pub const DEFAULT_PER_PAGE: i64 = 25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageNumberItem {
    pub number: i64,
    pub is_ellipsis: bool,
    pub is_current: bool,
}

#[derive(Debug, Deserialize)]
pub struct UsersQuery {
    pub q: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRoleForm {
    pub role: String,
    pub reason: Option<String>,
    pub q: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct BanUserForm {
    pub reason: String,
    pub mode: Option<String>,
    pub q: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UnbanUserForm {
    pub reason: String,
    pub q: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

pub struct UserViewItem {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub role: String,
    pub status: String,
    pub is_age_verified: bool,
    pub country_code: String,
    pub created_at: String,
    pub is_self: bool,
    pub can_ban: bool,
    pub can_unban: bool,
    pub total_reports: i64,
    pub resolved_reports: i64,
    pub dismissed_reports: i64,
    pub open_reports: i64,
    pub reporter_trust_score: u8,
    pub reporter_risk_level: String,
    pub reporter_risk_label: String,
    pub false_claim_rate_formatted: String,
}

#[derive(Template)]
#[template(path = "users.html")]
pub struct UsersTemplate {
    pub active_tab: &'static str,
    pub current_user_email: String,
    pub current_user_role: &'static str,
    pub current_is_super_admin: bool,
    pub search_query: String,
    pub encoded_search_query: String,
    pub page: i64,
    pub per_page: i64,
    pub total_users: i64,
    pub total_pages: i64,
    pub start_item: i64,
    pub end_item: i64,
    pub has_prev_page: bool,
    pub has_next_page: bool,
    pub page_numbers: Vec<PageNumberItem>,
    pub users: Vec<UserViewItem>,
}

fn normalize_per_page(raw: Option<i64>) -> i64 {
    match raw {
        Some(10) => 10,
        Some(25) => 25,
        Some(50) => 50,
        Some(100) => 100,
        Some(n) if n < 10 => 10,
        Some(n) if n > 100 => 100,
        _ => DEFAULT_PER_PAGE,
    }
}

/// Builds a list of page numbers for pagination controls, where `0` represents an ellipsis (`…`).
pub fn build_page_numbers(current_page: i64, total_pages: i64) -> Vec<i64> {
    if total_pages <= 7 {
        return (1..=total_pages).collect();
    }

    let mut pages = Vec::with_capacity(9);
    pages.push(1);

    if current_page > 4 {
        pages.push(0);
    }

    let start = (current_page - 2).max(2);
    let end = (current_page + 2).min(total_pages - 1);
    for p in start..=end {
        pages.push(p);
    }

    if current_page < total_pages - 3 {
        pages.push(0);
    }

    pages.push(total_pages);
    pages
}

fn users_redirect_url(q: Option<&str>, page: Option<i64>, per_page: Option<i64>) -> String {
    let mut params = Vec::new();
    if let Some(query) = q.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        params.push(format!("q={}", urlencoding::encode(query)));
    }
    let normalized_pp = normalize_per_page(per_page);
    if normalized_pp != DEFAULT_PER_PAGE {
        params.push(format!("per_page={}", normalized_pp));
    }
    if let Some(p) = page.filter(|p| *p > 1) {
        params.push(format!("page={}", p));
    }
    if params.is_empty() {
        "/users".to_string()
    } else {
        format!("/users?{}", params.join("&"))
    }
}

pub async fn list_users_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Query(query): Query<UsersQuery>,
) -> Result<Response, AdminError> {
    let per_page = normalize_per_page(query.per_page);
    let total_users =
        moderation_service::count_users_for_admin(state.db(), query.q.as_deref()).await?;
    let total_pages = ((total_users + per_page - 1) / per_page).max(1);
    let page = query.page.unwrap_or(1).clamp(1, total_pages);
    let offset = (page - 1) * per_page;

    let users_db =
        moderation_service::list_users_for_admin(state.db(), query.q.as_deref(), per_page, offset)
            .await?;

    let has_prev_page = page > 1;
    let has_next_page = page < total_pages;
    let start_item = if total_users == 0 { 0 } else { offset + 1 };
    let end_item = if total_users == 0 {
        0
    } else {
        (offset + users_db.len() as i64).min(total_users)
    };
    let page_numbers = build_page_numbers(page, total_pages)
        .into_iter()
        .map(|n| PageNumberItem {
            number: n,
            is_ellipsis: n == 0,
            is_current: n == page,
        })
        .collect();

    let current_user_id = admin_user.user.id;
    let is_super_admin = admin_user.is_super_admin;

    let user_ids: Vec<Uuid> = users_db.iter().map(|u| u.id).collect();
    let reporter_summaries =
        moderation_service::get_reporter_summaries_for_users(state.db(), &user_ids).await?;

    let users = users_db
        .into_iter()
        .map(|u| {
            let is_self = u.id == current_user_id;
            let is_admin_target = u.role == UserRole::Admin;
            let is_moderator_target = u.role == UserRole::Moderator;

            let can_ban = !is_self
                && u.status != UserStatus::Banned
                && !is_admin_target
                && (!is_moderator_target || is_super_admin);

            let can_unban = !is_self
                && (u.status == UserStatus::Banned || u.status == UserStatus::Suspended)
                && is_super_admin;

            let rep = reporter_summaries.get(&u.id).cloned().unwrap_or_else(|| {
                ReporterHistorySummary::compute(u.id, u.username.clone(), 0, 0, 0, 0, 0, 0)
            });

            UserViewItem {
                id: u.id,
                username: u.username,
                email: u.email.unwrap_or_else(|| "N/A".to_string()),
                role: u.role.as_str().to_string(),
                status: u.status.as_str().to_string(),
                is_age_verified: u.is_age_verified,
                country_code: u.country_code,
                created_at: u.created_at.format("%Y-%m-%d").to_string(),
                is_self,
                can_ban,
                can_unban,
                total_reports: rep.total_reports,
                resolved_reports: rep.resolved_reports,
                dismissed_reports: rep.dismissed_reports,
                open_reports: rep.open_reports,
                reporter_trust_score: rep.trust_score,
                reporter_risk_level: rep.risk_level.as_str().to_string(),
                reporter_risk_label: rep.risk_level.display_label().to_string(),
                false_claim_rate_formatted: format!("{:.1}%", rep.false_claim_rate_percent),
            }
        })
        .collect();

    let search_query = query.q.unwrap_or_default();
    let encoded_search_query = urlencoding::encode(&search_query).into_owned();

    let template = UsersTemplate {
        active_tab: "users",
        current_user_email: admin_user.email,
        current_user_role: admin_user.user.role.as_str(),
        current_is_super_admin: admin_user.is_super_admin,
        search_query,
        encoded_search_query,
        page,
        per_page,
        total_users,
        total_pages,
        start_item,
        end_item,
        has_prev_page,
        has_next_page,
        page_numbers,
        users,
    };

    Ok(template.into_response())
}

pub async fn update_user_role_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Path(target_user_id): Path<Uuid>,
    Form(form): Form<UpdateRoleForm>,
) -> Result<Response, AdminError> {
    if !admin_user.is_super_admin {
        return Err(AdminError::Forbidden(
            "Only Administrators can change user roles.".to_string(),
        ));
    }

    if target_user_id == admin_user.user.id {
        return Err(AdminError::BadRequest(
            "Cannot modify your own administrator role.".to_string(),
        ));
    }

    if target_user_id.is_nil() {
        return Err(AdminError::BadRequest(
            "Cannot modify the system Anonymous user.".to_string(),
        ));
    }

    let role: UserRole = form
        .role
        .parse()
        .map_err(|_| AdminError::BadRequest("Invalid role specified".to_string()))?;

    let reason = form
        .reason
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("Updated user role to '{}'", role.as_str()));

    let updated = moderation_service::update_user_role_tx(
        state.db(),
        admin_user.user.id,
        target_user_id,
        role,
        &reason,
        None,
    )
    .await?;

    if updated.is_none() {
        return Err(AdminError::NotFound(format!(
            "User '{}' not found",
            target_user_id
        )));
    }

    Ok(Redirect::to(&users_redirect_url(
        form.q.as_deref(),
        form.page,
        form.per_page,
    ))
    .into_response())
}

pub async fn ban_user_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Path(target_user_id): Path<Uuid>,
    Form(form): Form<BanUserForm>,
) -> Result<Response, AdminError> {
    if target_user_id == admin_user.user.id {
        return Err(AdminError::BadRequest(
            "Cannot ban your own active account.".to_string(),
        ));
    }

    if target_user_id.is_nil() {
        return Err(AdminError::BadRequest(
            "Cannot ban the system Anonymous user.".to_string(),
        ));
    }

    let target_user = moderation_service::find_user_by_id(state.db(), target_user_id)
        .await?
        .ok_or_else(|| AdminError::NotFound(format!("User '{}' not found", target_user_id)))?;

    // Protect administrative accounts
    if target_user.role == UserRole::Admin {
        return Err(AdminError::Forbidden(
            "Cannot ban an Administrator account. Demote the user first.".to_string(),
        ));
    }

    // Only Administrators can ban Moderator accounts
    if target_user.role == UserRole::Moderator && !admin_user.is_super_admin {
        return Err(AdminError::Forbidden(
            "Only Administrators can ban Moderator accounts.".to_string(),
        ));
    }

    let reason = form.reason.trim();
    if reason.is_empty() {
        return Err(AdminError::BadRequest(
            "A reason is required when banning an identity.".to_string(),
        ));
    }

    let is_nuke = matches!(
        form.mode
            .as_deref()
            .map(|m| m.trim().to_lowercase())
            .as_deref(),
        Some("nuke" | "ban_and_nuke" | "ban_and_nuke_user")
    );

    if is_nuke {
        moderation_service::ban_and_nuke_user_tx(
            state.db(),
            admin_user.user.id,
            target_user_id,
            reason,
            None,
            &state.config().pepper_secret,
        )
        .await?;
    } else {
        moderation_service::ban_user_tx(
            state.db(),
            admin_user.user.id,
            target_user_id,
            reason,
            None,
            &state.config().pepper_secret,
        )
        .await?;
    }

    Ok(Redirect::to(&users_redirect_url(
        form.q.as_deref(),
        form.page,
        form.per_page,
    ))
    .into_response())
}

pub async fn unban_user_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Path(target_user_id): Path<Uuid>,
    Form(form): Form<UnbanUserForm>,
) -> Result<Response, AdminError> {
    if !admin_user.is_super_admin {
        return Err(AdminError::Forbidden(
            "Only Administrators can override or revert user bans.".to_string(),
        ));
    }

    if target_user_id.is_nil() {
        return Err(AdminError::BadRequest(
            "Cannot unban the system Anonymous user.".to_string(),
        ));
    }

    let reason = form.reason.trim();
    if reason.is_empty() {
        return Err(AdminError::BadRequest(
            "A reason is required when overriding a ban.".to_string(),
        ));
    }

    let updated = moderation_service::unban_user_tx(
        state.db(),
        admin_user.user.id,
        target_user_id,
        reason,
        None,
        &state.config().pepper_secret,
    )
    .await?;

    if updated.is_none() {
        return Err(AdminError::NotFound(format!(
            "User '{}' not found",
            target_user_id
        )));
    }

    Ok(Redirect::to(&users_redirect_url(
        form.q.as_deref(),
        form.page,
        form.per_page,
    ))
    .into_response())
}
