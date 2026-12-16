use crate::{auth::AdminUser, error::AdminError, state::AdminState};
use askama::Template;
use askama_axum::IntoResponse;
use axum::{
    extract::{Query, State},
    response::{Redirect, Response},
    Form,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use shared::{
    models::recommendation::{
        PmiGateMode, PMI_MAX_WEIGHT, PMI_MIN_CATALOG_COVERAGE, PMI_MIN_ELIGIBLE_READERS,
        PMI_MIN_QUALIFIED_EDGES, PMI_SHRINKAGE_READERS,
    },
    BackgroundJob, JobDispatcher,
};
use uuid::Uuid;

#[derive(Debug, Deserialize, Default)]
pub struct RecDiagQuery {
    pub work_id: Option<Uuid>,
    pub updated: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateGateModeForm {
    pub pmi_gate_mode: String,
}

pub struct WorkOptionItem {
    pub id: Uuid,
    pub title: String,
    pub selected: bool,
}

pub struct RankedCandidateView {
    pub rank: usize,
    pub title: String,
    pub slug: String,
    pub total_score: String,
    pub base_score: String,
    pub pmi_boost: String,
    pub co_readers: i32,
    pub has_vector: bool,
}

pub struct ShadowEdgeView {
    pub source_title: String,
    pub target_title: String,
    pub co_readers: i32,
    pub pmi_score: String,
    pub same_fandom: bool,
}

#[derive(Template)]
#[template(path = "recommendations.html")]
pub struct RecommendationsDiagTemplate {
    pub active_tab: &'static str,
    pub current_user_email: String,
    pub current_user_role: &'static str,
    pub pmi_gate_mode: String,
    pub pmi_effectively_active: bool,
    pub is_statistically_ready: bool,
    pub eligible_readers_count: i32,
    pub eligible_readers_target: i32,
    pub eligible_readers_pct: i32,
    pub qualified_edges_count: i32,
    pub qualified_edges_target: i32,
    pub qualified_edges_pct: i32,
    pub catalog_coverage_pct_label: String,
    pub catalog_coverage_bar_pct: i32,
    pub embedded_works_count: i64,
    pub total_published_works_count: i64,
    pub total_vibe_receipts: i64,
    pub total_pmi_edges: i64,
    pub last_computed_at: String,
    pub flash_message: Option<String>,
    pub work_options: Vec<WorkOptionItem>,
    pub selected_work_title: String,
    pub live_top5: Vec<RankedCandidateView>,
    pub shadow_top5: Vec<RankedCandidateView>,
    pub top_edges: Vec<ShadowEdgeView>,
}

#[derive(sqlx::FromRow)]
struct StatusRow {
    pmi_gate_mode: String,
    eligible_readers_count: i32,
    qualified_edges_count: i32,
    catalog_coverage_ratio: f64,
    is_statistically_ready: bool,
    last_computed_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct PreviewCandRow {
    title: String,
    slug: String,
    bayesian_score: f64,
    dialogue_diff: f64,
    valence_diff: f64,
    tension_diff: f64,
    vector_cosine: Option<f64>,
    co_readers: i32,
    pmi_score: f64,
}

pub async fn recommendations_diagnostics_handler(
    State(state): State<AdminState>,
    Query(query): Query<RecDiagQuery>,
    admin_user: AdminUser,
) -> Result<Response, AdminError> {
    let status: StatusRow = sqlx::query_as(
        r#"
        SELECT pmi_gate_mode, eligible_readers_count, qualified_edges_count,
               catalog_coverage_ratio, is_statistically_ready, last_computed_at
        FROM recommendation_engine_status
        WHERE id = 1
        "#,
    )
    .fetch_optional(state.db())
    .await?
    .unwrap_or(StatusRow {
        pmi_gate_mode: "shadow".to_string(),
        eligible_readers_count: 0,
        qualified_edges_count: 0,
        catalog_coverage_ratio: 0.0,
        is_statistically_ready: false,
        last_computed_at: None,
    });

    let total_published_works_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM works WHERE status = 'published'")
            .fetch_one(state.db())
            .await?;

    let embedded_works_count: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM work_taste_profiles wtp
        JOIN works w ON w.id = wtp.work_id
        WHERE w.status = 'published' AND wtp.vibe_embedding IS NOT NULL
        "#,
    )
    .fetch_one(state.db())
    .await?;

    let total_vibe_receipts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM work_vibe_receipts")
        .fetch_one(state.db())
        .await?;

    let total_pmi_edges: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM work_co_reading_edges")
        .fetch_one(state.db())
        .await?;

    let published_works: Vec<(Uuid, String)> = sqlx::query_as(
        r#"
        SELECT id, title::text
        FROM works
        WHERE status = 'published'
        ORDER BY likes_count DESC, title ASC
        LIMIT 50
        "#,
    )
    .fetch_all(state.db())
    .await?;

    let default_work_id: Option<Uuid> = if query.work_id.is_some() {
        query.work_id
    } else {
        let edge_work: Option<Uuid> = sqlx::query_scalar(
            "SELECT source_work_id FROM work_co_reading_edges ORDER BY pmi_score DESC LIMIT 1",
        )
        .fetch_optional(state.db())
        .await?;
        edge_work.or_else(|| published_works.first().map(|(id, _)| *id))
    };

    let mut selected_work_title = "None".to_string();
    let work_options: Vec<WorkOptionItem> = published_works
        .into_iter()
        .map(|(id, title)| {
            let selected = default_work_id == Some(id);
            if selected {
                selected_work_title = title.clone();
            }
            WorkOptionItem {
                id,
                title,
                selected,
            }
        })
        .collect();

    let gate = PmiGateMode::from_db(&status.pmi_gate_mode);
    let pmi_effectively_active = gate == PmiGateMode::Auto && status.is_statistically_ready;

    let (live_top5, shadow_top5) = if let Some(src_id) = default_work_id {
        build_live_vs_shadow_preview(state.db(), src_id, pmi_effectively_active).await?
    } else {
        (Vec::new(), Vec::new())
    };

    #[derive(sqlx::FromRow)]
    struct EdgeRow {
        source_title: String,
        target_title: String,
        co_readers: i32,
        pmi_score: f64,
        same_fandom: bool,
    }

    let edge_rows: Vec<EdgeRow> = sqlx::query_as(
        r#"
        SELECT ws.title::text AS source_title, wt.title::text AS target_title,
               e.co_readers, e.pmi_score, e.same_fandom
        FROM work_co_reading_edges e
        JOIN works ws ON ws.id = e.source_work_id
        JOIN works wt ON wt.id = e.target_work_id
        ORDER BY e.pmi_score DESC, e.co_readers DESC
        LIMIT 15
        "#,
    )
    .fetch_all(state.db())
    .await?;

    let top_edges = edge_rows
        .into_iter()
        .map(|e| ShadowEdgeView {
            source_title: e.source_title,
            target_title: e.target_title,
            co_readers: e.co_readers,
            pmi_score: format!("{:.3}", e.pmi_score),
            same_fandom: e.same_fandom,
        })
        .collect();

    let eligible_readers_pct =
        ((f64::from(status.eligible_readers_count) / f64::from(PMI_MIN_ELIGIBLE_READERS)) * 100.0)
            .clamp(0.0, 100.0) as i32;
    let qualified_edges_pct =
        ((f64::from(status.qualified_edges_count) / f64::from(PMI_MIN_QUALIFIED_EDGES)) * 100.0)
            .clamp(0.0, 100.0) as i32;
    let catalog_coverage_bar_pct = ((status.catalog_coverage_ratio / PMI_MIN_CATALOG_COVERAGE)
        * 100.0)
        .clamp(0.0, 100.0) as i32;

    let flash_message = match query.updated.as_deref() {
        Some("mode") => Some("Updated Phase 3 PMI gate mode.".to_string()),
        Some("recompute") => {
            Some("Queued immediate ComputeRecommendationPmi job on the worker.".to_string())
        }
        _ => None,
    };

    let template = RecommendationsDiagTemplate {
        active_tab: "recommendations",
        current_user_email: admin_user.email,
        current_user_role: admin_user.user.role.as_str(),
        pmi_gate_mode: gate.as_str().to_string(),
        pmi_effectively_active,
        is_statistically_ready: status.is_statistically_ready,
        eligible_readers_count: status.eligible_readers_count,
        eligible_readers_target: PMI_MIN_ELIGIBLE_READERS,
        eligible_readers_pct,
        qualified_edges_count: status.qualified_edges_count,
        qualified_edges_target: PMI_MIN_QUALIFIED_EDGES,
        qualified_edges_pct,
        catalog_coverage_pct_label: format!("{:.1}%", status.catalog_coverage_ratio * 100.0),
        catalog_coverage_bar_pct,
        embedded_works_count,
        total_published_works_count,
        total_vibe_receipts,
        total_pmi_edges,
        last_computed_at: status
            .last_computed_at
            .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|| "Never computed yet".to_string()),
        flash_message,
        work_options,
        selected_work_title,
        live_top5,
        shadow_top5,
        top_edges,
    };

    Ok(template.into_response())
}

async fn build_live_vs_shadow_preview(
    db: &sqlx::PgPool,
    source_work_id: Uuid,
    pmi_currently_live: bool,
) -> Result<(Vec<RankedCandidateView>, Vec<RankedCandidateView>), AdminError> {
    let rows: Vec<PreviewCandRow> = sqlx::query_as(
        r#"
        WITH src_fandoms AS (
            SELECT fandom_id FROM work_fandoms WHERE work_id = $1
        ),
        src AS (
            SELECT
                COALESCE(dialogue_ratio, 0.25) AS dialogue_ratio,
                COALESCE(emotional_valence, 0.0) AS emotional_valence,
                COALESCE(tension_score, 0.3) AS tension_score,
                vibe_embedding
            FROM work_taste_profiles
            WHERE work_id = $1
        )
        SELECT
            w.title::text AS title,
            w.slug::text AS slug,
            w.bayesian_score,
            ABS(COALESCE(wtp.dialogue_ratio, 0.25) - COALESCE(src.dialogue_ratio, 0.25))::float8 AS dialogue_diff,
            ABS(COALESCE(wtp.emotional_valence, 0.0) - COALESCE(src.emotional_valence, 0.0))::float8 AS valence_diff,
            ABS(COALESCE(wtp.tension_score, 0.3) - COALESCE(src.tension_score, 0.3))::float8 AS tension_diff,
            CASE
                WHEN src.vibe_embedding IS NOT NULL AND wtp.vibe_embedding IS NOT NULL
                THEN GREATEST(0.0, LEAST(1.0, 1.0 - (src.vibe_embedding <=> wtp.vibe_embedding)::float8))
                ELSE NULL
            END AS vector_cosine,
            COALESCE(e.co_readers, 0) AS co_readers,
            COALESCE(e.pmi_score, 0.0) AS pmi_score
        FROM works w
        LEFT JOIN work_taste_profiles wtp ON wtp.work_id = w.id
        LEFT JOIN src ON TRUE
        LEFT JOIN work_co_reading_edges e
            ON e.source_work_id = $1 AND e.target_work_id = w.id
        WHERE w.id <> $1
          AND w.status = 'published'
          AND EXISTS (
              SELECT 1 FROM work_fandoms wf
              WHERE wf.work_id = w.id AND wf.fandom_id IN (SELECT fandom_id FROM src_fandoms)
          )
        LIMIT 50
        "#,
    )
    .bind(source_work_id)
    .fetch_all(db)
    .await?;

    struct ScoredRow {
        title: String,
        slug: String,
        base_score: f64,
        pmi_boost: f64,
        co_readers: i32,
        has_vector: bool,
    }

    let scored: Vec<ScoredRow> = rows
        .into_iter()
        .map(|r| {
            let stylo = (0.35 * (1.0 - (r.valence_diff / 2.0).min(1.0))
                + 0.35 * (1.0 - r.tension_diff.min(1.0))
                + 0.30 * (1.0 - r.dialogue_diff.min(1.0)))
            .clamp(0.0, 1.0);
            let quality = (r.bayesian_score / 5.0).clamp(0.0, 1.0);
            let base = if let Some(vs) = r.vector_cosine {
                0.45 * vs + 0.40 * stylo + 0.15 * quality
            } else {
                0.75 * stylo + 0.25 * quality
            };
            let shrinkage = (f64::from(r.co_readers) / PMI_SHRINKAGE_READERS).min(1.0);
            let pmi_boost = PMI_MAX_WEIGHT * shrinkage * r.pmi_score.clamp(0.0, 1.0);

            ScoredRow {
                title: r.title,
                slug: r.slug,
                base_score: base,
                pmi_boost,
                co_readers: r.co_readers,
                has_vector: r.vector_cosine.is_some(),
            }
        })
        .collect();

    let mut live_list: Vec<(f64, &ScoredRow, f64)> = scored
        .iter()
        .map(|s| {
            let applied_pmi = if pmi_currently_live { s.pmi_boost } else { 0.0 };
            (s.base_score + applied_pmi, s, applied_pmi)
        })
        .collect();
    live_list.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut shadow_list: Vec<(f64, &ScoredRow, f64)> = scored
        .iter()
        .map(|s| (s.base_score + s.pmi_boost, s, s.pmi_boost))
        .collect();
    shadow_list.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

    let to_views = |list: Vec<(f64, &ScoredRow, f64)>| -> Vec<RankedCandidateView> {
        list.into_iter()
            .take(5)
            .enumerate()
            .map(|(idx, (total, s, pmi))| RankedCandidateView {
                rank: idx + 1,
                title: s.title.clone(),
                slug: s.slug.clone(),
                total_score: format!("{:.3}", total),
                base_score: format!("{:.3}", s.base_score),
                pmi_boost: format!("+{:.3}", pmi),
                co_readers: s.co_readers,
                has_vector: s.has_vector,
            })
            .collect()
    };

    Ok((to_views(live_list), to_views(shadow_list)))
}

pub async fn update_gate_mode_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
    Form(form): Form<UpdateGateModeForm>,
) -> Result<Response, AdminError> {
    let mode = PmiGateMode::from_db(&form.pmi_gate_mode);
    sqlx::query(
        r#"
        UPDATE recommendation_engine_status
        SET pmi_gate_mode = $1
        WHERE id = 1
        "#,
    )
    .bind(mode.as_str())
    .execute(state.db())
    .await?;

    tracing::info!(
        admin_email = %admin_user.email,
        new_mode = %mode.as_str(),
        "Admin updated recommendation Phase 3 PMI gate mode"
    );

    Ok(Redirect::to("/recommendations?updated=mode").into_response())
}

pub async fn recompute_pmi_handler(
    State(state): State<AdminState>,
    admin_user: AdminUser,
) -> Result<Response, AdminError> {
    let dispatcher = JobDispatcher::new(state.redis().clone());
    dispatcher
        .dispatch(BackgroundJob::ComputeRecommendationPmi)
        .await
        .map_err(|e| AdminError::InternalServerError(e.to_string()))?;

    tracing::info!(
        admin_email = %admin_user.email,
        "Admin manually enqueued ComputeRecommendationPmi job"
    );

    Ok(Redirect::to("/recommendations?updated=recompute").into_response())
}
