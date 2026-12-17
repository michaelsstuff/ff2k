pub mod v1;

use crate::{
    routes::api::v1::{
        auth::{
            __path_forgot_password, __path_hard_delete_account, __path_login, __path_logout,
            __path_orphan_account, __path_register, __path_resend_verification,
            __path_reset_password, __path_verify_email,
        },
        health::{__path_health_check, HealthResponse},
        reading_progress::{
            __path_clear_reading_history, __path_delete_work_progress,
            __path_get_my_reading_history, __path_get_public_reading_list,
            __path_get_work_progress, __path_update_chapter_progress_session,
            ReadingHistoryListResponse,
        },
        recommendations::{
            __path_dismiss_recommendation, __path_get_for_you_recommendations,
            __path_get_recommendation_status, __path_get_work_recommendations,
            __path_get_work_vibe, __path_submit_vibe_vote,
        },
        reports::{__path_list_my_reports, __path_submit_user_report},
        tags::{
            __path_list_fandom_scoped_tags, __path_list_taxonomy, __path_search_tags,
            ScopedTagListResponse, TagSearchResponse, TagTaxonomyResponse,
        },
        tokens::{
            __path_create_personal_access_token, __path_list_personal_access_tokens,
            __path_revoke_personal_access_token, PatListResponse,
        },
        users::{
            __path_get_current_user, __path_update_theme_preference,
            __path_update_user_preferences, UserProfileResponse,
        },
        works::{
            __path_create_chapter, __path_create_work, __path_download_epub_api,
            __path_download_pdf_api, __path_get_chapter, __path_get_work,
            __path_get_work_export_status, __path_like_work_api, __path_list_works,
            __path_queue_work_export_api, __path_record_work_view_api, ExportQueuedResponse,
            ExportReadyResponse, ExportStatusQueuedResponse, LikeWorkApiRequest, LikeWorkResponse,
            RecordViewApiRequest, WorkExportStatusResponse, WorkListResponse, WorkResponse,
        },
    },
    state::AppState,
};
use axum::Router;
use shared::models::recommendation::{
    ForYouResponse, ForYouShelf, PmiGateMode, RecommendationEngineStatusDto, RecommendationItem,
    RecommendationMode, StaleReadingReminder, SubmitVibeVoteRequest, SubmitVibeVoteResponse,
    VibeTallyItem, WorkRecommendationsResponse, WorkVibeSummary,
};
use shared::models::{
    AuthResponse, ChapterDetailsResponse, CompletionStatus, ContentRating, CreateChapterRequest,
    CreatePatRequest, CreateUserReportRequest, CreateWorkRequest, Fandom, FandomTag,
    ForgotPasswordRequest, GlobalTag, GlobalTagType, LinkedIdentitySummary, LoginRequest,
    OAuthCompleteRequest, PatCreatedResponse, PatListItem, ReadingHistoryItem, ReadingTimeEstimate,
    RegisterPendingResponse, RegisterRequest, ReportCategory, ReportTarget,
    ResendVerificationRequest, ResetPasswordRequest, ScopedTag, ScopedTagType,
    UpdatePreferencesRequest, UpdateReadingProgressRequest, UserReadingState,
    UserReportListResponse, UserReportResponse, UserReportStatus, UserRole, UserStatus,
    VerifyEmailRequest, WorkProgressResponse, WorkSortOrder, WorkStatus, WorkTag,
};

use utoipa::{
    openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme},
    Modify, OpenApi,
};

struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "session_cookie",
                SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new("ff2k_session"))),
            );
            components.add_security_scheme(
                "bearer_auth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("PAT")
                        .build(),
                ),
            );
        }
    }
}

