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
    body::Body,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{Redirect, Response},
};
use serde::Deserialize;
use shared::{
    models::{
        calculate_reading_time_minutes, format_reading_time, Chapter, ContentRating, Work,
        WorkProgressResponse,
    },
    queue::BackgroundJob,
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
    #[allow(dead_code)]
    pub work_id: Uuid,
    pub work_slug: String,
    pub work_title: String,
    pub work_rating: ContentRating,
    pub total_chapters: i32,
    pub likes_count: i32,
    pub chapter: ChapterReadItem,
    pub reading_progress_enabled: bool,
    pub chapter_reading_time: String,
    pub initial_progress_percent: f64,
}

impl ChapterReadTemplate {
    pub fn initial_progress_percent_int(&self) -> i64 {
        self.initial_progress_percent as i64
    }
}

pub struct ChapterReadItem {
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

    let mut builder = sqlx::QueryBuilder::<sqlx::Postgres>::new(
        r#"
        SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating, w.language, w.word_count, w.chapter_count,
               w.likes_count, w.views_count, w.bayesian_score, w.status, w.completion_status,
               w.is_locked, w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
        FROM works w
        "#,
    );

    if query.fandom.is_some() {
        builder.push(
            " JOIN work_fandoms wf ON w.id = wf.work_id JOIN fandoms f ON wf.fandom_id = f.id ",
        );
    }

    builder.push(" WHERE w.status = 'published' ");

    if !age_ctx.is_adult_verified {
        builder.push(" AND w.rating != 'explicit' ");
    }

    if let Some(fandom_slug) = query.fandom.as_deref() {
        if !fandom_slug.trim().is_empty() {
            builder.push(" AND f.slug = ").push_bind(fandom_slug.trim());
        }
    }

    if let Some(q) = query.q.as_deref() {
        let q_clean = q.trim();
        if !q_clean.is_empty() {
            let pattern = format!("%{}%", q_clean);
            builder
                .push(" AND (w.title ILIKE ")
                .push_bind(pattern.clone())
                .push(" OR w.summary ILIKE ")
                .push_bind(pattern)
                .push(") ");
        }
    }

    let sort = query.sort.unwrap_or_default();
    match sort {
        shared::models::WorkSortOrder::DateUpdated => {
            builder.push(" ORDER BY w.updated_at DESC ");
        }
        shared::models::WorkSortOrder::HighestRated => {
            builder.push(" ORDER BY w.bayesian_score DESC, w.updated_at DESC ");
        }
        shared::models::WorkSortOrder::MostPopular => {
            builder.push(" ORDER BY w.likes_count DESC, w.updated_at DESC ");
        }
        shared::models::WorkSortOrder::MostRead => {
            builder.push(" ORDER BY w.views_count DESC, w.updated_at DESC ");
        }
    }

    builder.push(" LIMIT 50 ");

    let works: Vec<Work> = builder
        .build_query_as::<Work>()
        .fetch_all(state.db())
        .await
        .unwrap_or_default();

    let mut work_items = Vec::with_capacity(works.len());
    for w in works {
        if let Ok(meta) = work_service::fetch_work_full_metadata(&state, w).await {
            work_items.push(WorkViewItem {
                id: meta.id,
                title: meta.title,
                slug: meta.slug,
                summary: meta.summary,
                rating: meta.rating.display_name().to_string(),
                rating_class: meta.rating.css_class().to_string(),
                completion_status_label: meta.completion_status.label().to_string(),
                completion_status_class: meta.completion_status.badge_class().to_string(),
                language: meta.language,
                word_count: meta.word_count,
                chapter_count: meta.chapter_count,
                likes_count: meta.likes_count,
                views_count: meta.views_count,
                bayesian_score: meta.bayesian_score,
                fandoms: meta.fandoms,
                authors: meta.authors,
                warnings: meta.warnings,
                categories: meta.categories,
                relationships: meta.relationships,
                characters: meta.characters,
                flavors: meta.flavors,
            });
        }
    }

