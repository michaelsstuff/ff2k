pub mod auth;
pub mod health;
pub mod tags;
pub mod tokens;
pub mod users;
pub mod works;

use crate::state::AppState;
use axum::{
    routing::{delete, get, post},
    Router,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health::health_check))
        // Auth endpoints
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/orphan", post(auth::orphan_account))
        .route("/auth/account", delete(auth::hard_delete_account))
        // Token management endpoints
        .route(
            "/tokens",
            post(tokens::create_personal_access_token).get(tokens::list_personal_access_tokens),
        )
        .route(
            "/tokens/:token_id",
            delete(tokens::revoke_personal_access_token),
        )
        // Content endpoints
        .route("/works", get(works::list_works).post(works::create_work))
        .route("/works/:work_id", get(works::get_work))
        .route("/works/:work_id/like", post(works::like_work_api))
        .route("/works/:work_id/chapters", post(works::create_chapter))
        .route("/works/:work_id/chapters/:seq", get(works::get_chapter))
        .route("/tags/taxonomy", get(tags::list_taxonomy))
        .route(
            "/tags/fandoms/:fandom_id/scoped",
            get(tags::list_fandom_scoped_tags),
        )
        // User preferences
        .route(
            "/users/me",
            get(users::get_current_user).patch(users::update_user_preferences),
        )
}