#[derive(OpenApi)]
#[openapi(
    modifiers(&SecurityAddon),
    paths(
        health_check,
        register,
        verify_email,
        resend_verification,
        forgot_password,
        reset_password,
        login,
        logout,
        orphan_account,
        hard_delete_account,
        create_personal_access_token,
        list_personal_access_tokens,
        revoke_personal_access_token,
        list_works,
        get_work,
        create_work,
        create_chapter,
        get_chapter,
        record_work_view_api,
        like_work_api,
        get_work_export_status,
        queue_work_export_api,
        download_epub_api,
        download_pdf_api,
        get_work_progress,
        delete_work_progress,
        update_chapter_progress_session,
        get_my_reading_history,
        clear_reading_history,
        get_public_reading_list,
        list_taxonomy,
        search_tags,
        list_fandom_scoped_tags,
        get_current_user,
        update_user_preferences,
        update_theme_preference,
        submit_user_report,
        list_my_reports,
        get_work_recommendations,
        get_work_vibe,
        submit_vibe_vote,
        dismiss_recommendation,
        get_for_you_recommendations,
        get_recommendation_status
    ),
    components(schemas(
        shared::models::ApiErrorResponse,
        shared::models::ApiErrorDetail,
        HealthResponse,
        RegisterRequest,
        RegisterPendingResponse,
        VerifyEmailRequest,
        ResendVerificationRequest,
        ForgotPasswordRequest,
        ResetPasswordRequest,
        OAuthCompleteRequest,
        LinkedIdentitySummary,
        LoginRequest,
        AuthResponse,
        CreatePatRequest,
        PatCreatedResponse,
        PatListItem,
        UpdatePreferencesRequest,
        shared::models::UpdateThemePreferenceRequest,
        UserProfileResponse,
        CreateWorkRequest,
        CreateChapterRequest,
        ChapterDetailsResponse,
        WorkResponse,
        WorkListResponse,
        LikeWorkResponse,
        RecordViewApiRequest,
        LikeWorkApiRequest,
        ContentRating,
        WorkStatus,
        CompletionStatus,
        WorkSortOrder,
        UserReadingState,
        ReadingTimeEstimate,
        WorkProgressResponse,
        ReadingHistoryItem,
        ReadingHistoryListResponse,
        UpdateReadingProgressRequest,
        WorkExportStatusResponse,
        ExportQueuedResponse,
        ExportReadyResponse,
        ExportStatusQueuedResponse,
        GlobalTagType,
        ScopedTagType,
        GlobalTag,
        Fandom,
        FandomTag,
        WorkTag,
        ScopedTag,
        ScopedTagListResponse,
        TagSearchResponse,
        crate::services::tag_service::TagSearchItem,
        TagTaxonomyResponse,
        PatListResponse,
        UserRole,
        UserStatus,
        ReportTarget,
        ReportCategory,
        UserReportStatus,
        CreateUserReportRequest,
        UserReportResponse,
        UserReportListResponse,
        RecommendationMode,
        PmiGateMode,
        VibeTallyItem,
        WorkVibeSummary,
        SubmitVibeVoteRequest,
        SubmitVibeVoteResponse,
        RecommendationItem,
        WorkRecommendationsResponse,
        StaleReadingReminder,
        ForYouShelf,
        ForYouResponse,
        RecommendationEngineStatusDto
    )),
    tags(
        (name = "Health", description = "Service health check"),
        (name = "Auth", description = "Authentication and session management"),
        (name = "Tokens", description = "Personal access token management"),
        (name = "Works", description = "Fanfiction works, chapters, and exports"),
        (name = "Reading Progress", description = "User reading progress tracking and reading lists"),
        (name = "Tags", description = "Taxonomy, global tags, and fandom-scoped tags"),
        (name = "Users", description = "User profile and preference operations"),
        (name = "Moderation", description = "User reporting and moderation ticket tracking"),
        (name = "Recommendations", description = "Explainable hybrid recommendations and anonymous reader vibe voting")
    ),
    info(
        title = "FF2K Developer API",
        version = "1.0.0",
        description = "OpenAPI documentation for FF2K fanfiction platform REST API."
    )
)]
pub struct ApiDoc;

pub fn router() -> Router<AppState> {
    Router::new().nest("/v1", v1::router())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_openapi_spec_generation() {
        let openapi = ApiDoc::openapi();

        // Verify security schemes
        let components = openapi.components.as_ref().expect("components present");
        assert!(components.security_schemes.contains_key("session_cookie"));
        assert!(components.security_schemes.contains_key("bearer_auth"));

        // Verify expected paths
        let paths = &openapi.paths.paths;
        let expected_endpoints = [
            "/api/v1/health",
            "/api/v1/auth/register",
            "/api/v1/auth/verify-email",
            "/api/v1/auth/resend-verification",
            "/api/v1/auth/forgot-password",
            "/api/v1/auth/reset-password",
            "/api/v1/auth/login",
            "/api/v1/auth/logout",
            "/api/v1/auth/orphan",
            "/api/v1/auth/account",
            "/api/v1/tokens",
            "/api/v1/tokens/{token_id}",
            "/api/v1/works",
            "/api/v1/works/{work_id}",
            "/api/v1/works/{work_id}/like",
            "/api/v1/works/{work_id}/chapters",
            "/api/v1/works/{work_id}/chapters/{seq}",
            "/api/v1/works/{work_id}/export/status",
            "/api/v1/works/{work_id}/export/{format}",
            "/api/v1/works/{work_id}/export/epub",
            "/api/v1/works/{work_id}/export/pdf",
            "/api/v1/works/{work_id}/progress",
            "/api/v1/works/{work_id}/chapters/{seq}/progress",
            "/api/v1/tags/taxonomy",
            "/api/v1/tags/fandoms/{fandom_id}/scoped",
            "/api/v1/users/me",
            "/api/v1/users/me/reading-history",
            "/api/v1/users/{username}/reading-list",
            "/api/v1/reports",
            "/api/v1/reports/me",
        ];

        for endpoint in expected_endpoints {
            assert!(
                paths.contains_key(endpoint),
                "Missing endpoint in OpenAPI paths: {}",
                endpoint
            );
        }

        // Verify tags
        let tags = openapi.tags.as_ref().expect("tags present");
        let tag_names: Vec<&str> = tags.iter().map(|t| t.name.as_str()).collect();
        assert!(tag_names.contains(&"Health"));
        assert!(tag_names.contains(&"Auth"));
        assert!(tag_names.contains(&"Tokens"));
        assert!(tag_names.contains(&"Works"));
        assert!(tag_names.contains(&"Reading Progress"));
        assert!(tag_names.contains(&"Tags"));
        assert!(tag_names.contains(&"Users"));
        assert!(tag_names.contains(&"Moderation"));

        // Verify components contain newly refactored models
        assert!(components.schemas.contains_key("FandomTag"));
        assert!(components.schemas.contains_key("WorkTag"));
        assert!(components.schemas.contains_key("WorkListResponse"));
        assert!(components
            .schemas
            .contains_key("ReadingHistoryListResponse"));
        assert!(components.schemas.contains_key("PatListResponse"));
        assert!(components.schemas.contains_key("ScopedTagListResponse"));

        // Verify JSON serializability and absence of tuple anti-patterns
        let json_str = serde_json::to_string_pretty(&openapi).expect("valid JSON");
        assert!(!json_str.is_empty());
        assert!(
            !json_str.contains("\"items\": false"),
            "OpenAPI spec must not contain 'items: false' tuple anti-pattern"
        );
        assert!(
            !json_str.contains("\"prefixItems\""),
            "OpenAPI spec must not contain 'prefixItems' tuple anti-pattern"
        );
    }
}
