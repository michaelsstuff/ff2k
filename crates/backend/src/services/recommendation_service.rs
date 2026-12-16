//! Hybrid, Explainable, Privacy-First Recommendation Domain Service.
//!
//! Combines:
//! - Phase 1: Pure-Rust stylometry, curated Mood/Pacing/Focus profiles, anonymous vibe tallies,
//!   IDF-weighted tag overlap, Bayesian quality, and fandom/crossover pivots.
//! - Phase 2: Self-hosted local 384-dim semantic vectors (`pgvector` HNSW cosine similarity).
//! - Phase 3: Scoped co-completion PMI in self-gating Shadow Mode (`shadow` | `auto` | `disabled`).

use crate::state::AppState;
use chrono::{DateTime, Utc};
use shared::{
    crypto::compute_vibe_vote_nullifier,
    models::recommendation::{
        focus_label, is_valid_focus, is_valid_mood, is_valid_pacing, mood_display, pacing_label,
        ForYouResponse, ForYouShelf, PmiGateMode, RecommendationEngineStatusDto,
        RecommendationItem, RecommendationMode, StaleReadingReminder, SubmitVibeVoteRequest,
        SubmitVibeVoteResponse, VibeTallyItem, WorkRecommendationsResponse, WorkVibeSummary,
        PMI_MAX_WEIGHT, PMI_MIN_CATALOG_COVERAGE, PMI_MIN_ELIGIBLE_READERS,
        PMI_MIN_QUALIFIED_EDGES, PMI_SHRINKAGE_READERS, STALE_READING_DAYS,
    },
    AppError, AppResult, BackgroundJob,
};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
struct EngineStatusRow {
    pmi_gate_mode: String,
    eligible_readers_count: i32,
    qualified_edges_count: i32,
    catalog_coverage_ratio: f64,
    is_statistically_ready: bool,
    last_computed_at: Option<DateTime<Utc>>,
}

/// Returns live status of the recommendation engine, including embedding coverage and Phase 3 PMI gate state.
pub async fn get_engine_status(state: &AppState) -> AppResult<RecommendationEngineStatusDto> {
    let row: EngineStatusRow = sqlx::query_as(
        r#"
        SELECT pmi_gate_mode, eligible_readers_count, qualified_edges_count,
               catalog_coverage_ratio, is_statistically_ready, last_computed_at
        FROM recommendation_engine_status
        WHERE id = 1
        "#,
    )
    .fetch_optional(state.db())
    .await?
    .unwrap_or(EngineStatusRow {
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

    let gate_mode = PmiGateMode::from_db(&row.pmi_gate_mode);
    let pmi_effectively_active = gate_mode == PmiGateMode::Auto && row.is_statistically_ready;

    Ok(RecommendationEngineStatusDto {
        pmi_gate_mode: gate_mode.as_str().to_string(),
        pmi_effectively_active,
        eligible_readers_count: row.eligible_readers_count,
        eligible_readers_target: PMI_MIN_ELIGIBLE_READERS,
        qualified_edges_count: row.qualified_edges_count,
        qualified_edges_target: PMI_MIN_QUALIFIED_EDGES,
        catalog_coverage_ratio: row.catalog_coverage_ratio,
        catalog_coverage_target: PMI_MIN_CATALOG_COVERAGE,
        is_statistically_ready: row.is_statistically_ready,
        last_computed_at: row.last_computed_at,
        embedded_works_count,
        total_published_works_count,
        embedding_model: state.config().embedding_model.clone(),
    })
}

/// Returns a work's public vibe summary (author-declared moods + aggregated anonymous reader impressions).
pub async fn get_work_vibe_summary(
    state: &AppState,
    work_id: Uuid,
    viewer_user_id: Option<Uuid>,
) -> AppResult<WorkVibeSummary> {
    #[derive(sqlx::FromRow)]
    struct ProfileRow {
        author_moods: Vec<String>,
        author_pacing: Option<String>,
        author_focus: Option<String>,
        has_embedding: bool,
    }

    let profile: Option<ProfileRow> = sqlx::query_as(
        r#"
        SELECT author_moods, author_pacing, author_focus, (vibe_embedding IS NOT NULL) AS has_embedding
        FROM work_taste_profiles
        WHERE work_id = $1
        "#,
    )
    .bind(work_id)
    .fetch_optional(state.db())
    .await?;

    #[derive(sqlx::FromRow)]
    struct TallyRow {
        dimension: String,
        vibe_key: String,
        vote_count: i32,
    }

    let tallies: Vec<TallyRow> = sqlx::query_as(
        r#"
        SELECT dimension, vibe_key, vote_count
        FROM work_vibe_tallies
        WHERE work_id = $1 AND vote_count > 0
        ORDER BY vote_count DESC, vibe_key ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(state.db())
    .await?;

    let mut total_vibe_votes: i64 = 0;
    let mut top_reader_moods = Vec::new();
    for t in tallies {
        total_vibe_votes += i64::from(t.vote_count);
        if t.dimension == "mood" {
            if let Some((label, icon)) = mood_display(&t.vibe_key) {
                top_reader_moods.push(VibeTallyItem {
                    dimension: t.dimension,
                    key: t.vibe_key,
                    label: label.to_string(),
                    icon: icon.to_string(),
                    vote_count: t.vote_count,
                });
            }
        }
    }
    top_reader_moods.truncate(5);

    let viewer_has_voted = if let Some(uid) = viewer_user_id {
        let nullifier = compute_vibe_vote_nullifier(&work_id, &uid, &state.config().pepper_secret);
        let exists: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1 FROM work_vibe_receipts
                WHERE work_id = $1 AND voter_nullifier_hash = $2
            )
            "#,
        )
        .bind(work_id)
        .bind(nullifier)
        .fetch_one(state.db())
        .await?;
        exists
    } else {
        false
    };

    let (author_moods, author_pacing, author_focus, has_semantic_embedding) = match profile {
        Some(p) => (
            p.author_moods,
            p.author_pacing,
            p.author_focus,
            p.has_embedding,
        ),
        None => (Vec::new(), None, None, false),
    };

    Ok(WorkVibeSummary {
        author_moods,
        author_pacing,
        author_focus,
        top_reader_moods,
        total_vibe_votes,
        viewer_has_voted,
        has_semantic_embedding,
    })
}

/// Persists optional author-declared mood, pacing, and focus on a work and enqueues taste analysis.
pub async fn update_author_taste_profile(
    state: &AppState,
    work_id: Uuid,
    raw_moods: Vec<String>,
    raw_pacing: Option<String>,
    raw_focus: Option<String>,
) -> AppResult<()> {
    let mut cleaned_moods: Vec<String> = Vec::new();
    for m in raw_moods {
        let key = m.trim().to_ascii_lowercase();
        if is_valid_mood(&key) && !cleaned_moods.contains(&key) {
            cleaned_moods.push(key);
        }
        if cleaned_moods.len() >= 3 {
            break;
        }
    }

    let cleaned_pacing = raw_pacing
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| is_valid_pacing(p));
    let cleaned_focus = raw_focus
        .map(|f| f.trim().to_ascii_lowercase())
        .filter(|f| is_valid_focus(f));

    sqlx::query(
        r#"
        INSERT INTO work_taste_profiles (work_id, author_moods, author_pacing, author_focus, updated_at)
        VALUES ($1, $2, $3, $4, NOW())
        ON CONFLICT (work_id) DO UPDATE SET
            author_moods = EXCLUDED.author_moods,
            author_pacing = EXCLUDED.author_pacing,
            author_focus = EXCLUDED.author_focus,
            updated_at = NOW()
        "#,
    )
    .bind(work_id)
    .bind(&cleaned_moods)
    .bind(&cleaned_pacing)
    .bind(&cleaned_focus)
    .execute(state.db())
    .await?;

    let _ = state
        .dispatcher()
        .dispatch(BackgroundJob::AnalyzeWorkTaste { work_id })
        .await;

    Ok(())
}

