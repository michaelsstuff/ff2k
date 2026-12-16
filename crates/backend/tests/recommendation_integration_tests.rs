use backend::{services::recommendation_service, state::AppState};
use deadpool_redis::{Config as RedisConfig, Runtime};
use shared::{
    config::AppConfig,
    models::recommendation::{RecommendationMode, SubmitVibeVoteRequest},
    stylometry::format_pgvector,
    BlobStorageClient,
};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use uuid::Uuid;

async fn setup_test_state() -> Option<AppState> {
    let config = AppConfig::load_from_env().ok()?;
    let db = match PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(2))
        .connect(&config.database_url)
        .await
    {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!(
                "Skipping recommendation integration test; DB not available: {:?}",
                e
            );
            return None;
        }
    };

    sqlx::migrate!("../../migrations")
        .run(&db)
        .await
        .expect("Failed to run migrations");

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = redis_cfg.create_pool(Some(Runtime::Tokio1)).ok()?;
    let storage = BlobStorageClient::new(&config).await;
    Some(AppState::new(db, redis, config, storage))
}

fn make_unit_vec(axis_a: usize, axis_b: usize, weight_a: f32, weight_b: f32) -> String {
    let mut v = vec![0.0_f32; 384];
    v[axis_a] = weight_a;
    v[axis_b] = weight_b;
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    for x in &mut v {
        *x /= norm;
    }
    format_pgvector(&v)
}