    let current_q = query.q.unwrap_or_default();
    let current_sort = sort.as_str().to_string();

    WorksListTemplate {
        current_username,
        current_user_role,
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
        return render_html_error(
            StatusCode::FORBIDDEN,
            "Age verification is required to view this adult content.".to_string(),
        );
    }

    let meta = match work_service::fetch_work_full_metadata(&state, work.clone()).await {
        Ok(m) => m,
        Err(e) => return render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };

    let chapters = sqlx::query_as::<_, Chapter>(
        r#"
        SELECT id, work_id, sequence_number, title, s3_blob_path, word_count,
               authors_note_before, authors_note_after, published_at, created_at, updated_at
        FROM chapters
        WHERE work_id = $1 AND published_at IS NOT NULL
        ORDER BY sequence_number ASC
        "#,
    )
    .bind(work.id)
    .fetch_all(state.db())
    .await
    .unwrap_or_default();

    // Query user's completed chapters if logged in
    let completed_sequences: Vec<i32> = if let Some(ref user) = session_auth.user {
        sqlx::query_scalar(
            "SELECT sequence_number FROM user_chapter_progress WHERE user_id = $1 AND work_id = $2 AND is_completed = TRUE"
        )
        .bind(user.id)
        .bind(work.id)
        .fetch_all(state.db())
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
    let epub_key = format!("exports/{}/export.epub", work.id);
    let pdf_key = format!("exports/{}/export.pdf", work.id);

    let epub_available = if is_logged_in {
        state
            .storage()
            .export_exists(&epub_key)
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let pdf_available = if is_logged_in {
        state
            .storage()
            .export_exists(&pdf_key)
            .await
            .unwrap_or(false)
    } else {
        false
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
    };

    template.into_response()
}

async fn check_and_increment_export_quota(state: &AppState, user_id: Uuid) -> Result<(), String> {
    shared::export::check_and_increment_export_quota(state.redis(), user_id)
        .await
        .map_err(|e| e.to_string())
}

pub async fn download_epub_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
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

    let key = format!("exports/{}/export.epub", work.id);
    let exists = state.storage().export_exists(&key).await.unwrap_or(false);

    if exists {
        match state.storage().fetch_export(&key).await {
            Ok(bytes) => (
                [
                    (header::CONTENT_TYPE, "application/epub+zip"),
                    (
                        header::CONTENT_DISPOSITION,
                        &format!("attachment; filename=\"{}.epub\"", work.slug),
                    ),
                    (header::CACHE_CONTROL, "private, no-cache"),
                ],
                Body::from(bytes),
            )
                .into_response(),
            Err(e) => render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        }
    } else {
        if let Err(quota_err) = check_and_increment_export_quota(&state, user.id).await {
            return render_html_error(StatusCode::TOO_MANY_REQUESTS, quota_err);
        }

        let _ = state
            .dispatcher()
            .dispatch(BackgroundJob::CompileEpub { work_id: work.id })
            .await;

        Redirect::to(&format!("/works/{}?export_queued=epub", work.slug)).into_response()
    }
}

pub async fn download_pdf_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let user = match session_auth.user {
        Some(u) => u,
        None => return Redirect::to("/login").into_response(),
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

    let key = format!("exports/{}/export.pdf", work.id);
    let exists = state.storage().export_exists(&key).await.unwrap_or(false);

    if exists {
        match state.storage().fetch_export(&key).await {
            Ok(bytes) => (
                [
                    (header::CONTENT_TYPE, "application/pdf"),
                    (
                        header::CONTENT_DISPOSITION,
                        &format!("attachment; filename=\"{}.pdf\"", work.slug),
                    ),
                    (header::CACHE_CONTROL, "private, no-cache"),
                ],
                Body::from(bytes),
            )
                .into_response(),
            Err(e) => render_html_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        }
    } else {
        if let Err(quota_err) = check_and_increment_export_quota(&state, user.id).await {
            return render_html_error(StatusCode::TOO_MANY_REQUESTS, quota_err);
        }

        let _ = state
            .dispatcher()
            .dispatch(BackgroundJob::CompilePdf { work_id: work.id })
            .await;

        Redirect::to(&format!("/works/{}?export_queued=pdf", work.slug)).into_response()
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

    let epub_key = format!("exports/{}/export.epub", work.id);
    let pdf_key = format!("exports/{}/export.pdf", work.id);
    let epub_available = state
        .storage()
        .export_exists(&epub_key)
        .await
        .unwrap_or(false);
    let pdf_available = state
        .storage()
        .export_exists(&pdf_key)
        .await
        .unwrap_or(false);

    if work.rating.is_adult() && !age_ctx.is_adult_verified {
        return ExportButtonsTemplate {
            is_logged_in: true,
            work_slug: work.slug,
            epub_available,
            pdf_available,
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

    let is_epub = format_type.to_lowercase() == "epub";
    let is_pdf = format_type.to_lowercase() == "pdf";

    if !is_epub && !is_pdf {
        return (StatusCode::BAD_REQUEST, "Unsupported export format").into_response();
    }

    if let Err(quota_err) = check_and_increment_export_quota(&state, user.id).await {
        return ExportButtonsTemplate {
            is_logged_in: true,
            work_slug: work.slug,
            epub_available,
            pdf_available,
            is_generating: false,
            poll_epub: false,
            poll_pdf: false,
            message: Some(format!("⚠️ {}", quota_err)),
        }
        .into_response();
    }

    if is_epub {
        let _ = state
            .dispatcher()
            .dispatch(BackgroundJob::CompileEpub { work_id: work.id })
            .await;
    } else {
        let _ = state
            .dispatcher()
            .dispatch(BackgroundJob::CompilePdf { work_id: work.id })
            .await;
    }

    let poll_epub = is_epub;
    let poll_pdf = is_pdf;

    let template = ExportButtonsTemplate {
        is_logged_in: true,
        work_slug: work.slug,
        epub_available,
        pdf_available,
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

    let epub_key = format!("exports/{}/export.epub", work.id);
    let pdf_key = format!("exports/{}/export.pdf", work.id);
    let epub_available = if is_logged_in {
        state
            .storage()
            .export_exists(&epub_key)
            .await
            .unwrap_or(false)
    } else {
        false
    };
    let pdf_available = if is_logged_in {
        state
            .storage()
            .export_exists(&pdf_key)
            .await
            .unwrap_or(false)
    } else {
        false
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
        return render_html_error(
            StatusCode::FORBIDDEN,
            "Age verification is required to view this adult content.".to_string(),
        );
    }

    // Privacy-preserving unique view tracking in Redis
    let client_ip = geo.client_ip.as_deref().unwrap_or("127.0.0.1");
    let _ = crate::services::views_service::record_work_view(&state, work.id, client_ip).await;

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

    let template = ChapterReadTemplate {
        current_username,
        current_user_role,
        work_id: work.id,
        work_slug: work.slug,
        work_title: work.title,
        work_rating: work.rating,
        total_chapters: work.chapter_count,
        likes_count: work.likes_count,
        chapter: ChapterReadItem {
            sequence_number: chapter.sequence_number,
            title: chapter.title,
            content_html: chapter.content_html,
            word_count: chapter.word_count,
            authors_note_before: chapter.authors_note_before.unwrap_or_default(),
            authors_note_after: chapter.authors_note_after.unwrap_or_default(),
        },
        reading_progress_enabled,
        chapter_reading_time,
        initial_progress_percent,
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

pub async fn get_like_button_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    _session_auth: SessionAuth,
) -> Response {
    let work = match work_service::fetch_work_by_slug(&state, &slug).await {
        Ok(w) => w,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let token =
        shared::crypto::sign_ephemeral_like_token(&work.id, &state.config().edge_hmac_secret);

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