/// Submits an optional, cryptographically anonymous reader vibe vote (1 unique vote per reader per work).
///
/// The receipt table (`work_vibe_receipts`) stores ONLY `(work_id, HMAC-SHA256 nullifier)` — never
/// `user_id`, never `vibe_key`, and never a timestamp — so individual mood choices cannot be reconstructed.
pub async fn submit_anonymous_vibe_vote(
    state: &AppState,
    work_id: Uuid,
    user_id: Uuid,
    req: SubmitVibeVoteRequest,
) -> AppResult<SubmitVibeVoteResponse> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM works WHERE id = $1 AND status = 'published')",
    )
    .bind(work_id)
    .fetch_one(state.db())
    .await?;
    if !exists {
        return Err(AppError::NotFound("Work not found".to_string()));
    }

    let mut valid_moods: Vec<String> = Vec::new();
    for m in req.moods {
        let key = m.trim().to_ascii_lowercase();
        if is_valid_mood(&key) && !valid_moods.contains(&key) {
            valid_moods.push(key);
        }
        if valid_moods.len() >= 3 {
            break;
        }
    }

    let valid_pacing = req
        .pacing
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| is_valid_pacing(s));
    let valid_focus = req
        .focus
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| is_valid_focus(s));

    if valid_moods.is_empty() && valid_pacing.is_none() && valid_focus.is_none() {
        return Err(AppError::ValidationError(
            "Select at least one mood, pacing, or focus impression.".to_string(),
        ));
    }

    let nullifier = compute_vibe_vote_nullifier(&work_id, &user_id, &state.config().pepper_secret);

    let mut tx = state.db().begin().await?;
    let receipt_res = sqlx::query(
        r#"
        INSERT INTO work_vibe_receipts (work_id, voter_nullifier_hash)
        VALUES ($1, $2)
        ON CONFLICT (work_id, voter_nullifier_hash) DO NOTHING
        "#,
    )
    .bind(work_id)
    .bind(&nullifier)
    .execute(&mut *tx)
    .await?;

    if receipt_res.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(SubmitVibeVoteResponse {
            accepted: false,
            already_voted: true,
            message: "You have already shared an anonymous impression for this story.".to_string(),
        });
    }

    for mood in &valid_moods {
        sqlx::query(
            r#"
            INSERT INTO work_vibe_tallies (work_id, dimension, vibe_key, vote_count)
            VALUES ($1, 'mood', $2, 1)
            ON CONFLICT (work_id, dimension, vibe_key)
            DO UPDATE SET vote_count = work_vibe_tallies.vote_count + 1
            "#,
        )
        .bind(work_id)
        .bind(mood)
        .execute(&mut *tx)
        .await?;
    }

    if let Some(pacing) = &valid_pacing {
        sqlx::query(
            r#"
            INSERT INTO work_vibe_tallies (work_id, dimension, vibe_key, vote_count)
            VALUES ($1, 'pacing', $2, 1)
            ON CONFLICT (work_id, dimension, vibe_key)
            DO UPDATE SET vote_count = work_vibe_tallies.vote_count + 1
            "#,
        )
        .bind(work_id)
        .bind(pacing)
        .execute(&mut *tx)
        .await?;
    }

    if let Some(focus) = &valid_focus {
        sqlx::query(
            r#"
            INSERT INTO work_vibe_tallies (work_id, dimension, vibe_key, vote_count)
            VALUES ($1, 'focus', $2, 1)
            ON CONFLICT (work_id, dimension, vibe_key)
            DO UPDATE SET vote_count = work_vibe_tallies.vote_count + 1
            "#,
        )
        .bind(work_id)
        .bind(focus)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    Ok(SubmitVibeVoteResponse {
        accepted: true,
        already_voted: false,
        message: "Thanks! Your anonymous impression was added.".to_string(),
    })
}

