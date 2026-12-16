use backend::{
    services::{
        search_service, tag_service,
        work_service::{self, ListWorksFilter, TagMatchMode},
    },
    state::AppState,
};
use deadpool_redis::{Config as RedisConfig, Runtime};
use shared::{
    config::AppConfig,
    models::{WorkSortOrder, WorkStatus},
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
                "Skipping search integration test; DB not available: {:?}",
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

#[tokio::test]
async fn test_postgres_search_engine_gin_arrays_relevance_trgm_and_explicit_scoped_tags() {
    let Some(state) = setup_test_state().await else {
        return;
    };
    let db = state.db();
    let suffix = &Uuid::new_v4().simple().to_string()[..8];

    // Seed isolated test entities
    let user_id = Uuid::new_v4();
    let username = format!("search_tester_{}", suffix);
    let email = format!("search_{}@example.com", suffix);
    sqlx::query(
        r#"
        INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified)
        VALUES ($1, $2, $3, 'author', '1995-01-01', TRUE)
        "#,
    )
    .bind(user_id)
    .bind(&username)
    .bind(&email)
    .execute(db)
    .await
    .expect("insert test user");

    let fandom_a_id = Uuid::new_v4();
    let fandom_b_id = Uuid::new_v4();
    let fandom_a_slug = format!("fandom-a-{}", suffix);
    let fandom_b_slug = format!("fandom-b-{}", suffix);
    sqlx::query("INSERT INTO fandoms (id, name, slug) VALUES ($1, $2, $3), ($4, $5, $6)")
        .bind(fandom_a_id)
        .bind(format!("Celestial Saga {}", suffix))
        .bind(&fandom_a_slug)
        .bind(fandom_b_id)
        .bind(format!("Clockwork Realm {}", suffix))
        .bind(&fandom_b_slug)
        .execute(db)
        .await
        .expect("insert fandoms");

    let tag_slow_id = Uuid::new_v4();
    let tag_angst_id = Uuid::new_v4();
    let tag_slow_slug = format!("slow-burn-{}", suffix);
    let tag_angst_slug = format!("angst-{}", suffix);
    sqlx::query(
        r#"
        INSERT INTO global_tags (id, tag_type, name, slug)
        VALUES ($1, 'flavor'::global_tag_type, $2, $3),
               ($4, 'flavor'::global_tag_type, $5, $6)
        "#,
    )
    .bind(tag_slow_id)
    .bind(format!("Slow Burn {}", suffix))
    .bind(&tag_slow_slug)
    .bind(tag_angst_id)
    .bind(format!("Angst {}", suffix))
    .bind(&tag_angst_slug)
    .execute(db)
    .await
    .expect("insert global tags");

    // Scoped tags: Character "Padmé Amidala" + Relationship "Anakin Skywalker / Padmé Amidala"
    // linked via relationship_characters to verify explicit-only matching (no implicit expansion).
    let char_padme_id = Uuid::new_v4();
    let char_padme_name = format!("Padmé Amidala {}", suffix);
    let rel_anidala_id = Uuid::new_v4();
    let rel_anidala_name = format!("Anakin Skywalker / Padmé Amidala {}", suffix);
    let rel_alias_norm = tag_service::normalize_tag_string(&format!("Ani/Padme {}", suffix));

    sqlx::query(
        r#"
        INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical)
        VALUES ($1, $2, 'character'::scoped_tag_type, $3, $4, TRUE),
               ($5, $2, 'relation'::scoped_tag_type, $6, $7, TRUE)
        "#,
    )
    .bind(char_padme_id)
    .bind(fandom_a_id)
    .bind(&char_padme_name)
    .bind(format!("padme-{}", suffix))
    .bind(rel_anidala_id)
    .bind(&rel_anidala_name)
    .bind(format!("anidala-{}", suffix))
    .execute(db)
    .await
    .expect("insert scoped tags");

    sqlx::query(
        "INSERT INTO relationship_characters (relationship_id, character_id, position) VALUES ($1, $2, 1)",
    )
    .bind(rel_anidala_id)
    .bind(char_padme_id)
    .execute(db)
    .await
    .expect("link relationship_characters");

    sqlx::query(
        "INSERT INTO tag_aliases (scoped_tag_id, alias_name, normalized_alias) VALUES ($1, $2, $3)",
    )
    .bind(rel_anidala_id)
    .bind(format!("Ani/Padme {}", suffix))
    .bind(&rel_alias_norm)
    .execute(db)
    .await
    .expect("insert alias");

    // Work 1: Title has "Dragon" (Weight A), Fandom A + B (crossover), Slow Burn + explicit Character Padmé
    let w1_id = Uuid::new_v4();
    sqlx::query(
        r#"
        INSERT INTO works (id, title, slug, summary, rating, language, word_count, chapter_count, status, completion_status)
        VALUES ($1, $2, $3, $4, 'general', 'en', 4200, 2, $5, 'complete')
        "#,
    )
    .bind(w1_id)
    .bind(format!("Dragons of Naboo {}", suffix))
    .bind(format!("dragons-of-naboo-{}", suffix))
    .bind("A quiet diplomatic journey through the lakes of Naboo.")
    .bind(WorkStatus::Published)
    .execute(db)
    .await
    .expect("insert w1");

    // Work 2: Summary mentions "dragon" (Weight C), Fandom A only, Slow Burn + Angst + Relationship Anidala ONLY (NOT explicit Character Padmé)
    let w2_id = Uuid::new_v4();
    sqlx::query(
        r#"
        INSERT INTO works (id, title, slug, summary, rating, language, word_count, chapter_count, status, completion_status)
        VALUES ($1, $2, $3, $4, 'teen', 'en', 12000, 4, $5, 'in_progress')
        "#,
    )
    .bind(w2_id)
    .bind(format!("Shadows on Coruscant {}", suffix))
    .bind(format!("shadows-on-coruscant-{}", suffix))
    .bind(format!("Rumors of an ancient dragon echo beneath the Senate in {}.", suffix))
    .bind(WorkStatus::Published)
    .execute(db)
    .await
    .expect("insert w2");

    sqlx::query("INSERT INTO work_authors (work_id, user_id, is_owner, status) VALUES ($1, $3, TRUE, 'accepted'), ($2, $3, TRUE, 'accepted')")
        .bind(w1_id)
        .bind(w2_id)
        .bind(user_id)
        .execute(db)
        .await
        .expect("link authors");

    sqlx::query(
        "INSERT INTO work_fandoms (work_id, fandom_id) VALUES ($1, $3), ($1, $4), ($2, $3)",
    )
    .bind(w1_id)
    .bind(w2_id)
    .bind(fandom_a_id)
    .bind(fandom_b_id)
    .execute(db)
    .await
    .expect("link fandoms");

    sqlx::query(
        "INSERT INTO work_global_tags (work_id, tag_id) VALUES ($1, $3), ($2, $3), ($2, $4)",
    )
    .bind(w1_id)
    .bind(w2_id)
    .bind(tag_slow_id)
    .bind(tag_angst_id)
    .execute(db)
    .await
    .expect("link global tags");

    sqlx::query("INSERT INTO work_scoped_tags (work_id, tag_id) VALUES ($1, $3), ($2, $4)")
        .bind(w1_id)
        .bind(w2_id)
        .bind(char_padme_id)
        .bind(rel_anidala_id)
        .execute(db)
        .await
        .expect("link scoped tags");

    // 1. Relevance ranking: searching "dragon" (stemmed) ranks w1 (Title Weight A) above w2 (Summary Weight C)
    let rel_res = search_service::search_works(
        &state,
        &ListWorksFilter {
            include_fandoms: vec![fandom_a_slug.clone()],
            query: Some("dragon".to_string()),
            sort: Some(WorkSortOrder::Relevance),
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .expect("relevance search");
    assert_eq!(rel_res.total, 2);
    assert_eq!(rel_res.works[0].id, w1_id);
    assert_eq!(rel_res.works[1].id, w2_id);

    // 2. Explicit-only character tag matching: searching "Padme Amidala <suffix>" (unaccented!)
    // MUST match w1 ONLY, NOT w2 (even though w2 has Anidala linked in relationship_characters)
    let explicit_char_res = search_service::search_works(
        &state,
        &ListWorksFilter {
            include_scoped_tags: vec![format!("Padme Amidala {}", suffix)],
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .expect("explicit char search");
    assert_eq!(explicit_char_res.total, 1);
    assert_eq!(explicit_char_res.works[0].id, w1_id);

    // 3. Alias resolution in search: "Ani/Padme <suffix>" resolves to rel_anidala_id -> matches w2
    let alias_res = search_service::search_works(
        &state,
        &ListWorksFilter {
            include_scoped_tags: vec![format!("Ani/Padme {}", suffix)],
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .expect("alias search");
    assert_eq!(alias_res.total, 1);
    assert_eq!(alias_res.works[0].id, w2_id);

    // 4. Crossover (Fandom Match ALL) + Global Exclude:
    let crossover_res = search_service::search_works(
        &state,
        &ListWorksFilter {
            include_fandoms: vec![fandom_a_slug.clone(), fandom_b_slug.clone()],
            fandom_mode: TagMatchMode::All,
            exclude_global_tags: vec![tag_angst_slug.clone()],
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .expect("crossover search");
    assert_eq!(crossover_res.total, 1);
    assert_eq!(crossover_res.works[0].id, w1_id);

    // 5. Short-circuit on nonexistent mandatory tag returns 0 cleanly
    let impossible_res = search_service::search_works(
        &state,
        &ListWorksFilter {
            include_global_tags: vec![tag_slow_slug.clone(), "nonexistent-tag-xyz".to_string()],
            global_tag_mode: TagMatchMode::All,
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .expect("short-circuit search");
    assert_eq!(impossible_res.total, 0);
    assert!(impossible_res.works.is_empty());

    // 6. Batch hydration preserves exact order and populates tags/authors
    let batch = work_service::fetch_works_full_metadata_batch(&state, rel_res.works)
        .await
        .expect("batch hydration");
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].id, w1_id);
    assert_eq!(batch[0].characters, vec![char_padme_name.clone()]);
    assert_eq!(batch[0].authors, vec![username.clone()]);
    assert_eq!(batch[1].id, w2_id);
    assert_eq!(batch[1].relationships, vec![rel_anidala_name.clone()]);

    // 7. Accent- & typo-tolerant tag autocomplete via pg_trgm + unaccent
    let suggestions = tag_service::search_tags(
        &state,
        &format!("Padme Amidla {}", suffix), // missing 'a' in Amidala + no accent
        Some("character"),
        std::slice::from_ref(&fandom_a_slug),
        5,
    )
    .await
    .expect("trgm tag autocomplete");
    assert!(
        suggestions.iter().any(|s| s.label == char_padme_name),
        "Expected typo/unaccented query to match '{}', got {:?}",
        char_padme_name,
        suggestions
    );

    // Cleanup test rows
    let _ = sqlx::query("DELETE FROM works WHERE id IN ($1, $2)")
        .bind(w1_id)
        .bind(w2_id)
        .execute(db)
        .await;
    let _ = sqlx::query("DELETE FROM scoped_tags WHERE id IN ($1, $2)")
        .bind(char_padme_id)
        .bind(rel_anidala_id)
        .execute(db)
        .await;
    let _ = sqlx::query("DELETE FROM global_tags WHERE id IN ($1, $2)")
        .bind(tag_slow_id)
        .bind(tag_angst_id)
        .execute(db)
        .await;
    let _ = sqlx::query("DELETE FROM fandoms WHERE id IN ($1, $2)")
        .bind(fandom_a_id)
        .bind(fandom_b_id)
        .execute(db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(db)
        .await;
}
