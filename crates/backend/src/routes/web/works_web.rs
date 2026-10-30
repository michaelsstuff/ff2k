use crate::{
    error::render_html_error,
    extractors::{AgeGateContext, EdgeGeo, SessionAuth},
    routes::web::home::WorkViewItem,
    services::{
        reading_progress_service,
        work_service::{self, WorkFullMetadata},
    },
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{Redirect, Response},
};
use serde::Deserialize;
use shared::{
    models::{
        calculate_reading_time_minutes, format_reading_time, ContentRating, WorkProgressResponse,
    },
    AppError,
};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct WorkDetailQuery {
    pub export_queued: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct WorksBrowseQuery {
    pub q: Option<String>,
    pub sort: Option<shared::models::WorkSortOrder>,
    pub fandom: Option<String>,
}

#[derive(Template)]
#[template(path = "works/list.html")]
pub struct WorksListTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub country_code: String,
    pub works: Vec<WorkViewItem>,
    pub current_sort: String,
    pub current_q: String,
}

#[derive(Template)]
#[template(path = "works/detail.html")]
pub struct WorkDetailTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    pub is_logged_in: bool,
    pub work: WorkFullMetadata,
    pub rating_str: String,
    pub rating_class: String,
    pub chapters: Vec<ChapterItem>,
    pub reading_progress: Option<WorkProgressResponse>,
    pub total_reading_time_formatted: String,
    pub epub_available: bool,
    pub pdf_available: bool,
    pub is_generating: bool,
    pub export_message: Option<String>,
    pub turnstile_site_key: Option<String>,
}

#[derive(Template)]
#[template(path = "works/export_buttons.html")]
pub struct ExportButtonsTemplate {
    pub is_logged_in: bool,
    pub work_slug: String,
    pub epub_available: bool,
    pub pdf_available: bool,
    pub is_generating: bool,
    pub poll_epub: bool,
    pub poll_pdf: bool,
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ExportStatusQuery {
    pub poll_epub: Option<bool>,
    pub poll_pdf: Option<bool>,
}

pub struct ChapterItem {
    pub id: Uuid,
    pub sequence_number: i32,
    pub title: String,
    pub word_count: i32,
    pub reading_time_formatted: String,
    pub is_completed: bool,
}

#[derive(Template)]
#[template(path = "works/read.html")]
pub struct ChapterReadTemplate {
    pub current_username: String,
    pub current_user_role: String,
    pub current_theme: String,
    #[allow(dead_code)]
    pub work_id: Uuid,
    pub work_slug: String,
    pub work_title: String,
    pub work_rating: ContentRating,
    pub total_chapters: i32,
    pub likes_count: i32,
    pub chapter: ChapterReadItem,
    pub chapters: Vec<ChapterItem>,
    pub reading_progress_enabled: bool,
    pub chapter_reading_time: String,
    pub initial_progress_percent: f64,
    pub engagement_token: String,
    pub turnstile_site_key: Option<String>,
}

impl ChapterReadTemplate {
    pub fn initial_progress_percent_int(&self) -> i64 {
        self.initial_progress_percent as i64
    }
}

pub struct ChapterReadItem {
    pub id: Uuid,
    pub sequence_number: i32,
    pub title: String,
    pub content_html: String,
    pub word_count: i32,
    pub authors_note_before: String,
    pub authors_note_after: String,
}

pub async fn list_works_web(
    State(state): State<AppState>,
    Query(query): Query<WorksBrowseQuery>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> impl IntoResponse {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();

    let works = work_service::list_published_works(
        &state,
        work_service::ListWorksFilter {
            fandom_id: None,
            fandom_slug: query.fandom.clone(),
            query: query.q.clone(),
            sort: query.sort,
            is_adult_verified: age_ctx.is_adult_verified,
            limit: 50,
            offset: 0,
        },
    )
    .await
    .unwrap_or_default();

    let mut work_items = Vec::with_capacity(works.len());
    for w in works {
        if let Ok(meta) = work_service::fetch_work_full_metadata(&state, w).await {
            work_items.push(WorkViewItem::from(meta));
        }
    }

    let current_q = query.q.unwrap_or_default();
    let current_sort = query.sort.unwrap_or_default().as_str().to_string();

    WorksListTemplate {
        current_username,
        current_user_role,
        current_theme: session_auth.theme().to_string(),
        country_code: geo.country_code,
        works: work_items,
        current_sort,
        current_q,
    }
}

pub async fn get_work_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<WorkDetailQuery>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let wpm = session_auth
        .user
        .as_ref()
        .map(|u| u.reading_speed_wpm)
        .unwrap_or(200);

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        let is_logged_in = session_auth.user.is_some();
        let current_url = format!("/works/{}", slug);
        let (action_url, action_label) = if is_logged_in {
            (
                format!("/users/{}", session_auth.username()),
                "Update Age Settings".to_string(),
            )
        } else {
            (
                format!("/login?next={}", current_url),
                "Log in to Verify".to_string(),
            )
        };

        return crate::error::render_html_error_with_action(
            StatusCode::FORBIDDEN,
            "Age verification is required to view this adult content.".to_string(),
            action_url,
            action_label,
            current_username,
            current_user_role,
        );
    }