/// Persists a user's explicit `"Not for me"` dismissal so a work won't be recommended again.
pub async fn dismiss_recommendation(
    state: &AppState,
    user_id: Uuid,
    work_id: Uuid,
) -> AppResult<()> {
    sqlx::query(
        r#"
        INSERT INTO user_recommendation_dismissals (user_id, work_id, created_at)
        VALUES ($1, $2, NOW())
        ON CONFLICT (user_id, work_id) DO NOTHING
        "#,
    )
    .bind(user_id)
    .bind(work_id)
    .execute(state.db())
    .await?;

    Ok(())
}

/// Returns stale paused works (`reading_state = 'reading'` and untouched >= 14 days) for gentle reminders.
pub async fn get_stale_reading_reminders(
    state: &AppState,
    user_id: Uuid,
    is_adult_verified: bool,
    limit: i64,
) -> AppResult<Vec<StaleReadingReminder>> {
    #[derive(sqlx::FromRow)]
    struct StaleRow {
        work_id: Uuid,
        slug: String,
        title: String,
        author_username: String,
        last_chapter_number: i32,
        total_chapters: i32,
        days_since_read: i64,
    }

    let rows: Vec<StaleRow> = sqlx::query_as(
        r#"
        SELECT
            w.id AS work_id,
            w.slug::text AS slug,
            w.title::text AS title,
            COALESCE(u.username::text, 'Unknown Author') AS author_username,
            COALESCE(p.last_read_chapter_sequence, 1) AS last_chapter_number,
            GREATEST(w.chapter_count, 1) AS total_chapters,
            EXTRACT(DAY FROM (NOW() - p.last_read_at))::bigint AS days_since_read
        FROM user_work_progress p
        JOIN works w ON w.id = p.work_id
        LEFT JOIN work_authors wa ON wa.work_id = w.id
        LEFT JOIN users u ON u.id = wa.user_id
        WHERE p.user_id = $1
          AND p.reading_state = 'reading'
          AND p.last_read_at < NOW() - ($2::bigint * INTERVAL '1 day')
          AND w.status = 'published'
          AND ($3::bool OR w.rating IN ('general', 'teen'))
          AND NOT EXISTS (
              SELECT 1 FROM user_recommendation_dismissals d
              WHERE d.user_id = $1 AND d.work_id = w.id
          )
        ORDER BY p.last_read_at DESC
        LIMIT $4
        "#,
    )
    .bind(user_id)
    .bind(STALE_READING_DAYS)
    .bind(is_adult_verified)
    .bind(limit.clamp(1, 20))
    .fetch_all(state.db())
    .await?;

    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let work_ids: Vec<Uuid> = rows.iter().map(|r| r.work_id).collect();
    let fandom_map = load_fandom_names_batch(state.db(), &work_ids).await?;

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for r in rows {
        if !seen.insert(r.work_id) {
            continue;
        }
        out.push(StaleReadingReminder {
            work_id: r.work_id,
            slug: r.slug,
            title: r.title,
            author_username: r.author_username,
            fandoms: fandom_map.get(&r.work_id).cloned().unwrap_or_default(),
            last_chapter_number: r.last_chapter_number,
            total_chapters: r.total_chapters,
            days_since_read: r.days_since_read.max(STALE_READING_DAYS),
        });
    }

    Ok(out)
}

#[derive(sqlx::FromRow)]
struct CandidateRow {
    id: Uuid,
    slug: String,
    title: String,
    author_username: String,
    summary: String,
    rating: String,
    completion_status: String,
    language: String,
    word_count: i32,
    chapter_count: i32,
    likes_count: i32,
    views_count: i64,
    bayesian_score: f64,
    fandom_count: i64,
    dialogue_ratio: f32,
    avg_sentence_length: f32,
    lexical_diversity: f32,
    pov_style: String,
    pacing_index: f32,
    emotional_valence: f32,
    tension_score: f32,
    author_moods: Vec<String>,
    author_pacing: Option<String>,
    author_focus: Option<String>,
    vector_cosine: Option<f64>,
    pmi_co_readers: Option<i32>,
    pmi_score: Option<f64>,
    stale_resume_chapter: Option<i32>,
    stale_days_ago: Option<i64>,
}

