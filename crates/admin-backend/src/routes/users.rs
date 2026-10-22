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
    models::{UserRole, UserStatus},
    services::moderation_service,
};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct UsersQuery {
    pub q: Option<String>,
    pub page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRoleForm {
    pub role: String,
    pub reason: Option<String>,
    pub q: Option<String>,
    pub page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct BanUserForm {
    pub reason: String,
    pub q: Option<String>,
    pub page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UnbanUserForm {
    pub reason: String,
    pub q: Option<String>,
    pub page: Option<i64>,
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
}

#[derive(Template)]
#[template(path = "users.html")]
pub struct UsersTemplate {
    pub active_tab: &'static str,
    pub current_user_email: String,
    pub current_user_role: &'static str,
    pub current_is_super_admin: bool,
    pub search_query: String,
    pub page: i64,
    pub has_prev_page: bool,
    pub has_next_page: bool,
    pub users: Vec<UserViewItem>,
}

fn users_redirect_url(q: Option<&str>, page: Option<i64>) -> String {
    let mut params = Vec::new();
    if let Some(query) = q.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        params.push(format!("q={}", urlencoding::encode(query)));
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
    let page = query.page.unwrap_or(1).max(1);
    let limit = 50;
    let offset = (page - 1) * limit;

    let mut users_db =
        moderation_service::list_users_for_admin(state.db(), query.q.as_deref(), limit + 1, offset)
            .await?;

    let has_next_page = users_db.len() > limit as usize;
    if has_next_page {
        users_db.truncate(limit as usize);
    }
    let has_prev_page = page > 1;

    let current_user_id = admin_user.user.id;
    let is_super_admin = admin_user.is_super_admin;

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
            }
        })
        .collect();

    let template = UsersTemplate {
        active_tab: "users",
        current_user_email: admin_user.email,
        current_user_role: admin_user.user.role.as_str(),
        current_is_super_admin: admin_user.is_super_admin,
        search_query: query.q.unwrap_or_default(),
        page,
        has_prev_page,
        has_next_page,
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

    Ok(Redirect::to(&users_redirect_url(form.q.as_deref(), form.page)).into_response())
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

    moderation_service::ban_and_nuke_user_tx(
        state.db(),
        admin_user.user.id,
        target_user_id,
        reason,
        None,
        &state.config().pepper_secret,
    )
    .await?;

    Ok(Redirect::to(&users_redirect_url(form.q.as_deref(), form.page)).into_response())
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

    Ok(Redirect::to(&users_redirect_url(form.q.as_deref(), form.page)).into_response())
}
