//! Background recommendation handlers:
//! 1. `handle_analyze_work_taste`: Pure-Rust stylometry + stratified multi-chunk local
//!    semantic embedding (`intfloat/multilingual-e5-small` via TEI sidecar).
//! 2. `handle_compute_recommendation_pmi`: Phase 3 scoped co-completion PMI computation
//!    and automatic statistical readiness gate evaluation (runs safely in Shadow Mode).

use serde::Deserialize;
use shared::{
    config::AppConfig,
    models::recommendation::{
        PMI_MIN_CATALOG_COVERAGE, PMI_MIN_ELIGIBLE_READERS, PMI_MIN_QUALIFIED_EDGES,
        STALE_READING_DAYS,
    },
    stylometry::{
        analyze_prose, build_embedding_chunks, format_pgvector, select_stratified_indices,
        weighted_mean_pool_l2_normalize,
    },
    BlobStorageClient,
};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
struct OpenAiEmbeddingResponse {
    data: Vec<OpenAiEmbeddingData>,
}

#[derive(Debug, Deserialize)]
struct OpenAiEmbeddingData {
    index: usize,
    embedding: Vec<f32>,
}

/// Calls the local self-hosted TEI embedding sidecar (`POST /v1/embeddings`) with batched
/// stratified chunks and returns a single L2-normalized weighted-mean vector.
///
/// Gracefully returns `Ok(None)` if `EMBEDDING_SERVICE_URL` is unset or the sidecar is
/// temporarily unavailable, ensuring stylometry always persists.
pub async fn fetch_pooled_embedding(
    config: &AppConfig,
    chunks: &[(String, f32)],
) -> anyhow::Result<Option<Vec<f32>>> {
    let base_url = match &config.embedding_service_url {
        Some(url) if !url.trim().is_empty() => url.trim_end_matches('/'),
        _ => return Ok(None),
    };
    if chunks.is_empty() {
        return Ok(None);
    }

    let inputs: Vec<&str> = chunks.iter().map(|(text, _)| text.as_str()).collect();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(config.embedding_timeout_ms))
        .build()?;

    let endpoint = format!("{}/v1/embeddings", base_url);
    let resp = match client
        .post(&endpoint)
        .json(&serde_json::json!({
            "model": config.embedding_model,
            "input": inputs,
        }))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(
                "Local embedding sidecar unreachable at {} (graceful fallback): {}",
                endpoint,
                e
            );
            return Ok(None);
        }
    };

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        tracing::warn!(
            "Local embedding sidecar returned {} (graceful fallback): {}",
            status,
            body.chars().take(200).collect::<String>()
        );
        return Ok(None);
    }

    let parsed: OpenAiEmbeddingResponse = match resp.json().await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("Failed to parse embedding sidecar JSON response: {}", e);
            return Ok(None);
        }
    };

    let mut weighted_vecs: Vec<(Vec<f32>, f32)> = Vec::with_capacity(parsed.data.len());
    for item in parsed.data {
        if let Some((_, weight)) = chunks.get(item.index) {
            if item.embedding.len() == 384 {
                weighted_vecs.push((item.embedding, *weight));
            }
        }
    }

    Ok(weighted_mean_pool_l2_normalize(&weighted_vecs))
}