/// Computes hybrid, explainable "More Like This" recommendations for a given work.
#[allow(clippy::too_many_arguments)]
pub async fn get_similar_works(
    state: &AppState,
    source_work_id: Uuid,
    mode: RecommendationMode,
    viewer_user_id: Option<Uuid>,
    is_adult_verified: bool,
    limit: i64,
    force_shadow_pmi: bool,
) -> AppResult<WorkRecommendationsResponse> {
    let clamped_limit = limit.clamp(1, 20) as usize;

    // 1. Load source work metadata & taste profile
    #[derive(sqlx::FromRow)]
    struct SourceRow {
        word_count: i32,
        fandom_count: i64,
        dialogue_ratio: f32,
        avg_sentence_length: f32,
        lexical_diversity: f32,
        pov_style: String,
        pacing_index: f32,
        emotional_valence: f32,
        tension_score: f32,
        author_moods: Vec<String>,
        author_pacing: Option<String>,
        author_focus: Option<String>,
        has_embedding: bool,
    }

    let source: Option<SourceRow> = sqlx::query_as(
        r#"
        SELECT
            w.word_count,
            (SELECT COUNT(*) FROM work_fandoms wf WHERE wf.work_id = w.id) AS fandom_count,
            COALESCE(wtp.dialogue_ratio, 0.25) AS dialogue_ratio,
            COALESCE(wtp.avg_sentence_length, 15.0) AS avg_sentence_length,
            COALESCE(wtp.lexical_diversity, 0.65) AS lexical_diversity,
            COALESCE(wtp.pov_style, 'third') AS pov_style,
            COALESCE(wtp.pacing_index, 0.5) AS pacing_index,
            COALESCE(wtp.emotional_valence, 0.0) AS emotional_valence,
            COALESCE(wtp.tension_score, 0.3) AS tension_score,
            COALESCE(wtp.author_moods, '{}'::text[]) AS author_moods,
            wtp.author_pacing,
            wtp.author_focus,
            (wtp.vibe_embedding IS NOT NULL) AS has_embedding
        FROM works w
        LEFT JOIN work_taste_profiles wtp ON wtp.work_id = w.id
        WHERE w.id = $1 AND w.status = 'published'
        "#,
    )
    .bind(source_work_id)
    .fetch_optional(state.db())
    .await?;

    let source = match source {
        Some(s) => s,
        None => {
            return Err(AppError::NotFound("Source work not found".to_string()));
        }
    };

    // 2. Check Phase 3 PMI gate status
    let status = get_engine_status(state).await?;
    let pmi_active = force_shadow_pmi || status.pmi_effectively_active;

    // 3. Query fandom-grounded candidates with AgeGate + Active/Stale Reading Split + pgvector cosine + Shadow PMI edges
    let mode_code: i32 = match mode {
        RecommendationMode::SameFandom => 0,
        RecommendationMode::WithCrossovers => 1,
        RecommendationMode::CrossoversOnly => 2,
    };

    let candidates: Vec<CandidateRow> = sqlx::query_as(
        r#"
        WITH src_fandoms AS (
            SELECT fandom_id FROM work_fandoms WHERE work_id = $1
        ),
        src_profile AS (
            SELECT vibe_embedding FROM work_taste_profiles WHERE work_id = $1
        ),
        cand_fandom_counts AS (
            SELECT work_id, COUNT(*) AS fcount
            FROM work_fandoms
            GROUP BY work_id
        )
        SELECT DISTINCT ON (w.id)
            w.id,
            w.slug::text AS slug,
            w.title::text AS title,
            COALESCE(u.username::text, 'Unknown Author') AS author_username,
            COALESCE(w.summary, '') AS summary,
            w.rating::text AS rating,
            w.completion_status::text AS completion_status,
            w.language,
            w.word_count,
            w.chapter_count,
            w.likes_count,
            w.views_count::bigint AS views_count,
            w.bayesian_score,
            COALESCE(cfc.fcount, 0) AS fandom_count,
            COALESCE(wtp.dialogue_ratio, 0.25) AS dialogue_ratio,
            COALESCE(wtp.avg_sentence_length, 15.0) AS avg_sentence_length,
            COALESCE(wtp.lexical_diversity, 0.65) AS lexical_diversity,
            COALESCE(wtp.pov_style, 'third') AS pov_style,
            COALESCE(wtp.pacing_index, 0.5) AS pacing_index,
            COALESCE(wtp.emotional_valence, 0.0) AS emotional_valence,
            COALESCE(wtp.tension_score, 0.3) AS tension_score,
            COALESCE(wtp.author_moods, '{}'::text[]) AS author_moods,
            wtp.author_pacing,
            wtp.author_focus,
            CASE
                WHEN sp.vibe_embedding IS NOT NULL AND wtp.vibe_embedding IS NOT NULL
                THEN GREATEST(0.0, LEAST(1.0, 1.0 - (sp.vibe_embedding <=> wtp.vibe_embedding)::float8))
                ELSE NULL
            END AS vector_cosine,
            edge.co_readers AS pmi_co_readers,
            edge.pmi_score AS pmi_score,
            CASE
                WHEN up.reading_state = 'reading'
                     AND up.last_read_at < NOW() - ($5::bigint * INTERVAL '1 day')
                THEN COALESCE(up.last_read_chapter_sequence, 1)
                ELSE NULL
            END AS stale_resume_chapter,
            CASE
                WHEN up.reading_state = 'reading'
                     AND up.last_read_at < NOW() - ($5::bigint * INTERVAL '1 day')
                THEN EXTRACT(DAY FROM (NOW() - up.last_read_at))::bigint
                ELSE NULL
            END AS stale_days_ago
        FROM works w
        LEFT JOIN work_authors wa ON wa.work_id = w.id
        LEFT JOIN users u ON u.id = wa.user_id
        LEFT JOIN work_taste_profiles wtp ON wtp.work_id = w.id
        LEFT JOIN src_profile sp ON TRUE
        LEFT JOIN cand_fandom_counts cfc ON cfc.work_id = w.id
        LEFT JOIN work_co_reading_edges edge
            ON edge.source_work_id = $1 AND edge.target_work_id = w.id
        LEFT JOIN user_work_progress up
            ON $3::uuid IS NOT NULL AND up.user_id = $3 AND up.work_id = w.id
        WHERE w.id <> $1
          AND w.status = 'published'
          AND ($2::bool OR w.rating IN ('general', 'teen'))
          -- Fandom-grounded pivot constraint
          AND EXISTS (
              SELECT 1 FROM work_fandoms wf
              WHERE wf.work_id = w.id AND wf.fandom_id IN (SELECT fandom_id FROM src_fandoms)
          )
          AND (
              ($4 = 0 AND (COALESCE(cfc.fcount, 1) = 1 OR $6::bigint > 1))
              OR ($4 = 1)
              OR ($4 = 2 AND COALESCE(cfc.fcount, 0) >= 2)
          )
          -- Exclude user dismissals
          AND (
              $3::uuid IS NULL OR NOT EXISTS (
                  SELECT 1 FROM user_recommendation_dismissals d
                  WHERE d.user_id = $3 AND d.work_id = w.id
              )
          )
          -- Active vs. Stale Reading split: exclude completed/caught_up/abandoned and recently active (<14d) reads,
          -- while permitting stale paused reads (>=14d) so they surface with a gentle resume cue.
          AND (
              $3::uuid IS NULL
              OR up.work_id IS NULL
              OR (
                  up.reading_state = 'reading'
                  AND up.last_read_at < NOW() - ($5::bigint * INTERVAL '1 day')
              )
          )
        ORDER BY w.id, w.bayesian_score DESC
        LIMIT 140
        "#,
    )
    .bind(source_work_id)
    .bind(is_adult_verified)
    .bind(viewer_user_id)
    .bind(mode_code)
    .bind(STALE_READING_DAYS)
    .bind(source.fandom_count)
    .fetch_all(state.db())
    .await?;

    if candidates.is_empty() {
        return Ok(WorkRecommendationsResponse {
            source_work_id,
            mode,
            pmi_active,
            items: Vec::new(),
        });
    }

    // 4. Batch-load tags (with IDF weights), scoped tags, anonymous vibe tallies, and fandom names
    let mut all_ids = Vec::with_capacity(candidates.len() + 1);
    all_ids.push(source_work_id);
    for c in &candidates {
        all_ids.push(c.id);
    }

    let fandom_names_map = load_fandom_names_batch(state.db(), &all_ids).await?;
    let (work_tags_map, tag_idf_map) = load_tags_and_idf_batch(
        state.db(),
        &all_ids,
        status.total_published_works_count.max(1),
    )
    .await?;
    let vibe_tallies_map = load_vibe_tallies_batch(state.db(), &all_ids).await?;

    let src_mood_vec =
        build_mood_vector(&source.author_moods, vibe_tallies_map.get(&source_work_id));
    let src_tags = work_tags_map.get(&source_work_id);
    let src_fandom_names: HashSet<&str> = fandom_names_map
        .get(&source_work_id)
        .map(|v| v.iter().map(String::as_str).collect())
        .unwrap_or_default();

    // 5. Hybrid scoring + explainable reason generation
    let mut scored: Vec<RecommendationItem> = Vec::with_capacity(candidates.len());

    for c in candidates {
        let cand_mood_vec = build_mood_vector(&c.author_moods, vibe_tallies_map.get(&c.id));

        // 5a. Curated Mood & Pacing similarity (0.0..=1.0)
        let (mood_sim, shared_moods) = cosine_mood_similarity(&src_mood_vec, &cand_mood_vec);
        let pacing_match = match (&source.author_pacing, &c.author_pacing) {
            (Some(a), Some(b)) if a == b => 1.0,
            (Some(_), Some(_)) => 0.25,
            _ => 0.5,
        };
        let focus_match = match (&source.author_focus, &c.author_focus) {
            (Some(a), Some(b)) if a == b => 1.0,
            (Some(_), Some(_)) => 0.3,
            _ => 0.5,
        };
        let mood_and_pacing_score =
            (0.70 * mood_sim + 0.15 * pacing_match + 0.15 * focus_match).clamp(0.0, 1.0);

        // 5b. Pure-Rust Stylometry similarity (0.0..=1.0)
        let stylometry_score = compute_stylometry_similarity(
            source.dialogue_ratio,
            source.avg_sentence_length,
            source.lexical_diversity,
            &source.pov_style,
            source.pacing_index,
            source.emotional_valence,
            source.tension_score,
            c.dialogue_ratio,
            c.avg_sentence_length,
            c.lexical_diversity,
            &c.pov_style,
            c.pacing_index,
            c.emotional_valence,
            c.tension_score,
        );

        // 5c. IDF-weighted tag & scoped-tag overlap (0.0..=1.0)
        let (tag_score, top_shared_tags) =
            compute_idf_tag_overlap(src_tags, work_tags_map.get(&c.id), &tag_idf_map);

        // 5d. Bayesian quality + log-length compatibility (0.0..=1.0)
        let quality_norm = (c.bayesian_score / 5.0).clamp(0.0, 1.0);
        let src_log_len = (f64::from(source.word_count.max(100))).ln();
        let cand_log_len = (f64::from(c.word_count.max(100))).ln();
        let length_compat = (1.0 - ((src_log_len - cand_log_len).abs() / 4.5)).clamp(0.0, 1.0);
        let quality_and_length = 0.65 * quality_norm + 0.35 * length_compat;

        // 5e. Combine Phase 1 + Phase 2 (graceful redistribution if embedding is absent)
        let vector_sim = if source.has_embedding {
            c.vector_cosine
        } else {
            None
        };

        let base_score = if let Some(vsim) = vector_sim {
            0.30 * vsim
                + 0.25 * mood_and_pacing_score
                + 0.20 * stylometry_score
                + 0.15 * tag_score
                + 0.10 * quality_and_length
        } else {
            0.37 * mood_and_pacing_score
                + 0.31 * stylometry_score
                + 0.22 * tag_score
                + 0.10 * quality_and_length
        };

        // 5f. Phase 3 Shadow / Auto-Gated PMI boost with per-edge Bayesian shrinkage
        let pmi_contribution = if pmi_active {
            match (c.pmi_co_readers, c.pmi_score) {
                (Some(co), Some(pmi)) if co > 0 && pmi > 0.0 => {
                    let shrinkage = (f64::from(co) / PMI_SHRINKAGE_READERS).min(1.0);
                    PMI_MAX_WEIGHT * shrinkage * pmi.clamp(0.0, 1.0)
                }
                _ => 0.0,
            }
        } else {
            0.0
        };

        let final_score = (base_score + pmi_contribution).clamp(0.0, 1.2);

        // 5g. Generate 1–2 concise human-readable reasons
        let cand_fandoms = fandom_names_map.get(&c.id).cloned().unwrap_or_default();
        let reasons = generate_reasons(
            vector_sim,
            &shared_moods,
            stylometry_score,
            &top_shared_tags,
            pmi_contribution,
            c.fandom_count >= 2,
            &cand_fandoms,
            &src_fandom_names,
            &source.author_pacing,
            &c.author_pacing,
            c.dialogue_ratio,
        );

        let primary_tags: Vec<String> = work_tags_map
            .get(&c.id)
            .map(|t| t.iter().take(5).map(|(_, name)| name.clone()).collect())
            .unwrap_or_default();

        let mood_badges = collect_display_mood_badges(&c.author_moods, vibe_tallies_map.get(&c.id));

        scored.push(RecommendationItem {
            work_id: c.id,
            slug: c.slug,
            title: c.title,
            author_username: c.author_username,
            summary: c.summary,
            rating: c.rating,
            completion_status: c.completion_status,
            language: c.language,
            word_count: c.word_count,
            chapter_count: c.chapter_count,
            likes_count: c.likes_count,
            views_count: c.views_count,
            fandoms: cand_fandoms,
            primary_tags,
            mood_badges,
            score: (final_score * 1000.0).round() / 1000.0,
            pmi_contribution: (pmi_contribution * 1000.0).round() / 1000.0,
            reasons,
            stale_resume_chapter: c.stale_resume_chapter,
            stale_days_ago: c.stale_days_ago,
        });
    }

    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.likes_count.cmp(&a.likes_count))
    });
    scored.truncate(clamped_limit);

    Ok(WorkRecommendationsResponse {
        source_work_id,
        mode,
        pmi_active,
        items: scored,
    })
}