    let meta = match work_service::fetch_work_full_metadata(&state, work.clone()).await {
        Ok(m) => m,
        Err(e) => return render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let chapters = work_service::fetch_published_chapters(&state, work.id)
        .await
        .unwrap_or_default();

    // Query user's completed chapters if logged in
    let completed_sequences = if let Some(ref user) = session_auth.user {
        reading_progress_service::get_completed_chapter_sequences(&state, user.id, work.id)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let chapter_items = chapters
        .into_iter()
        .map(|c| {
            let reading_time =
                format_reading_time(calculate_reading_time_minutes(c.word_count, wpm));
            let is_completed = completed_sequences.contains(&c.sequence_number);
            ChapterItem {
                id: c.id,
                sequence_number: c.sequence_number,
                title: c.title,
                word_count: c.word_count,
                reading_time_formatted: reading_time,
                is_completed,
            }
        })
        .collect();

    let reading_progress = if session_auth.user.is_some() {
        reading_progress_service::get_work_reading_progress(
            &state,
            session_auth.user.as_ref(),
            work.id,
            1,
        )
        .await
        .ok()
    } else {
        None
    };

    let total_reading_time_formatted =
        format_reading_time(calculate_reading_time_minutes(work.word_count, wpm));

    let is_logged_in = session_auth.user.is_some();
    let (epub_available, pdf_available) = if is_logged_in {
        match shared::services::export_service::get_work_export_status(
            state.db(),
            state.storage(),
            work.id,
        )
        .await
        {
            Ok(status) => (status.epub_available, status.pdf_available),
            Err(_) => (false, false),
        }
    } else {
        (false, false)
    };

    let is_generating = query.export_queued.is_some();
    let export_message = match query.export_queued.as_deref() {
        Some("epub") => {
            Some("⏳ EPUB compilation in progress... checking automatically...".to_string())
        }
        Some("pdf") => {
            Some("⏳ PDF compilation in progress... checking automatically...".to_string())
        }
        _ => None,
    };

    let template = WorkDetailTemplate {
        current_username,
        current_user_role,
        current_theme: session_auth.theme().to_string(),
        is_logged_in,
        work: meta,
        rating_str: work.rating.display_name().to_string(),
        rating_class: work.rating.css_class().to_string(),
        chapters: chapter_items,
        reading_progress,
        total_reading_time_formatted,
        epub_available,
        pdf_available,
        is_generating,
        export_message,
        turnstile_site_key: state.config().turnstile_site_key.clone(),
    };

    template.into_response()
}

pub async fn download_epub_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return render_html_error(
            StatusCode::FORBIDDEN,
            "Age verification is required to download this adult content.".to_string(),
        );
    }