/// Computes deterministic prose stylometry and optional local semantic embedding for a work.
pub async fn handle_analyze_work_taste(
    db: &PgPool,
    storage: &BlobStorageClient,
    config: &AppConfig,
    work_id: Uuid,
) -> anyhow::Result<()> {
    let work_row: Option<(String, Option<String>, String)> = sqlx::query_as(
        r#"
        SELECT title::text, summary, status::text
        FROM works
        WHERE id = $1
        "#,
    )
    .bind(work_id)
    .fetch_optional(db)
    .await?;

    let (title, summary_opt, status) = match work_row {
        Some(r) => r,
        None => {
            tracing::debug!("Skipping taste analysis for missing work {}", work_id);
            return Ok(());
        }
    };

    if status == "deleted" {
        return Ok(());
    }

    let summary = summary_opt.unwrap_or_default();

    let fandoms: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT f.name::text
        FROM work_fandoms wf
        JOIN fandoms f ON f.id = wf.fandom_id
        WHERE wf.work_id = $1
        ORDER BY f.name ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let mut tags: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT gt.name::text
        FROM work_global_tags wgt
        JOIN global_tags gt ON gt.id = wgt.tag_id
        WHERE wgt.work_id = $1
        ORDER BY gt.name ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let scoped_tags: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT st.canonical_name::text
        FROM work_scoped_tags wst
        JOIN scoped_tags st ON st.id = wst.tag_id
        WHERE wst.work_id = $1
        ORDER BY st.canonical_name ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;
    tags.extend(scoped_tags);

    let author_moods: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT author_moods
        FROM work_taste_profiles
        WHERE work_id = $1
        "#,
    )
    .bind(work_id)
    .fetch_optional(db)
    .await?
    .unwrap_or_default();

    // Fetch published chapter blob paths in order, then stratified-sample at most 16 chapters (O(1) on 1M-word epics)
    let chapter_paths: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT s3_blob_path
        FROM chapters
        WHERE work_id = $1 AND published_at IS NOT NULL
        ORDER BY sequence_number ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let sample_indices = select_stratified_indices(chapter_paths.len(), 16);
    let mut chapter_htmls = Vec::with_capacity(sample_indices.len());
    for idx in sample_indices {
        let blob_path = &chapter_paths[idx];
        match storage.fetch_chapter_html(blob_path).await {
            Ok(html) => chapter_htmls.push(html),
            Err(e) => {
                tracing::warn!(
                    "Unable to fetch chapter blob '{}' for taste analysis on work {}: {}",
                    blob_path,
                    work_id,
                    e
                );
            }
        }
    }

    let profile = analyze_prose(&chapter_htmls);

    let use_e5_prefix = config.embedding_model.to_ascii_lowercase().contains("e5");
    let chunks = build_embedding_chunks(
        &title,
        &summary,
        &fandoms,
        &tags,
        &author_moods,
        &chapter_htmls,
        11,
        use_e5_prefix,
    );

    let embedding_vec = fetch_pooled_embedding(config, &chunks).await?;

    if let Some(vec) = embedding_vec {
        let pgvec_literal = format_pgvector(&vec);
        sqlx::query(
            r#"
            INSERT INTO work_taste_profiles (
                work_id, dialogue_ratio, avg_sentence_length, lexical_diversity,
                pov_style, pacing_index, emotional_valence, tension_score,
                analyzed_word_count, vibe_embedding, embedding_model, embedding_updated_at, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::vector, $11, NOW(), NOW())
            ON CONFLICT (work_id) DO UPDATE SET
                dialogue_ratio = EXCLUDED.dialogue_ratio,
                avg_sentence_length = EXCLUDED.avg_sentence_length,
                lexical_diversity = EXCLUDED.lexical_diversity,
                pov_style = EXCLUDED.pov_style,
                pacing_index = EXCLUDED.pacing_index,
                emotional_valence = EXCLUDED.emotional_valence,
                tension_score = EXCLUDED.tension_score,
                analyzed_word_count = EXCLUDED.analyzed_word_count,
                vibe_embedding = EXCLUDED.vibe_embedding,
                embedding_model = EXCLUDED.embedding_model,
                embedding_updated_at = NOW(),
                updated_at = NOW()
            "#,
        )
        .bind(work_id)
        .bind(profile.dialogue_ratio)
        .bind(profile.avg_sentence_length)
        .bind(profile.lexical_diversity)
        .bind(&profile.pov_style)
        .bind(profile.pacing_index)
        .bind(profile.emotional_valence)
        .bind(profile.tension_score)
        .bind(profile.analyzed_word_count)
        .bind(pgvec_literal)
        .bind(&config.embedding_model)
        .execute(db)
        .await?;

        tracing::info!(
            "Updated stylometry + 384d semantic embedding for work {} ({} words analyzed, {} chunks)",
            work_id,
            profile.analyzed_word_count,
            chunks.len()
        );
    } else {
        sqlx::query(
            r#"
            INSERT INTO work_taste_profiles (
                work_id, dialogue_ratio, avg_sentence_length, lexical_diversity,
                pov_style, pacing_index, emotional_valence, tension_score,
                analyzed_word_count, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, NOW())
            ON CONFLICT (work_id) DO UPDATE SET
                dialogue_ratio = EXCLUDED.dialogue_ratio,
                avg_sentence_length = EXCLUDED.avg_sentence_length,
                lexical_diversity = EXCLUDED.lexical_diversity,
                pov_style = EXCLUDED.pov_style,
                pacing_index = EXCLUDED.pacing_index,
                emotional_valence = EXCLUDED.emotional_valence,
                tension_score = EXCLUDED.tension_score,
                analyzed_word_count = EXCLUDED.analyzed_word_count,
                updated_at = NOW()
            "#,
        )
        .bind(work_id)
        .bind(profile.dialogue_ratio)
        .bind(profile.avg_sentence_length)
        .bind(profile.lexical_diversity)
        .bind(&profile.pov_style)
        .bind(profile.pacing_index)
        .bind(profile.emotional_valence)
        .bind(profile.tension_score)
        .bind(profile.analyzed_word_count)
        .execute(db)
        .await?;

        tracing::info!(
            "Updated stylometry profile for work {} ({} words analyzed; embedding skipped)",
            work_id,
            profile.analyzed_word_count
        );
    }

    Ok(())
}