/// Builds personalized multi-cluster "For You" shelves + stale-reading reminders for a logged-in reader.
pub async fn get_for_you_shelves(
    state: &AppState,
    user_id: Uuid,
    is_adult_verified: bool,
) -> AppResult<ForYouResponse> {
    let stale_reminders = get_stale_reading_reminders(state, user_id, is_adult_verified, 6).await?;

    #[derive(sqlx::FromRow)]
    struct AnchorRow {
        work_id: Uuid,
        slug: String,
        title: String,
        primary_fandom_id: Option<Uuid>,
        primary_fandom_name: Option<String>,
        author_moods: Vec<String>,
        emotional_valence: f32,
        tension_score: f32,
        engagement_kind: String,
    }

    let anchors: Vec<AnchorRow> = sqlx::query_as(
        r#"
        WITH positive_engagements AS (
            SELECT
                p.work_id,
                CASE
                    WHEN p.reading_state = 'completed' THEN 'finished'
                    WHEN p.reading_state = 'caught_up_in_progress' THEN 'caught up on'
                    ELSE 'read'
                END AS engagement_kind,
                p.last_read_at AS activity_at,
                CASE WHEN p.reading_state = 'completed' THEN 3 ELSE 2 END AS priority
            FROM user_work_progress p
            WHERE p.user_id = $1
              AND p.reading_state IN ('completed', 'caught_up_in_progress')

            UNION ALL

            SELECT
                l.work_id,
                'liked' AS engagement_kind,
                l.created_at AS activity_at,
                3 AS priority
            FROM work_likes l
            WHERE l.user_id = $1
        ),
        deduped AS (
            SELECT DISTINCT ON (work_id)
                work_id, engagement_kind, activity_at, priority
            FROM positive_engagements
            ORDER BY work_id, priority DESC, activity_at DESC
        )
        SELECT
            d.work_id,
            w.slug::text AS slug,
            w.title::text AS title,
            (
                SELECT wf.fandom_id FROM work_fandoms wf
                WHERE wf.work_id = w.id
                ORDER BY wf.fandom_id ASC LIMIT 1
            ) AS primary_fandom_id,
            (
                SELECT f.name::text FROM work_fandoms wf
                JOIN fandoms f ON f.id = wf.fandom_id
                WHERE wf.work_id = w.id
                ORDER BY wf.fandom_id ASC LIMIT 1
            ) AS primary_fandom_name,
            COALESCE(wtp.author_moods, '{}'::text[]) AS author_moods,
            COALESCE(wtp.emotional_valence, 0.0) AS emotional_valence,
            COALESCE(wtp.tension_score, 0.3) AS tension_score,
            d.engagement_kind
        FROM deduped d
        JOIN works w ON w.id = d.work_id
        LEFT JOIN work_taste_profiles wtp ON wtp.work_id = w.id
        WHERE w.status = 'published'
          AND ($2::bool OR w.rating IN ('general', 'teen'))
        ORDER BY d.priority DESC, d.activity_at DESC
        LIMIT 15
        "#,
    )
    .bind(user_id)
    .bind(is_adult_verified)
    .fetch_all(state.db())
    .await?;

    // Cluster distinct taste pockets by (primary_fandom_id, mood_bucket) so distinct moods never blur!
    let mut seen_clusters: HashSet<(Option<Uuid>, String)> = HashSet::new();
    let mut used_work_ids: HashSet<Uuid> = HashSet::new();
    let mut shelves: Vec<ForYouShelf> = Vec::new();

    for anchor in anchors {
        if shelves.len() >= 3 {
            break;
        }
        let mood_bucket = anchor.author_moods.first().cloned().unwrap_or_else(|| {
            if anchor.emotional_valence < -0.25 {
                "dark".to_string()
            } else if anchor.emotional_valence > 0.25 {
                "cozy".to_string()
            } else if anchor.tension_score > 0.55 {
                "tense".to_string()
            } else {
                "reflective".to_string()
            }
        });

        let cluster_key = (anchor.primary_fandom_id, mood_bucket.clone());
        if !seen_clusters.insert(cluster_key) {
            continue;
        }

        let recs = get_similar_works(
            state,
            anchor.work_id,
            RecommendationMode::WithCrossovers,
            Some(user_id),
            is_adult_verified,
            8,
            false,
        )
        .await?;

        let mut unique_items = Vec::new();
        for item in recs.items {
            if used_work_ids.insert(item.work_id) {
                unique_items.push(item);
            }
            if unique_items.len() >= 4 {
                break;
            }
        }

        if unique_items.is_empty() {
            continue;
        }

        let mood_desc = mood_display(&mood_bucket)
            .map(|(label, icon)| format!("{} {}", icon, label))
            .unwrap_or_else(|| "Matched atmosphere".to_string());

        let fandom_part = anchor
            .primary_fandom_name
            .unwrap_or_else(|| "Your fandoms".to_string());

        shelves.push(ForYouShelf {
            cluster_title: format!(
                "Because you {} \"{}\"",
                anchor.engagement_kind, anchor.title
            ),
            cluster_subtitle: format!("{} · {}", fandom_part, mood_desc),
            anchor_work_title: anchor.title,
            anchor_work_slug: anchor.slug,
            items: unique_items,
        });
    }

    Ok(ForYouResponse {
        stale_reminders,
        shelves,
    })
}