    match shared::services::export_service::request_export(
        state.db(),
        state.storage(),
        state.redis(),
        state.dispatcher(),
        user.id,
        work.id,
        &work.slug,
        shared::services::export_service::ExportFormat::Epub,
    )
    .await
    {
        Ok(shared::services::export_service::ExportStatus::Ready { download_url, .. }) => (
            StatusCode::TEMPORARY_REDIRECT,
            [
                (header::LOCATION, download_url),
                (
                    header::CACHE_CONTROL,
                    "no-store, no-cache, must-revalidate".to_string(),
                ),
                (header::PRAGMA, "no-cache".to_string()),
                (header::EXPIRES, "0".to_string()),
            ],
        )
            .into_response(),
        Ok(shared::services::export_service::ExportStatus::Queued) => {
            Redirect::to(&format!("/works/{}?export_queued=epub", work.slug)).into_response()
        }
        Err(AppError::RateLimitExceeded) => render_html_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Daily export quota exceeded. Please try again tomorrow.".to_string(),
        ),
        Err(e) => render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn download_pdf_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let user = match session_auth.require_user_web() {
        Ok(u) => u,
        Err(redirect) => return redirect.into_response(),
    };

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return render_html_error(
            StatusCode::FORBIDDEN,
            "Age verification is required to download this adult content.".to_string(),
        );
    }

    match shared::services::export_service::request_export(
        state.db(),
        state.storage(),
        state.redis(),
        state.dispatcher(),
        user.id,
        work.id,
        &work.slug,
        shared::services::export_service::ExportFormat::Pdf,
    )
    .await
    {
        Ok(shared::services::export_service::ExportStatus::Ready { download_url, .. }) => (
            StatusCode::TEMPORARY_REDIRECT,
            [
                (header::LOCATION, download_url),
                (
                    header::CACHE_CONTROL,
                    "no-store, no-cache, must-revalidate".to_string(),
                ),
                (header::PRAGMA, "no-cache".to_string()),
                (header::EXPIRES, "0".to_string()),
            ],
        )
            .into_response(),
        Ok(shared::services::export_service::ExportStatus::Queued) => {
            Redirect::to(&format!("/works/{}?export_queued=pdf", work.slug)).into_response()
        }
        Err(AppError::RateLimitExceeded) => render_html_error(
            StatusCode::TOO_MANY_REQUESTS,
            "Daily export quota exceeded. Please try again tomorrow.".to_string(),
        ),
        Err(e) => render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

pub async fn generate_export_web(
    State(state): State<AppState>,
    Path((slug, format_type)): Path<(String, String)>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => {
            return ExportButtonsTemplate {
                is_logged_in: false,
                work_slug: slug,
                epub_available: false,
                pdf_available: false,
                is_generating: false,
                poll_epub: false,
                poll_pdf: false,
                message: Some("⚠️ Please log in to generate e-books.".to_string()),
            }
            .into_response()
        }
    };

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let export_fmt = match shared::services::export_service::ExportFormat::parse(&format_type) {
        Ok(f) => f,
        Err(_) => return (StatusCode::BAD_REQUEST, "Unsupported export format").into_response(),
    };

    let status = shared::services::export_service::get_work_export_status(
        state.db(),
        state.storage(),
        work.id,
    )
    .await
    .unwrap_or(shared::services::export_service::WorkExportStatus {
        epub_available: false,
        pdf_available: false,
    });

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return ExportButtonsTemplate {
            is_logged_in: true,
            work_slug: work.slug,
            epub_available: status.epub_available,
            pdf_available: status.pdf_available,
            is_generating: false,
            poll_epub: false,
            poll_pdf: false,
            message: Some(
                "⚠️ Age verification is required to generate exports for adult content."
                    .to_string(),
            ),
        }
        .into_response();
    }

    if let Err(e) = shared::services::export_service::queue_export(
        state.redis(),
        state.dispatcher(),
        user.id,
        work.id,
        export_fmt,
    )
    .await
    {
        return ExportButtonsTemplate {
            is_logged_in: true,
            work_slug: work.slug,
            epub_available: status.epub_available,
            pdf_available: status.pdf_available,
            is_generating: false,
            poll_epub: false,
            poll_pdf: false,
            message: Some(format!("⚠️ {}", e)),
        }
        .into_response();
    }

    let is_epub = export_fmt == shared::services::export_service::ExportFormat::Epub;
    let is_pdf = export_fmt == shared::services::export_service::ExportFormat::Pdf;
    let poll_epub = is_epub;
    let poll_pdf = is_pdf;

    let template = ExportButtonsTemplate {
        is_logged_in: true,
        work_slug: work.slug,
        epub_available: status.epub_available,
        pdf_available: status.pdf_available,
        is_generating: true,
        poll_epub,
        poll_pdf,
        message: Some(format!(
            "⏳ {} compilation in progress... checking automatically...",
            format_type.to_uppercase()
        )),
    };

    template.into_response()
}