/// Phase 3 batch job: computes scoped co-completion PMI edges and evaluates the automatic
/// statistical readiness gate (`recommendation_engine_status`).
///
/// Runs cleanly in `shadow` mode (computes & stores edges for Admin diagnostics while
/// live ranking keeps PMI weight at `0.0`).
pub async fn handle_compute_recommendation_pmi(db: &PgPool) -> anyhow::Result<()> {
    let gate_mode: String =
        sqlx::query_scalar("SELECT pmi_gate_mode FROM recommendation_engine_status WHERE id = 1")
            .fetch_optional(db)
            .await?
            .unwrap_or_else(|| "shadow".to_string());

    if gate_mode == "disabled" {
        tracing::debug!("Recommendation PMI computation skipped (pmi_gate_mode = disabled)");
        return Ok(());
    }

    // 1. Load fandom membership for published works (for same_fandom tagging on edges)
    let fandom_rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        r#"
        SELECT wf.work_id, wf.fandom_id
        FROM work_fandoms wf
        JOIN works w ON w.id = wf.work_id
        WHERE w.status = 'published'
        "#,
    )
    .fetch_all(db)
    .await?;

    let mut work_fandoms: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
    for (work_id, fandom_id) in fandom_rows {
        work_fandoms.entry(work_id).or_default().insert(fandom_id);
    }

    let total_published_works: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM works WHERE status = 'published'")
            .fetch_one(db)
            .await?;

    // 2. Build commitment weights per (user_id, work_id) from reading progress + likes.
    // Penalizes/excludes early stale drop-offs (<20% chapters read & untouched >= 14 days, unliked).
    #[derive(sqlx::FromRow)]
    struct EngagementRow {
        user_id: Uuid,
        work_id: Uuid,
        reading_state: Option<String>,
        liked: bool,
        progress_ratio: f64,
        is_stale: bool,
    }

    let rows: Vec<EngagementRow> = sqlx::query_as(
        r#"
        WITH combined AS (
            SELECT
                COALESCE(p.user_id, l.user_id) AS user_id,
                COALESCE(p.work_id, l.work_id) AS work_id,
                p.reading_state::text AS reading_state,
                (l.user_id IS NOT NULL) AS liked,
                LEAST(1.0, GREATEST(0.0, COALESCE(p.work_progress_percent, 0.0) / 100.0)) AS progress_ratio,
                (p.last_read_at IS NOT NULL AND p.last_read_at < NOW() - ($1::bigint * INTERVAL '1 day')) AS is_stale
            FROM user_work_progress p
            FULL OUTER JOIN work_likes l
                ON l.user_id = p.user_id AND l.work_id = p.work_id
        )
        SELECT c.user_id, c.work_id, c.reading_state, c.liked, c.progress_ratio, c.is_stale
        FROM combined c
        JOIN works w ON w.id = c.work_id
        WHERE w.status = 'published'
        "#,
    )
    .bind(STALE_READING_DAYS)
    .fetch_all(db)
    .await?;

    let mut user_works: HashMap<Uuid, Vec<(Uuid, f64)>> = HashMap::new();
    let mut work_reader_counts: HashMap<Uuid, usize> = HashMap::new();

    for row in rows {
        let weight: f64 = match (row.reading_state.as_deref(), row.liked) {
            (Some("completed"), true) => 3.0,
            (Some("caught_up_in_progress"), true) => 2.5,
            (Some("completed"), false) => 1.5,
            (Some("caught_up_in_progress"), false) => 1.2,
            (None, true) => 2.0,
            (Some("reading"), true) => 1.8,
            (Some("caught_up_abandoned"), true) => 1.5,
            (Some("reading"), false) => {
                if row.progress_ratio < 0.20 && row.is_stale {
                    // Early stale drop-off: exclude from positive co-reading edges
                    0.0
                } else if row.progress_ratio >= 0.35 {
                    0.6
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };

        if weight > 0.0 {
            user_works
                .entry(row.user_id)
                .or_default()
                .push((row.work_id, weight));
            *work_reader_counts.entry(row.work_id).or_insert(0) += 1;
        }
    }

    let eligible_readers_count = user_works.values().filter(|v| v.len() >= 3).count() as i32;
    let total_active_readers = user_works.len().max(1) as f64;

    // 3. Accumulate co-reading pairs (bounded to top 60 committed works per reader)
    let mut pair_stats: HashMap<(Uuid, Uuid), (i32, f64)> = HashMap::new();

    for works in user_works.values_mut() {
        if works.len() < 2 {
            continue;
        }
        works.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        if works.len() > 60 {
            works.truncate(60);
        }

        for i in 0..works.len() {
            let (w_a, score_a) = works[i];
            for &(w_b, score_b) in &works[(i + 1)..] {
                if w_a == w_b {
                    continue;
                }
                let pair_weight = (score_a * score_b).sqrt();
                let entry_ab = pair_stats.entry((w_a, w_b)).or_insert((0, 0.0));
                entry_ab.0 += 1;
                entry_ab.1 += pair_weight;

                let entry_ba = pair_stats.entry((w_b, w_a)).or_insert((0, 0.0));
                entry_ba.0 += 1;
                entry_ba.1 += pair_weight;
            }
        }
    }

    // 4. Score PMI per source work and retain top 30 edges per work
    struct PmiEdgeCandidate {
        dst: Uuid,
        co_readers: i32,
        weighted_co: f64,
        pmi_score: f64,
        same_fandom: bool,
    }
    let mut edges_by_source: HashMap<Uuid, Vec<PmiEdgeCandidate>> = HashMap::new();

    for ((src, dst), (co_readers, weighted_co)) in pair_stats {
        if co_readers < 2 {
            continue;
        }
        let count_src = *work_reader_counts.get(&src).unwrap_or(&1) as f64;
        let count_dst = *work_reader_counts.get(&dst).unwrap_or(&1) as f64;

        // Positive Pointwise Mutual Information (PPMI), normalized to [0.0, 1.0]
        let lift = ((co_readers as f64) * total_active_readers) / (count_src * count_dst).max(1.0);
        let raw_pmi = lift.max(1.0).ln();
        let norm_pmi = (raw_pmi / 4.5).clamp(0.0, 1.0);

        let same_fandom = match (work_fandoms.get(&src), work_fandoms.get(&dst)) {
            (Some(a), Some(b)) => !a.is_disjoint(b),
            _ => false,
        };

        // Modest cohesion scaling: prioritize within-fandom/crossover community co-reads
        let final_pmi = if same_fandom {
            norm_pmi
        } else {
            norm_pmi * 0.65
        };

        if final_pmi > 0.05 {
            edges_by_source
                .entry(src)
                .or_default()
                .push(PmiEdgeCandidate {
                    dst,
                    co_readers,
                    weighted_co,
                    pmi_score: final_pmi,
                    same_fandom,
                });
        }
    }

    let mut final_edges: Vec<(Uuid, PmiEdgeCandidate)> = Vec::new();
    let mut qualified_edges_count: i32 = 0;
    let mut works_with_3_qualified: i64 = 0;

    for (src, mut targets) in edges_by_source {
        targets.sort_by(|a, b| {
            b.pmi_score
                .partial_cmp(&a.pmi_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        targets.truncate(30);

        let mut qualified_for_src = 0;
        for edge in targets {
            if edge.co_readers >= 5 && edge.pmi_score > 0.25 {
                qualified_edges_count += 1;
                qualified_for_src += 1;
            }
            final_edges.push((src, edge));
        }
        if qualified_for_src >= 3 {
            works_with_3_qualified += 1;
        }
    }

    let catalog_coverage_ratio = if total_published_works > 0 {
        works_with_3_qualified as f64 / total_published_works as f64
    } else {
        0.0
    };

    let is_statistically_ready = eligible_readers_count >= PMI_MIN_ELIGIBLE_READERS
        && qualified_edges_count >= PMI_MIN_QUALIFIED_EDGES
        && catalog_coverage_ratio >= PMI_MIN_CATALOG_COVERAGE;

    // 5. Persist atomically
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM work_co_reading_edges")
        .execute(&mut *tx)
        .await?;

    for (src, edge) in &final_edges {
        sqlx::query(
            r#"
            INSERT INTO work_co_reading_edges (
                source_work_id, target_work_id, co_readers, weighted_co_score,
                pmi_score, same_fandom, computed_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, NOW())
            "#,
        )
        .bind(src)
        .bind(edge.dst)
        .bind(edge.co_readers)
        .bind(edge.weighted_co)
        .bind(edge.pmi_score)
        .bind(edge.same_fandom)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        r#"
        UPDATE recommendation_engine_status
        SET eligible_readers_count = $1,
            qualified_edges_count = $2,
            catalog_coverage_ratio = $3,
            is_statistically_ready = $4,
            last_computed_at = NOW()
        WHERE id = 1
        "#,
    )
    .bind(eligible_readers_count)
    .bind(qualified_edges_count)
    .bind(catalog_coverage_ratio)
    .bind(is_statistically_ready)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    tracing::info!(
        "Recommendation PMI recomputed (mode={}, edges={}, eligible_readers={}, qualified_edges={}, coverage={:.1}%, ready={})",
        gate_mode,
        final_edges.len(),
        eligible_readers_count,
        qualified_edges_count,
        catalog_coverage_ratio * 100.0,
        is_statistically_ready
    );

    Ok(())
}