async fn load_fandom_names_batch(
    db: &sqlx::PgPool,
    work_ids: &[Uuid],
) -> AppResult<HashMap<Uuid, Vec<String>>> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        r#"
        SELECT wf.work_id, f.name::text
        FROM work_fandoms wf
        JOIN fandoms f ON f.id = wf.fandom_id
        WHERE wf.work_id = ANY($1)
        ORDER BY f.name ASC
        "#,
    )
    .bind(work_ids)
    .fetch_all(db)
    .await?;

    let mut map: HashMap<Uuid, Vec<String>> = HashMap::new();
    for (wid, name) in rows {
        map.entry(wid).or_default().push(name);
    }
    Ok(map)
}

type TagBatchResult = (HashMap<Uuid, Vec<(String, String)>>, HashMap<String, f64>);

async fn load_tags_and_idf_batch(
    db: &sqlx::PgPool,
    work_ids: &[Uuid],
    total_works: i64,
) -> AppResult<TagBatchResult> {
    // Load global tags + scoped tags (characters/ships) with corpus frequencies for IDF weighting
    let global_rows: Vec<(Uuid, Uuid, String, i64)> = sqlx::query_as(
        r#"
        SELECT wgt.work_id, gt.id, gt.name::text,
               (SELECT COUNT(*) FROM work_global_tags wgt2 WHERE wgt2.tag_id = gt.id) AS freq
        FROM work_global_tags wgt
        JOIN global_tags gt ON gt.id = wgt.tag_id
        WHERE wgt.work_id = ANY($1)
        "#,
    )
    .bind(work_ids)
    .fetch_all(db)
    .await?;

    let scoped_rows: Vec<(Uuid, Uuid, String, i64)> = sqlx::query_as(
        r#"
        SELECT wst.work_id, st.id, st.canonical_name::text,
               (SELECT COUNT(*) FROM work_scoped_tags wst2 WHERE wst2.tag_id = st.id) AS freq
        FROM work_scoped_tags wst
        JOIN scoped_tags st ON st.id = wst.tag_id
        WHERE wst.work_id = ANY($1)
        "#,
    )
    .bind(work_ids)
    .fetch_all(db)
    .await?;

    let mut work_tags: HashMap<Uuid, Vec<(String, String)>> = HashMap::new();
    let mut idf_map: HashMap<String, f64> = HashMap::new();
    let n = (total_works.max(1) as f64) + 1.0;

    for (wid, tid, name, freq) in global_rows {
        let key = format!("g:{}", tid);
        let idf = (n / (freq.max(1) as f64 + 1.0)).ln() + 1.0;
        idf_map.insert(key.clone(), idf);
        work_tags.entry(wid).or_default().push((key, name));
    }

    for (wid, stid, name, freq) in scoped_rows {
        let key = format!("s:{}", stid);
        let idf = ((n / (freq.max(1) as f64 + 1.0)).ln() + 1.0) * 1.15;
        idf_map.insert(key.clone(), idf);
        work_tags.entry(wid).or_default().push((key, name));
    }

    Ok((work_tags, idf_map))
}