pub async fn get_export_status_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<ExportStatusQuery>,
    session_auth: SessionAuth,
) -> Response {
    let is_logged_in = session_auth.user.is_some();
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let (epub_available, pdf_available) = if is_logged_in {
        match shared::services::export_service::get_work_export_status(
            state.db(),
            state.storage(),
            work.id,
        )
        .await
        {
            Ok(s) => (s.epub_available, s.pdf_available),
            Err(_) => (false, false),
        }
    } else {
        (false, false)
    };

    let poll_epub = query.poll_epub.unwrap_or(false);
    let poll_pdf = query.poll_pdf.unwrap_or(false);

    let epub_pending = poll_epub && !epub_available;
    let pdf_pending = poll_pdf && !pdf_available;
    let is_generating = epub_pending || pdf_pending;

    let message = if is_generating {
        Some("⏳ Compilation in progress... checking automatically...".to_string())
    } else if (poll_epub && epub_available) || (poll_pdf && pdf_available) {
        Some("✅ E-Book ready for download!".to_string())
    } else {
        None
    };

    let template = ExportButtonsTemplate {
        is_logged_in,
        work_slug: work.slug,
        epub_available,
        pdf_available,
        is_generating,
        poll_epub: epub_pending,
        poll_pdf: pdf_pending,
        message,
    };

    template.into_response()
}