#[tokio::test]
async fn test_hybrid_recommendations_pivots_age_gate_stale_reading_anonymous_votes_and_shadow_pmi()
{
    let Some(state) = setup_test_state().await else {
        return;
    };
    let db = state.db();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];

    // 1. Seed isolated author + viewer + 2 fandoms
    let author_id = Uuid::new_v4();
    let viewer_id = Uuid::new_v4();
    sqlx::query(
        r#"
        INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled)
        VALUES ($1, $2, $3, 'author', '1992-01-01', TRUE, TRUE),
               ($4, $5, $6, 'reader', '1995-05-05', TRUE, TRUE)
        "#,
    )
    .bind(author_id)
    .bind(format!("rec_author_{}", suffix))
    .bind(format!("rec_author_{}@example.com", suffix))
    .bind(viewer_id)
    .bind(format!("rec_viewer_{}", suffix))
    .bind(format!("rec_viewer_{}@example.com", suffix))
    .execute(db)
    .await
    .expect("insert users");

    let fandom_a = Uuid::new_v4();
    let fandom_b = Uuid::new_v4();
    sqlx::query("INSERT INTO fandoms (id, name, slug) VALUES ($1, $2, $3), ($4, $5, $6)")
        .bind(fandom_a)
        .bind(format!("Rec Fandom A {}", suffix))
        .bind(format!("rec-fandom-a-{}", suffix))
        .bind(fandom_b)
        .bind(format!("Rec Fandom B {}", suffix))
        .bind(format!("rec-fandom-b-{}", suffix))
        .execute(db)
        .await
        .expect("insert fandoms");

    // 2. Seed 5 works in Fandom A (and 1 crossover A+B):
    // - src: General, dark+tense, vector near axis 0
    // - cand_match: General, dark+tense, vector near axis 0 (best match)
    // - cand_mismatch: General, cozy+humorous, vector near axis 1 (lower match)
    // - cand_explicit: Explicit, dark+tense, vector near axis 0 (must be hidden from unverified viewers!)
    // - cand_crossover: General, A+B crossover, dark+mysterious, vector near axis 0
    // - cand_active_read: General, A, recently active read (2d ago -> must be excluded)
    // - cand_stale_read: General, A, stale paused read (21d ago -> must appear with stale_resume_chapter!)
    let w_src = Uuid::new_v4();
    let w_match = Uuid::new_v4();
    let w_mismatch = Uuid::new_v4();
    let w_explicit = Uuid::new_v4();
    let w_crossover = Uuid::new_v4();
    let w_active = Uuid::new_v4();
    let w_stale = Uuid::new_v4();

    let works_spec = [
        (w_src, "src", "Source Dark Noir", "general", 4000, 100),
        (w_match, "match", "Matched Dark Noir", "general", 4200, 95),
        (w_mismatch, "mismatch", "Cozy Tea Shop", "general", 3800, 90),
        (
            w_explicit,
            "explicit",
            "Explicit Dark Noir",
            "explicit",
            4100,
            120,
        ),
        (
            w_crossover,
            "xover",
            "Cross-World Noir",
            "general",
            4300,
            88,
        ),
        (
            w_active,
            "active",
            "Actively Reading Noir",
            "general",
            4000,
            92,
        ),
        (
            w_stale,
            "stale",
            "Forgotten Paused Noir",
            "general",
            4100,
            91,
        ),
    ];

    for (wid, slug_part, title, rating, wc, likes) in works_spec {
        sqlx::query(
            r#"
            INSERT INTO works (id, title, slug, summary, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status)
            VALUES ($1, $2, $3, 'Test summary for recommendation scoring.', $4::content_rating, 'en', $5, 3, $6, 1000, 0.12, 'published'::work_status, 'complete'::completion_status)
            "#,
        )
        .bind(wid)
        .bind(format!("{} {}", title, suffix))
        .bind(format!("rec-{}-{}", slug_part, suffix))
        .bind(rating)
        .bind(wc)
        .bind(likes)
        .execute(db)
        .await
        .expect("insert work");

        sqlx::query(
            "INSERT INTO work_authors (work_id, user_id, is_owner, status) VALUES ($1, $2, TRUE, 'accepted'::collaboration_status)",
        )
        .bind(wid)
        .bind(author_id)
        .execute(db)
        .await
        .expect("link author");

        sqlx::query("INSERT INTO work_fandoms (work_id, fandom_id) VALUES ($1, $2)")
            .bind(wid)
            .bind(fandom_a)
            .execute(db)
            .await
            .expect("link fandom A");
    }

    // Link Fandom B to crossover work ONLY
    sqlx::query("INSERT INTO work_fandoms (work_id, fandom_id) VALUES ($1, $2)")
        .bind(w_crossover)
        .bind(fandom_b)
        .execute(db)
        .await
        .expect("link fandom B to crossover");

    // 3. Seed work_taste_profiles with distinct stylometry + author moods + pgvector 384d vectors
    let dark_vec = make_unit_vec(0, 2, 0.98, 0.20);
    let cozy_vec = make_unit_vec(1, 3, 0.98, 0.20);

    let dark_moods = vec!["dark".to_string(), "tense".to_string()];
    let cozy_moods = vec!["cozy".to_string(), "humorous".to_string()];

    for (wid, moods, valence, tension, vec_lit) in [
        (w_src, &dark_moods, -0.75_f32, 0.85_f32, &dark_vec),
        (w_match, &dark_moods, -0.70, 0.82, &dark_vec),
        (w_mismatch, &cozy_moods, 0.80, 0.10, &cozy_vec),
        (w_explicit, &dark_moods, -0.72, 0.84, &dark_vec),
        (w_crossover, &dark_moods, -0.68, 0.80, &dark_vec),
        (w_active, &dark_moods, -0.74, 0.83, &dark_vec),
        (w_stale, &dark_moods, -0.65, 0.78, &dark_vec),
    ] {
        sqlx::query(
            r#"
            INSERT INTO work_taste_profiles (
                work_id, dialogue_ratio, avg_sentence_length, lexical_diversity,
                pov_style, pacing_index, emotional_valence, tension_score,
                analyzed_word_count, author_moods, author_pacing, author_focus,
                vibe_embedding, embedding_model, embedding_updated_at
            )
            VALUES ($1, 0.30, 14.0, 0.70, 'third', 0.65, $2, $3, 4000, $4, 'slow', 'character', $5::vector, 'intfloat/multilingual-e5-small', NOW())
            "#,
        )
        .bind(wid)
        .bind(valence)
        .bind(tension)
        .bind(moods)
        .bind(vec_lit)
        .execute(db)
        .await
        .expect("insert taste profile");
    }

    // 4. Seed Active (2 days ago) vs Stale (21 days ago) reading progress for viewer
    sqlx::query(
        r#"
        INSERT INTO user_work_progress (user_id, work_id, last_read_chapter_sequence, chapter_progress_percent, work_progress_percent, reading_state, last_read_at)
        VALUES ($1, $2, 2, 50.0, 50.0, 'reading'::user_reading_state, NOW() - INTERVAL '2 days'),
               ($1, $3, 2, 30.0, 40.0, 'reading'::user_reading_state, NOW() - INTERVAL '21 days')
        "#,
    )
    .bind(viewer_id)
    .bind(w_active)
    .bind(w_stale)
    .execute(db)
    .await
    .expect("insert reading progress");

    // 5. Verify SameFandom + AgeGate (unverified guest -> NO explicit, NO crossover!)
    let guest_same = recommendation_service::get_similar_works(
        &state,
        w_src,
        RecommendationMode::SameFandom,
        None,
        false,
        10,
        false,
    )
    .await
    .expect("guest same fandom recs");

    let guest_ids: Vec<Uuid> = guest_same.items.iter().map(|i| i.work_id).collect();
    assert!(
        !guest_ids.contains(&w_explicit),
        "Explicit work must NEVER leak to unverified viewer"
    );
    assert!(
        !guest_ids.contains(&w_crossover),
        "Crossover work should stay out of pure SameFandom tab"
    );
    // Dark match must outrank cozy mismatch significantly due to pgvector + moods + stylometry
    let pos_match = guest_ids.iter().position(|id| *id == w_match).unwrap();
    let pos_mismatch = guest_ids.iter().position(|id| *id == w_mismatch).unwrap();
    assert!(
        pos_match < pos_mismatch,
        "Matched dark noir must rank above cozy tea shop"
    );
    assert!(
        !guest_same.items[pos_match].reasons.is_empty(),
        "Every recommendation must include explainable reasons"
    );

    // 6. Verify CrossoversOnly pivot returns the A+B crossover cleanly
    let xover_recs = recommendation_service::get_similar_works(
        &state,
        w_src,
        RecommendationMode::CrossoversOnly,
        None,
        false,
        10,
        false,
    )
    .await
    .expect("crossovers only");
    assert_eq!(xover_recs.items.len(), 1);
    assert_eq!(xover_recs.items[0].work_id, w_crossover);

    // 7. Verify Active vs. Stale Reading Split + Adult Access for verified viewer
    let viewer_same = recommendation_service::get_similar_works(
        &state,
        w_src,
        RecommendationMode::SameFandom,
        Some(viewer_id),
        true,
        10,
        false,
    )
    .await
    .expect("verified viewer recs");
    let viewer_ids: Vec<Uuid> = viewer_same.items.iter().map(|i| i.work_id).collect();
    assert!(
        viewer_ids.contains(&w_explicit),
        "Adult-verified viewer should see Explicit match"
    );
    assert!(
        !viewer_ids.contains(&w_active),
        "Recently active reading (<14d) must be excluded"
    );
    let stale_item = viewer_same
        .items
        .iter()
        .find(|i| i.work_id == w_stale)
        .expect("Stale paused read (>=14d) should surface with resume cue");
    assert_eq!(stale_item.stale_resume_chapter, Some(2));
    assert!(stale_item.stale_days_ago.unwrap_or(0) >= 20);

    // 8. Verify Dismissal excludes a work permanently for that user
    recommendation_service::dismiss_recommendation(&state, viewer_id, w_stale)
        .await
        .expect("dismiss stale");
    let after_dismiss = recommendation_service::get_similar_works(
        &state,
        w_src,
        RecommendationMode::SameFandom,
        Some(viewer_id),
        true,
        10,
        false,
    )
    .await
    .expect("recs after dismiss");
    assert!(!after_dismiss.items.iter().any(|i| i.work_id == w_stale));

    // 9. Verify Cryptographically Anonymous Unique Vibe Voting
    let vote1 = recommendation_service::submit_anonymous_vibe_vote(
        &state,
        w_src,
        viewer_id,
        SubmitVibeVoteRequest {
            moods: vec!["dark".to_string(), "tense".to_string()],
            pacing: Some("slow".to_string()),
            focus: Some("character".to_string()),
        },
    )
    .await
    .expect("first anonymous vibe vote");
    assert!(vote1.accepted && !vote1.already_voted);

    // Duplicate vote from same reader must be rejected cleanly without double-counting
    let vote2 = recommendation_service::submit_anonymous_vibe_vote(
        &state,
        w_src,
        viewer_id,
        SubmitVibeVoteRequest {
            moods: vec!["cozy".to_string()],
            pacing: None,
            focus: None,
        },
    )
    .await
    .expect("second duplicate vote");
    assert!(!vote2.accepted && vote2.already_voted);

    let dark_tally: i32 = sqlx::query_scalar(
        "SELECT vote_count FROM work_vibe_tallies WHERE work_id = $1 AND dimension = 'mood' AND vibe_key = 'dark'",
    )
    .bind(w_src)
    .fetch_one(db)
    .await
    .expect("dark tally");
    assert_eq!(dark_tally, 1);

    // Confirm receipt table schema has ONLY (work_id, voter_nullifier_hash) — zero PII/mood/timestamp
    let receipt_cols: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT column_name::text
        FROM information_schema.columns
        WHERE table_name = 'work_vibe_receipts'
        ORDER BY column_name
        "#,
    )
    .fetch_all(db)
    .await
    .expect("inspect receipt columns");
    assert_eq!(
        receipt_cols,
        vec!["voter_nullifier_hash".to_string(), "work_id".to_string()]
    );

    // 10. Verify Phase 3 Shadow PMI Gate (0.0 in shadow mode, shrinkage-scaled boost when forced/active)
    sqlx::query("UPDATE recommendation_engine_status SET pmi_gate_mode = 'shadow', is_statistically_ready = FALSE WHERE id = 1")
        .execute(db)
        .await
        .expect("ensure shadow mode");

    sqlx::query(
        r#"
        INSERT INTO work_co_reading_edges (source_work_id, target_work_id, co_readers, weighted_co_score, pmi_score, same_fandom)
        VALUES ($1, $2, 15, 25.0, 0.90, TRUE)
        ON CONFLICT (source_work_id, target_work_id) DO UPDATE SET co_readers = 15, pmi_score = 0.90
        "#,
    )
    .bind(w_src)
    .bind(w_mismatch)
    .execute(db)
    .await
    .expect("insert shadow pmi edge");

    let live_shadow = recommendation_service::get_similar_works(
        &state,
        w_src,
        RecommendationMode::SameFandom,
        None,
        false,
        10,
        false,
    )
    .await
    .expect("live under shadow mode");
    assert!(!live_shadow.pmi_active);
    let mismatch_live = live_shadow
        .items
        .iter()
        .find(|i| i.work_id == w_mismatch)
        .unwrap();
    assert_eq!(
        mismatch_live.pmi_contribution, 0.0,
        "Shadow mode must contribute 0.0 to live user scores"
    );

    let forced_shadow = recommendation_service::get_similar_works(
        &state,
        w_src,
        RecommendationMode::SameFandom,
        None,
        false,
        10,
        true,
    )
    .await
    .expect("forced shadow preview");
    assert!(forced_shadow.pmi_active);
    let mismatch_shadow = forced_shadow
        .items
        .iter()
        .find(|i| i.work_id == w_mismatch)
        .unwrap();
    assert!(
        mismatch_shadow.pmi_contribution > 0.15,
        "Forced shadow preview should apply Bayesian-shrunk PMI boost (got {})",
        mismatch_shadow.pmi_contribution
    );

    // Cleanup isolated test rows
    for wid in [
        w_src,
        w_match,
        w_mismatch,
        w_explicit,
        w_crossover,
        w_active,
        w_stale,
    ] {
        let _ = sqlx::query("DELETE FROM works WHERE id = $1")
            .bind(wid)
            .execute(db)
            .await;
    }
    let _ = sqlx::query("DELETE FROM fandoms WHERE id IN ($1, $2)")
        .bind(fandom_a)
        .bind(fandom_b)
        .execute(db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id IN ($1, $2)")
        .bind(author_id)
        .bind(viewer_id)
        .execute(db)
        .await;
}