async fn load_vibe_tallies_batch(
    db: &sqlx::PgPool,
    work_ids: &[Uuid],
) -> AppResult<HashMap<Uuid, Vec<(String, i32)>>> {
    let rows: Vec<(Uuid, String, i32)> = sqlx::query_as(
        r#"
        SELECT work_id, vibe_key, vote_count
        FROM work_vibe_tallies
        WHERE work_id = ANY($1) AND dimension = 'mood' AND vote_count > 0
        ORDER BY vote_count DESC
        "#,
    )
    .bind(work_ids)
    .fetch_all(db)
    .await?;

    let mut map: HashMap<Uuid, Vec<(String, i32)>> = HashMap::new();
    for (wid, key, count) in rows {
        map.entry(wid).or_default().push((key, count));
    }
    Ok(map)
}

fn build_mood_vector(
    author_moods: &[String],
    reader_tallies: Option<&Vec<(String, i32)>>,
) -> HashMap<String, f64> {
    let mut vec: HashMap<String, f64> = HashMap::new();
    for mood in author_moods {
        *vec.entry(mood.clone()).or_insert(0.0) += 1.0;
    }
    if let Some(tallies) = reader_tallies {
        let total: f64 = tallies.iter().map(|(_, c)| f64::from(*c)).sum();
        if total > 0.0 {
            // Reader consensus scales smoothly up to 1.5x as anonymous votes accumulate
            let confidence = (total / 10.0).min(1.0) * 1.5;
            for (mood, count) in tallies {
                let share = f64::from(*count) / total;
                *vec.entry(mood.clone()).or_insert(0.0) += share * confidence;
            }
        }
    }
    vec
}

fn cosine_mood_similarity(
    a: &HashMap<String, f64>,
    b: &HashMap<String, f64>,
) -> (f64, Vec<String>) {
    if a.is_empty() || b.is_empty() {
        return (0.0, Vec::new());
    }
    let mut dot = 0.0;
    let mut shared: Vec<(String, f64)> = Vec::new();
    for (k, va) in a {
        if let Some(vb) = b.get(k) {
            let prod = va * vb;
            dot += prod;
            shared.push((k.clone(), prod));
        }
    }
    let norm_a = a.values().map(|v| v * v).sum::<f64>().sqrt();
    let norm_b = b.values().map(|v| v * v).sum::<f64>().sqrt();
    if norm_a <= 1e-9 || norm_b <= 1e-9 {
        return (0.0, Vec::new());
    }

    shared.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap_or(std::cmp::Ordering::Equal));
    let shared_keys = shared.into_iter().take(2).map(|(k, _)| k).collect();
    ((dot / (norm_a * norm_b)).clamp(0.0, 1.0), shared_keys)
}

