use crate::{
    error::render_html_error,
    extractors::{AgeGateContext, EdgeGeo, SessionAuth},
    routes::web::home::WorkViewItem,
    services::work_service::{self, WorkFullMetadata},
    state::AppState,
};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use shared::models::{Chapter, ContentRating, Work};
use uuid::Uuid;

#[derive(Template)]
#[template(path = "works/list.html")]
pub struct WorksListTemplate {
    pub current_username: String,
    pub country_code: String,
    pub works: Vec<WorkViewItem>,
}

#[derive(Template)]
#[template(path = "works/detail.html")]
pub struct WorkDetailTemplate {
    pub current_username: String,
    pub work: WorkFullMetadata,
    pub rating_str: String,
    pub rating_class: String,
    pub chapters: Vec<ChapterItem>,
}

pub struct ChapterItem {
    pub sequence_number: i32,
    pub title: String,
    pub word_count: i32,
}

#[derive(Template)]
#[template(path = "works/read.html")]
pub struct ChapterReadTemplate {
    pub current_username: String,
    #[allow(dead_code)]
    pub work_id: Uuid,
    pub work_slug: String,
    pub work_title: String,
    pub chapter: ChapterReadItem,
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
    geo: EdgeGeo,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> impl IntoResponse {
    let current_username = session_auth
        .user
        .map(|u| u.username)
        .unwrap_or_default();

    let works: Vec<Work> = if age_ctx.is_adult_verified {
        sqlx::query_as::<_, Work>(
            r#"
            SELECT id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, status,
                   is_locked, cover_image_url, minhash_signature, created_at, updated_at
            FROM works
            WHERE status = 'published'
            ORDER BY created_at DESC
            LIMIT 50
            "#,
        )
        .fetch_all(state.db())
        .await
        .unwrap_or_default()
    } else {
        sqlx::query_as::<_, Work>(
            r#"
            SELECT id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, status,
                   is_locked, cover_image_url, minhash_signature, created_at, updated_at
            FROM works
            WHERE status = 'published' AND rating != 'explicit'
            ORDER BY created_at DESC
            LIMIT 50
            "#,
        )
        .fetch_all(state.db())
        .await
        .unwrap_or_default()
    };

    let mut work_items = Vec::with_capacity(works.len());
    for w in works {
        if let Ok(meta) = work_service::fetch_work_full_metadata(&state, w).await {
            let (rating_str, rating_cls) = match meta.rating {
                ContentRating::General => ("General Audiences", "general"),
                ContentRating::Teen => ("Teen And Up", "teen"),
                ContentRating::Mature => ("Mature", "mature"),
                ContentRating::Explicit => ("Explicit (18+)", "explicit"),
            };
            work_items.push(WorkViewItem {
                id: meta.id,
                title: meta.title,
                slug: meta.slug,
                summary: meta.summary,
                rating: rating_str.to_string(),
                rating_class: rating_cls.to_string(),
                language: meta.language,
                word_count: meta.word_count,
                chapter_count: meta.chapter_count,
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

    WorksListTemplate {
        current_username,
        country_code: geo.country_code,
        works: work_items,
    }
}




pub async fn get_work_web(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let current_username = session_auth
        .user
        .map(|u| u.username)
        .unwrap_or_default();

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

    let (rating_str, rating_cls) = match work.rating {
        ContentRating::General => ("General Audiences", "general"),
        ContentRating::Teen => ("Teen And Up", "teen"),
        ContentRating::Mature => ("Mature", "mature"),
        ContentRating::Explicit => ("Explicit (18+)", "explicit"),
    };

    let chapter_items = chapters
        .into_iter()
        .map(|c| ChapterItem {
            sequence_number: c.sequence_number,
            title: c.title,
            word_count: c.word_count,
        })
        .collect();

    let template = WorkDetailTemplate {
        current_username,
        work: meta,
        rating_str: rating_str.to_string(),
        rating_class: rating_cls.to_string(),
        chapters: chapter_items,
    };

    template.into_response()
}

pub async fn read_chapter_web(
    State(state): State<AppState>,
    Path((slug, seq)): Path<(String, i32)>,
    session_auth: SessionAuth,
    age_ctx: AgeGateContext,
) -> Response {
    let current_username = session_auth
        .user
        .map(|u| u.username)
        .unwrap_or_default();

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

    let chapter = match work_service::get_chapter_details(&state, work.id, seq).await {
        Ok(c) => c,
        Err(e) => return render_html_error(StatusCode::NOT_FOUND, e.to_string()),
    };

    let template = ChapterReadTemplate {
        current_username,
        work_id: work.id,
        work_slug: work.slug,
        work_title: work.title,
        chapter: ChapterReadItem {
            sequence_number: chapter.sequence_number,
            title: chapter.title,
            content_html: chapter.content_html,
            word_count: chapter.word_count,
            authors_note_before: chapter.authors_note_before.unwrap_or_default(),
            authors_note_after: chapter.authors_note_after.unwrap_or_default(),
        },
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

    let token = shared::crypto::sign_ephemeral_like_token(&work.id, &state.config().edge_hmac_secret);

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