pub async fn read_chapter_web(
    State(state): State<AppState>,
    Path((slug, seq)): Path<(String, i32)>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let current_username = session_auth.username();
    let current_user_role = session_auth.role_str();
    let wpm = session_auth
        .user
        .as_ref()
        .map(|u| u.reading_speed_wpm)
        .unwrap_or(200);

    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        let is_logged_in = session_auth.user.is_some();
        let current_url = format!("/works/{}/chapters/{}", slug, seq);
        let (action_url, action_label) = if is_logged_in {
            (
                format!("/users/{}", session_auth.username()),
                "Update Age Settings".to_string(),
            )
        } else {
            (
                format!("/login?next={}", current_url),
                "Log in to Verify".to_string(),
            )
        };

        return crate::error::render_html_error_with_action(
            StatusCode::FORBIDDEN,
            "Age verification is required to view this adult content.".to_string(),
            action_url,
            action_label,
            current_username,
            current_user_role,
        );
    }

    // Privacy-preserving unique view tracking in Redis
    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let subnet = shared::crypto::mask_ip_to_subnet(&client_ip);
    let engagement_token =
        shared::crypto::sign_engagement_token(&work.id, &subnet, &state.config().edge_hmac_secret);

    let chapter = match work_service::get_chapter_details(&state, work.id, seq).await {
        Ok(c) => c,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let reading_progress_enabled = session_auth
        .user
        .as_ref()
        .map(|u| u.reading_history_enabled)
        .unwrap_or(false);

    let reading_progress = if reading_progress_enabled {
        reading_progress_service::get_work_reading_progress(
            &state,
            session_auth.user.as_ref(),
            work.id,
            seq,
        )
        .await
        .ok()
    } else {
        None
    };

    let initial_progress_percent = reading_progress
        .as_ref()
        .map(|p| p.chapter_progress_percent)
        .unwrap_or(0.0);

    let chapter_reading_time =
        format_reading_time(calculate_reading_time_minutes(chapter.word_count, wpm));

    let all_chapters = work_service::fetch_published_chapters(&state, work.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            let reading_time =
                format_reading_time(calculate_reading_time_minutes(c.word_count, wpm));
            ChapterItem {
                id: c.id,
                sequence_number: c.sequence_number,
                title: c.title,
                word_count: c.word_count,
                reading_time_formatted: reading_time,
                is_completed: false,
            }
        })
        .collect();

    let template = ChapterReadTemplate {
        current_username,
        current_user_role,
        current_theme: session_auth.theme().to_string(),
        work_id: work.id,
        work_slug: work.slug,
        work_title: work.title,
        work_rating: work.rating,
        total_chapters: work.chapter_count,
        likes_count: work.likes_count,
        chapter: ChapterReadItem {
            id: chapter.id,
            sequence_number: chapter.sequence_number,
            title: chapter.title,
            content_html: chapter.content_html,
            word_count: chapter.word_count,
            authors_note_before: chapter.authors_note_before.unwrap_or_default(),
            authors_note_after: chapter.authors_note_after.unwrap_or_default(),
        },
        chapters: all_chapters,
        reading_progress_enabled,
        chapter_reading_time,
        initial_progress_percent,
        engagement_token,
        turnstile_site_key: state.config().turnstile_site_key.clone(),
    };

    template.into_response()
}

#[derive(Template)]
#[template(path = "works/like_button.html")]
pub struct LikeButtonTemplate {
    pub work_slug: String,
    pub token: String,
    pub likes_count: i32,
}

#[derive(Template)]
#[template(path = "works/liked_button.html")]
pub struct LikedButtonTemplate {
    pub work_slug: String,
    pub likes_count: i32,
}

#[derive(Debug, serde::Deserialize)]
pub struct LikeSubmitForm {
    pub token: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct ViewSubmitForm {
    pub token: Option<String>,
}

pub async fn post_work_view_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    geo: EdgeGeo,
    axum::Form(form): axum::Form<ViewSubmitForm>,
) -> Response {
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());

    match crate::services::views_service::record_work_view(
        &state,
        work.id,
        &client_ip,
        form.token.as_deref(),
    )
    .await
    {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => render_html_error(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

pub async fn get_like_button_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    geo: EdgeGeo,
    _session_auth: SessionAuth,
) -> Response {
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let subnet = shared::crypto::mask_ip_to_subnet(&client_ip);
    let token = shared::crypto::sign_engagement_token_with_timestamp(
        &work.id,
        &subnet,
        &state.config().edge_hmac_secret,
        chrono::Utc::now().timestamp() - 10,
    );

    let template = LikeButtonTemplate {
        work_slug: work.slug,
        token,
        likes_count: work.likes_count,
    };

    template.into_response()
}

pub async fn post_work_like_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    geo: EdgeGeo,
    session_auth: SessionAuth,
    axum::Form(form): axum::Form<LikeSubmitForm>,
) -> Response {
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let client_ip = geo.client_ip.unwrap_or_else(|| "127.0.0.1".to_string());
    let user_opt = session_auth.user.as_ref();

    match crate::services::likes_service::record_work_like(
        &state,
        work.id,
        user_opt,
        &client_ip,
        form.token.as_deref(),
    )
    .await
    {
        Ok((new_count, _)) => {
            let template = LikedButtonTemplate {
                work_slug: work.slug,
                likes_count: new_count,
            };
            template.into_response()
        }
        Err(e) => render_html_error(StatusCode::TOO_MANY_REQUESTS, e.to_string()),
    }
}