#[allow(clippy::too_many_arguments)]
fn compute_stylometry_similarity(
    a_dialogue: f32,
    a_sent: f32,
    a_lex: f32,
    a_pov: &str,
    a_pacing: f32,
    a_valence: f32,
    a_tension: f32,
    b_dialogue: f32,
    b_sent: f32,
    b_lex: f32,
    b_pov: &str,
    b_pacing: f32,
    b_valence: f32,
    b_tension: f32,
) -> f64 {
    let d_dialogue = 1.0 - f64::from((a_dialogue - b_dialogue).abs()).min(1.0);
    let d_sent = 1.0 - (f64::from((a_sent - b_sent).abs()) / 25.0).min(1.0);
    let d_lex = 1.0 - (f64::from((a_lex - b_lex).abs()) / 0.5).min(1.0);
    let d_pacing = 1.0 - f64::from((a_pacing - b_pacing).abs()).min(1.0);
    let d_valence = 1.0 - (f64::from((a_valence - b_valence).abs()) / 2.0).min(1.0);
    let d_tension = 1.0 - f64::from((a_tension - b_tension).abs()).min(1.0);
    let d_pov = if a_pov == b_pov { 1.0 } else { 0.35 };

    (0.24 * d_valence
        + 0.22 * d_tension
        + 0.16 * d_pacing
        + 0.14 * d_dialogue
        + 0.10 * d_sent
        + 0.07 * d_lex
        + 0.07 * d_pov)
        .clamp(0.0, 1.0)
}

fn compute_idf_tag_overlap(
    src_tags: Option<&Vec<(String, String)>>,
    cand_tags: Option<&Vec<(String, String)>>,
    idf_map: &HashMap<String, f64>,
) -> (f64, Vec<String>) {
    let (Some(src), Some(cand)) = (src_tags, cand_tags) else {
        return (0.0, Vec::new());
    };
    if src.is_empty() || cand.is_empty() {
        return (0.0, Vec::new());
    }

    let src_set: HashMap<&str, &str> = src
        .iter()
        .map(|(k, name)| (k.as_str(), name.as_str()))
        .collect();
    let cand_set: HashSet<&str> = cand.iter().map(|(k, _)| k.as_str()).collect();

    let mut inter_weight = 0.0;
    let mut shared_ranked: Vec<(String, f64)> = Vec::new();
    for (k, name) in &src_set {
        if cand_set.contains(k) {
            let w = *idf_map.get(*k).unwrap_or(&1.0);
            inter_weight += w;
            shared_ranked.push(((*name).to_string(), w));
        }
    }

    let mut union_keys: HashSet<&str> = src_set.keys().copied().collect();
    union_keys.extend(cand_set.iter().copied());
    let union_weight: f64 = union_keys
        .iter()
        .map(|k| *idf_map.get(*k).unwrap_or(&1.0))
        .sum();

    if union_weight <= 1e-9 {
        return (0.0, Vec::new());
    }

    shared_ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let top_shared = shared_ranked.into_iter().take(2).map(|(n, _)| n).collect();

    ((inter_weight / union_weight).clamp(0.0, 1.0), top_shared)
}

fn collect_display_mood_badges(
    author_moods: &[String],
    reader_tallies: Option<&Vec<(String, i32)>>,
) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for m in author_moods {
        if !keys.contains(m) {
            keys.push(m.clone());
        }
    }
    if let Some(tallies) = reader_tallies {
        for (m, _) in tallies.iter().take(3) {
            if !keys.contains(m) {
                keys.push(m.clone());
            }
        }
    }
    keys.into_iter()
        .take(3)
        .filter_map(|k| mood_display(&k).map(|(label, icon)| format!("{} {}", icon, label)))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn generate_reasons(
    vector_sim: Option<f64>,
    shared_moods: &[String],
    stylometry_score: f64,
    top_shared_tags: &[String],
    pmi_contribution: f64,
    is_crossover: bool,
    cand_fandoms: &[String],
    src_fandom_names: &HashSet<&str>,
    src_pacing: &Option<String>,
    cand_pacing: &Option<String>,
    cand_dialogue_ratio: f32,
) -> Vec<String> {
    let mut reasons = Vec::new();

    if is_crossover {
        let extra_fandoms: Vec<&str> = cand_fandoms
            .iter()
            .map(String::as_str)
            .filter(|f| !src_fandom_names.contains(f))
            .collect();
        if let Some(other) = extra_fandoms.first() {
            reasons.push(format!("Crossover with {}", other));
        }
    }

    if !shared_moods.is_empty() {
        let labels: Vec<&str> = shared_moods
            .iter()
            .filter_map(|m| mood_display(m).map(|(l, _)| l))
            .collect();
        if !labels.is_empty() {
            reasons.push(format!("Shared mood: {}", labels.join(" & ")));
        }
    }

    if let Some(vsim) = vector_sim {
        if vsim >= 0.78 && reasons.len() < 2 {
            reasons.push("Strong prose & atmosphere match".to_string());
        }
    }

    if !top_shared_tags.is_empty() && reasons.len() < 2 {
        reasons.push(format!("Shared tags: {}", top_shared_tags.join(", ")));
    }

    if pmi_contribution >= 0.03 && reasons.len() < 2 {
        reasons.push("Often completed by the same readers".to_string());
    }

    if reasons.len() < 2 && stylometry_score >= 0.78 {
        if let (Some(sp), Some(cp)) = (src_pacing, cand_pacing) {
            if sp == cp {
                if let Some(lbl) = pacing_label(sp) {
                    reasons.push(format!("Similar {}", lbl.to_lowercase()));
                }
            }
        }
        if reasons.len() < 2 {
            if cand_dialogue_ratio >= 0.35 {
                reasons.push("Similar dialogue-rich prose rhythm".to_string());
            } else {
                reasons.push("Similar narrative voice & pacing".to_string());
            }
        }
    }

    if reasons.is_empty() {
        reasons.push("Same fandom & compatible reading feel".to_string());
    }

    // Touch focus_label to keep curated helpers consistently referenced
    let _ = focus_label("balanced");

    reasons.truncate(2);
    reasons
}
