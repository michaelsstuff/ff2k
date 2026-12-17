pub mod auth_web;
pub mod author_web;
pub mod fandoms_web;
pub mod home;
pub mod legal;
pub mod profile_web;
pub mod recommendations_web;
pub mod seo;
pub mod well_known;
pub mod works_web;

use crate::state::AppState;
use axum::{
    response::Redirect,
    routing::{get, post},
    Router,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(home::index_handler))
        .route(
            "/login",
            get(auth_web::login_page).post(auth_web::login_submit),
        )
        .route(
            "/register",
            get(auth_web::register_page).post(auth_web::register_submit),
        )
        .route("/verify-email/pending", get(auth_web::verify_pending_page))
        .route(
            "/verify-email",
            get(auth_web::verify_email_page).post(auth_web::verify_email_submit),
        )
        .route(
            "/verify-email/resend",
            post(auth_web::resend_verification_submit),
        )
        .route(
            "/forgot-password",
            get(auth_web::forgot_password_page).post(auth_web::forgot_password_submit),
        )
        .route(
            "/reset-password",
            get(auth_web::reset_password_page).post(auth_web::reset_password_submit),
        )
        .route("/auth/google", get(auth_web::oauth_google_start))
        .route(
            "/auth/google/callback",
            get(auth_web::oauth_google_callback),
        )
        .route("/auth/apple", get(auth_web::oauth_apple_start))
        .route("/auth/apple/callback", post(auth_web::oauth_apple_callback))
        .route(
            "/auth/oauth/complete",
            get(auth_web::oauth_complete_page).post(auth_web::oauth_complete_submit),
        )
        .route("/logout", get(auth_web::logout_page))
        .route(
            "/profile",
            get(profile_web::profile_page).post(profile_web::profile_submit),
        )
        .route(
            "/profile/identities/:provider/unlink",
            post(profile_web::unlink_identity_web),
        )
        .route("/author/become-author", post(profile_web::become_author))
        .route("/author/dashboard", get(profile_web::author_dashboard))
        .route(
            "/author/works/new",
            get(author_web::new_work_page).post(author_web::new_work_submit),
        )
        .route(
            "/author/works/:id/edit",
            get(author_web::edit_work_page).post(author_web::edit_work_submit),
        )
        .route(
            "/author/works/:id/delete",
            post(author_web::delete_work_submit),
        )
        .route(
            "/author/works/:id/chapters",
            get(author_web::chapters_list_page),
        )
        .route(
            "/author/works/:id/chapters/new",
            get(author_web::new_chapter_page).post(author_web::new_chapter_submit),
        )
        .route(
            "/author/works/:id/chapters/:seq/edit",
            get(author_web::edit_chapter_page).post(author_web::edit_chapter_submit),
        )
        .route(
            "/author/works/:id/chapters/:seq/delete",
            post(author_web::delete_chapter_submit),
        )
        .route(
            "/users/:username/likes",
            get(profile_web::public_likes_page),
        )
        .route(
            "/users/:username/reading-list",
            get(profile_web::public_reading_list_page),
        )
        .route(
            "/profile/clear-reading-history",
            post(profile_web::clear_reading_history_web),
        )
        .route("/reports", post(profile_web::submit_report_web))
        .route("/search", get(works_web::list_works_web))
        .route("/works/:slug", get(works_web::get_work_web))
        .route(
            "/works/:slug/export/epub",
            get(works_web::download_epub_web),
        )
        .route("/works/:slug/export/pdf", get(works_web::download_pdf_web))
        .route(
            "/works/:slug/export/:format/generate",
            post(works_web::generate_export_web),
        )
        .route(
            "/works/:slug/export-status",
            get(works_web::get_export_status_web),
        )
        .route(
            "/works/:slug/like-button",
            get(works_web::get_like_button_web),
        )
        .route("/works/:slug/like", post(works_web::post_work_like_web))
        .route("/works/:slug/view", post(works_web::post_work_view_web))
        .route(
            "/works/:slug/recommendations",
            get(recommendations_web::work_recommendations_partial),
        )
        .route(
            "/works/:slug/vibe-vote",
            post(recommendations_web::post_vibe_vote_web),
        )
        .route(
            "/recommendations/:work_id/dismiss",
            post(recommendations_web::post_dismiss_recommendation_web),
        )
        .route(
            "/about/recommendations",
            get(recommendations_web::about_recommendations_handler),
        )
        .route(
            "/works/:slug/chapters/:seq",
            get(works_web::read_chapter_web),
        )
        .route("/fandoms", get(fandoms_web::list_fandoms_web))
        .route("/fandoms/:slug", get(fandoms_web::get_fandom_web))
        .route("/legal/privacy", get(legal::privacy_handler))
        .route("/legal/tos", get(legal::tos_handler))
        .route("/robots.txt", get(seo::robots_txt_handler))
        .route("/sitemap.xml", get(seo::sitemap_index_handler))
        .route("/sitemap-pages.xml", get(seo::sitemap_pages_handler))
        .route("/sitemap-works.xml", get(seo::sitemap_works_handler))
        .route("/sitemap-fandoms.xml", get(seo::sitemap_fandoms_handler))
        .route("/sitemap-users.xml", get(seo::sitemap_users_handler))
        .route("/sitemap-authors.xml", get(seo::sitemap_users_handler))
        .route(
            "/security.txt",
            get(|| async { Redirect::permanent("/.well-known/security.txt") }),
        )
        .route(
            "/.well-known/security.txt",
            get(well_known::security_txt_handler),
        )
        .route("/.well-known/pgp-key.txt", get(well_known::pgp_key_handler))
        .route(
            "/.well-known/change-password",
            get(well_known::change_password_handler),
        )
        .route(
            "/.well-known/apple-app-site-association",
            get(well_known::apple_app_site_handler),
        )
        .route(
            "/.well-known/apple-developer-domain-association.txt",
            get(well_known::apple_domain_association_handler),
        )
        .route(
            "/.well-known/assetlinks.json",
            get(well_known::assetlinks_handler),
        )
        .route(
            "/.well-known/traffic-advice",
            get(well_known::traffic_advice_handler),
        )
        .route(
            "/.well-known/openid-configuration",
            get(well_known::openid_configuration_handler),
        )
        .route("/.well-known/jwks.json", get(well_known::jwks_handler))
        .route("/.well-known/webfinger", get(well_known::webfinger_handler))
}
