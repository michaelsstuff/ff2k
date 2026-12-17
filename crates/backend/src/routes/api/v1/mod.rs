pub mod auth;
pub mod health;
pub mod reading_progress;
pub mod recommendations;
pub mod reports;
pub mod tags;
pub mod tokens;
pub mod users;
pub mod works;

use crate::state::AppState;
use axum::{
    routing::{delete, get, post, put},
    Router,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health::health_check))
        // Auth endpoints
        .route("/auth/register", post(auth::register))
        .route("/auth/verify-email", post(auth::verify_email))
        .route("/auth/resend-verification", post(auth::resend_verification))
        .route("/auth/forgot-password", post(auth::forgot_password))
        .route("/auth/reset-password", post(auth::reset_password))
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
        .route("/works/:work_id/view", post(works::record_work_view_api))
        .route("/works/:work_id/chapters", post(works::create_chapter))
        .route("/works/:work_id/chapters/:seq", get(works::get_chapter))
        .route(
            "/works/:work_id/export/status",
            get(works::get_work_export_status),
        )
        .route(
            "/works/:work_id/export/:format",
            post(works::queue_work_export_api),
        )
        .route("/works/:work_id/export/epub", get(works::download_epub_api))
        .route("/works/:work_id/export/pdf", get(works::download_pdf_api))
        .route(
            "/works/:work_id/progress",
            get(reading_progress::get_work_progress).delete(reading_progress::delete_work_progress),
        )
        .route(
            "/works/:work_id/chapters/:seq/progress",
            put(reading_progress::update_chapter_progress_session),
        )
        .route("/tags/taxonomy", get(tags::list_taxonomy))
        .route("/tags/search", get(tags::search_tags))
        .route(
            "/tags/fandoms/:fandom_id/scoped",
            get(tags::list_fandom_scoped_tags),
        )
        // User preferences & Reading History
        .route(
            "/users/me",
            get(users::get_current_user).patch(users::update_user_preferences),
        )
        .route(
            "/users/me/reading-history",
            get(reading_progress::get_my_reading_history)
                .delete(reading_progress::clear_reading_history),
        )
        .route(
            "/users/preferences/theme",
            post(users::update_theme_preference),
        )
        .route(
            "/users/:username/reading-list",
            get(reading_progress::get_public_reading_list),
        )
        // User reporting endpoints
        .route("/reports", post(reports::submit_user_report))
        .route("/reports/me", get(reports::list_my_reports))
        // Recommendation & Anonymous Vibe Voting endpoints
        .route(
            "/works/:work_id/recommendations",
            get(recommendations::get_work_recommendations),
        )
        .route("/works/:work_id/vibe", get(recommendations::get_work_vibe))
        .route(
            "/works/:work_id/vibe-vote",
            post(recommendations::submit_vibe_vote),
        )
        .route(
            "/recommendations/:work_id/dismiss",
            post(recommendations::dismiss_recommendation),
        )
        .route(
            "/recommendations/for-you",
            get(recommendations::get_for_you_recommendations),
        )
        .route(
            "/recommendations/status",
            get(recommendations::get_recommendation_status),
        )
}
