use deadpool_redis::{redis::AsyncCommands, Config as RedisConfig, Runtime};
use shared::config::AppConfig;
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use uuid::Uuid;
use worker::handlers::{
    flush_recovery::{FLUSH_KEY_TTL_SECS, ORPHAN_MAX_TTL_SECS},
    likes::{
        handle_flush_likes, REDIS_FLUSHING_LIKES_HASH_PREFIX, REDIS_FLUSHING_LIKES_SET_PREFIX,
        REDIS_PENDING_AUTH_LIKES_KEY, REDIS_PENDING_LIKES_KEY,
    },
    views::{handle_flush_views, REDIS_FLUSHING_VIEWS_PREFIX, REDIS_PENDING_VIEWS_KEY},
};

static FLUSH_TEST_MUTEX: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn get_test_pool(config: &AppConfig) -> Option<sqlx::PgPool> {
    let db = match PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(2))
        .connect(&config.database_url)
        .await
    {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!("Skipping integration test; DB not available: {:?}", e);
            return None;
        }
    };

    if let Err(e) = sqlx::migrate!("../../migrations").run(&db).await {
        eprintln!("Migration error: {:?}", e);
    }
    Some(db)
}

#[tokio::test]
async fn test_postgres_batch_flush_and_bayesian_score_unnest() {
    let _guard = FLUSH_TEST_MUTEX.lock().await;
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };
    let pool = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };
    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis_pool = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Skipping Redis-dependent flush test: {:?}", e);
            return;
        }
    };

    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Skipping Redis-dependent flush test: {:?}", e);
            return;
        }
    };

    // 1. Seed site scoring constants (confidence_c = 10.0, global_ratio_r = 0.2)
    let c = 10.0f64;
    let r = 0.2f64;
    sqlx::query(
        r#"
        INSERT INTO site_scoring_constants (id, confidence_c, global_ratio_r)
        VALUES (1, $1, $2)
        ON CONFLICT (id) DO UPDATE SET confidence_c = EXCLUDED.confidence_c, global_ratio_r = EXCLUDED.global_ratio_r
        "#,
    )
    .bind(c)
    .bind(r)
    .execute(&pool)
    .await
    .expect("Failed to seed site scoring constants");

    // 2. Seed a published test work in PostgreSQL
    let work_id = Uuid::new_v4();
    let slug = format!("worker-work-{}", &work_id.simple().to_string()[..8]);
    let initial_likes = 8;
    let initial_views = 12;
    sqlx::query(
        r#"
        INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, bayesian_score, status)
        VALUES ($1, 'Worker Batch Test', $2, 'Testing UNNEST batch views update', 'general'::content_rating, 'en', $3, $4, 0.0, 'published'::work_status)
        "#,
    )
    .bind(work_id)
    .bind(&slug)
    .bind(initial_likes)
    .bind(initial_views)
    .execute(&pool)
    .await
    .expect("Failed to seed work");

    // 3. Mock pending views buffer in Redis
    let delta_views = 18;
    let _: () = deadpool_redis::redis::cmd("HSET")
        .arg(REDIS_PENDING_VIEWS_KEY)
        .arg(work_id.to_string())
        .arg(delta_views)
        .query_async(&mut conn)
        .await
        .expect("Failed to mock pending views in Redis");

    // Verify key was set in Redis
    let pending_in_redis: Option<i32> = conn
        .hget(REDIS_PENDING_VIEWS_KEY, work_id.to_string())
        .await
        .unwrap();
    assert_eq!(pending_in_redis, Some(delta_views));

    // 4. Execute handle_flush_views
    let rows_affected = handle_flush_views(&pool, &redis_pool)
        .await
        .expect("handle_flush_views execution failed");

    assert!(rows_affected >= 1, "Expected at least 1 work to be updated");

    // 5. Verify Postgres batch update with UNNEST ran successfully:
    // views_count should be initial_views (12) + delta_views (18) = 30
    // bayesian_score calculation:
    // (likes + (C * R)) / ((views + delta) + C)
    // (8 + (10.0 * 0.2)) / (30 + 10.0) = (8 + 2.0) / 40.0 = 10.0 / 40.0 = 0.25
    let (final_views, final_bayes): (i32, f64) =
        sqlx::query_as("SELECT views_count, bayesian_score FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_one(&pool)
            .await
            .expect("Failed to fetch updated work");

    assert_eq!(final_views, 30, "views_count should equal 12 + 18 = 30");
    let expected_bayes = (8.0 + (c * r)) / (30.0 + c); // 0.25
    assert!(
        (final_bayes - expected_bayes).abs() < 1e-5,
        "bayesian_score should be recalculated to {}, got {}",
        expected_bayes,
        final_bayes
    );

    // 6. Test direct raw UNNEST($1::uuid[], $2::int[]) query for multiple works in batch
    let work_id_2 = Uuid::new_v4();
    let slug_2 = format!("worker-work2-{}", &work_id_2.simple().to_string()[..8]);
    sqlx::query(
        r#"
        INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, bayesian_score, status)
        VALUES ($1, 'Worker Batch Test 2', $2, 'Second test work', 'teen'::content_rating, 'en', 20, 80, 0.0, 'published'::work_status)
        "#,
    )
    .bind(work_id_2)
    .bind(&slug_2)
    .execute(&pool)
    .await
    .expect("Failed to seed second work");

    let batch_ids = vec![work_id, work_id_2];
    let batch_deltas = vec![10, 20];

    let batch_rows = sqlx::query(
        r#"
        UPDATE works w
        SET views_count = w.views_count + b.delta_views,
            bayesian_score = (
                (w.likes_count::float8 + ($3::float8 * $4::float8)) /
                ((w.views_count + b.delta_views)::float8 + $3::float8)
            )
        FROM unnest($1::uuid[], $2::int[]) AS b(work_id, delta_views)
        WHERE w.id = b.work_id
        "#,
    )
    .bind(&batch_ids)
    .bind(&batch_deltas)
    .bind(c)
    .bind(r)
    .execute(&pool)
    .await
    .expect("Batch UNNEST query failed")
    .rows_affected();

    assert_eq!(
        batch_rows, 2,
        "Both works should be updated by UNNEST query"
    );

    let (views_2, bayes_2): (i32, f64) =
        sqlx::query_as("SELECT views_count, bayesian_score FROM works WHERE id = $1")
            .bind(work_id_2)
            .fetch_one(&pool)
            .await
            .unwrap();

    assert_eq!(views_2, 100); // 80 + 20
    let expected_bayes_2 = (20.0 + (c * r)) / (100.0 + c); // 22.0 / 110.0 = 0.2
    assert!((bayes_2 - expected_bayes_2).abs() < 1e-5);
}

#[tokio::test]
async fn test_postgres_batch_flush_likes_and_work_likes_unnest() {
    let _guard = FLUSH_TEST_MUTEX.lock().await;
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };
    let pool = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };
    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis_pool = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Skipping Redis-dependent flush test: {:?}", e);
            return;
        }
    };

    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Skipping Redis-dependent flush test: {:?}", e);
            return;
        }
    };

    // 1. Seed site scoring constants
    let c = 10.0f64;
    let r = 0.2f64;
    sqlx::query(
        r#"
        INSERT INTO site_scoring_constants (id, confidence_c, global_ratio_r)
        VALUES (1, $1, $2)
        ON CONFLICT (id) DO UPDATE SET confidence_c = EXCLUDED.confidence_c, global_ratio_r = EXCLUDED.global_ratio_r
        "#,
    )
    .bind(c)
    .bind(r)
    .execute(&pool)
    .await
    .expect("Failed to seed site scoring constants");

    // 2. Seed a test work and user in PostgreSQL
    let work_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let slug = format!("worker-like-work-{}", &work_id.simple().to_string()[..8]);
    let username = format!("liker_{}", &user_id.simple().to_string()[..8]);
    let email = format!("liker_{}@example.com", &user_id.simple().to_string()[..8]);

    sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code) VALUES ($1, $2, $3, 'reader'::user_role, '1990-01-01', true, 'US')",
    )
    .bind(user_id)
    .bind(&username)
    .bind(&email)
    .execute(&pool)
    .await
    .expect("Failed to seed user");

    let initial_likes = 5;
    let initial_views = 20;
    sqlx::query(
        r#"
        INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, bayesian_score, status)
        VALUES ($1, 'Worker Likes Batch Test', $2, 'Testing likes flush', 'general'::content_rating, 'en', $3, $4, 0.0, 'published'::work_status)
        "#,
    )
    .bind(work_id)
    .bind(&slug)
    .bind(initial_likes)
    .bind(initial_views)
    .execute(&pool)
    .await
    .expect("Failed to seed work");

    // 3. Mock pending likes hash and auth pending set in Redis
    let delta_likes = 3;
    let _: () = deadpool_redis::redis::cmd("HSET")
        .arg(REDIS_PENDING_LIKES_KEY)
        .arg(work_id.to_string())
        .arg(delta_likes)
        .query_async(&mut conn)
        .await
        .expect("Failed to mock pending likes in Redis");

    let auth_pair = format!("{}:{}", work_id, user_id);
    let _: () = deadpool_redis::redis::cmd("SADD")
        .arg(REDIS_PENDING_AUTH_LIKES_KEY)
        .arg(&auth_pair)
        .query_async(&mut conn)
        .await
        .expect("Failed to mock auth like in Redis");

    // 4. Trigger flush handler
    let flushed_count = handle_flush_likes(&pool, &redis_pool)
        .await
        .expect("handle_flush_likes execution failed");
    assert_eq!(flushed_count, 1, "Should update 1 work in DB");

    // 5. Verify database state
    let (db_likes, db_bayes): (i32, f64) =
        sqlx::query_as("SELECT likes_count, bayesian_score FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_one(&pool)
            .await
            .unwrap();

    assert_eq!(db_likes, 8); // 5 + 3
    let expected_bayes = (8.0 + (c * r)) / (20.0 + c); // (8.0 + 2.0) / 30.0 = 10 / 30 = 0.3333333
    assert!((db_bayes - expected_bayes).abs() < 1e-5);

    let has_work_like: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM work_likes WHERE work_id = $1 AND user_id = $2)",
    )
    .bind(work_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        has_work_like,
        "User like must be recorded in work_likes table"
    );

    // 6. Verify Redis pending keys are cleared
    let pending_exists: bool = conn.exists(REDIS_PENDING_LIKES_KEY).await.unwrap_or(false);
    let auth_exists: bool = conn
        .exists(REDIS_PENDING_AUTH_LIKES_KEY)
        .await
        .unwrap_or(false);
    assert!(!pending_exists, "Pending likes key must be cleaned up");
    assert!(!auth_exists, "Pending auth likes key must be cleaned up");

    // Cleanup
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&pool)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&pool)
        .await;
}

#[tokio::test]
async fn test_worker_helpdesk_ticket_creation_populates_external_ticket_id() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };
    let pool = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let reporter_id = Uuid::new_v4();
    let target_work_id = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code) VALUES ($1, $2, $3, 'reader'::user_role, '1994-04-04', true, 'US')",
    )
    .bind(reporter_id)
    .bind(format!("hd_rep_{}", &reporter_id.simple().to_string()[..8]))
    .bind(format!("hd_rep_{}@example.com", &reporter_id.simple().to_string()[..8]))
    .execute(&pool)
    .await
    .unwrap();

    let report_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO user_reports (reporter_id, target_type, target_entity_id, category, details, content_snapshot, status)
        VALUES ($1, 'work', $2, 'harassment', 'Targeted harassment in author notes', '=== WORK SNAPSHOT ===\nTitle: Bad Work', 'open')
        RETURNING id
        "#,
    )
    .bind(reporter_id)
    .bind(target_work_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let ticket_id =
        worker::handlers::helpdesk::handle_create_helpdesk_ticket(&pool, None, &config, report_id)
            .await
            .expect("handle_create_helpdesk_ticket failed");

    assert!(!ticket_id.is_empty());

    let stored_ticket_id: Option<String> =
        sqlx::query_scalar("SELECT external_ticket_id FROM user_reports WHERE id = $1")
            .bind(report_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored_ticket_id.as_deref(), Some(ticket_id.as_str()));

    let _ = sqlx::query("DELETE FROM user_reports WHERE id = $1")
        .bind(report_id)
        .execute(&pool)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(reporter_id)
        .execute(&pool)
        .await;
}

#[tokio::test]
async fn test_worker_helpdesk_plagiarism_analysis_and_reporter_abuse_summary() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };
    let pool = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let reporter_id = Uuid::new_v4();
    let original_work_id = Uuid::new_v4();
    let copied_work_id = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code) VALUES ($1, $2, $3, 'reader'::user_role, '1994-04-04', true, 'US')",
    )
    .bind(reporter_id)
    .bind(format!("plag_rep_{}", &reporter_id.simple().to_string()[..8]))
    .bind(format!("plag_rep_{}@example.com", &reporter_id.simple().to_string()[..8]))
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, status) VALUES ($1, 'Original Nebula', $2, 'Original summary', 'general'::content_rating, 'en', 'published'::work_status)",
    )
    .bind(original_work_id)
    .bind(format!("orig-neb-{}", &original_work_id.simple().to_string()[..8]))
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, status) VALUES ($1, 'Copied Nebula', $2, 'Copied summary', 'general'::content_rating, 'en', 'published'::work_status)",
    )
    .bind(copied_work_id)
    .bind(format!("copy-neb-{}", &copied_work_id.simple().to_string()[..8]))
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO plagiarism_matches (work_id, matched_work_id, similarity_score, status) VALUES ($1, $2, 0.875, 'pending_review')",
    )
    .bind(copied_work_id)
    .bind(original_work_id)
    .execute(&pool)
    .await
    .unwrap();

    // Seed 6 dismissed reports for the reporter so they are flagged as AbuseSuspect
    for _ in 0..6 {
        sqlx::query(
            "INSERT INTO user_reports (reporter_id, target_type, target_entity_id, category, content_snapshot, status) VALUES ($1, 'work', $2, 'spam', 'Old false claim', 'dismissed')",
        )
        .bind(reporter_id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();
    }

    let report = sqlx::query_as::<_, shared::models::UserReport>(
        r#"
        INSERT INTO user_reports (
            reporter_id, target_type, target_entity_id, category, details,
            plagiarism_source_work_id, plagiarism_source_url, content_snapshot, status
        )
        VALUES ($1, 'work', $2, 'plagiarism', 'Copied from Original Nebula', $3, 'http://localhost:8080/works/orig-neb', '=== WORK SNAPSHOT ===\nReported URL: http://localhost:8080/works/copy-neb\nTitle: Copied Nebula', 'open')
        RETURNING id, reporter_id, target_type, target_entity_id, category, details,
                  plagiarism_source_work_id, plagiarism_source_url,
                  content_snapshot, status, external_ticket_id, resolved_at, created_at, updated_at
        "#,
    )
    .bind(reporter_id)
    .bind(copied_work_id)
    .bind(original_work_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let analysis = worker::handlers::helpdesk::resolve_plagiarism_analysis(&pool, None, &report)
        .await
        .expect("resolve_plagiarism_analysis failed")
        .expect("Expected Some(PlagiarismAnalysisSummary)");

    assert_eq!(analysis.target_work_id, copied_work_id);
    assert!((analysis.max_similarity_score - 0.875).abs() < 1e-4);
    assert_eq!(analysis.classification, "pending_review");
    assert_eq!(analysis.matches.len(), 1);
    assert_eq!(analysis.matches[0].matched_work_id, original_work_id);
    assert_eq!(analysis.matches[0].matched_work_title, "Original Nebula");

    let summary =
        shared::services::moderation_service::get_reporter_history_summary(&pool, reporter_id)
            .await
            .expect("get_reporter_history_summary failed");
    assert_eq!(summary.total_reports, 7);
    assert_eq!(summary.dismissed_reports, 6);
    assert_eq!(summary.open_reports, 1);
    assert_eq!(
        summary.risk_level,
        shared::models::ReporterRiskLevel::AbuseSuspect
    );

    let body =
        worker::handlers::helpdesk::format_helpdesk_ticket_body(&report, &summary, Some(&analysis));
    assert!(body.contains("Max Similarity Score: 87.50% (pending_review)"));
    assert!(body.contains("\"Original Nebula\""));
    assert!(body.contains("[ABUSE SUSPECT]"));
    assert!(body.contains("Submission Count: Ticket #7 from this user"));

    let _ = sqlx::query("DELETE FROM user_reports WHERE reporter_id = $1")
        .bind(reporter_id)
        .execute(&pool)
        .await;
    let _ = sqlx::query("DELETE FROM works WHERE id = ANY($1)")
        .bind(vec![original_work_id, copied_work_id])
        .execute(&pool)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(reporter_id)
        .execute(&pool)
        .await;
}

#[tokio::test]
async fn test_likes_flush_recovers_orphans_handles_deleted_fk_and_zero_denominator() {
    let _guard = FLUSH_TEST_MUTEX.lock().await;
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };
    let pool = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };
    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis_pool = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(p) => p,
        Err(_) => return,
    };
    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(_) => return,
    };

    // Seed confidence_c = 0.0 to exercise divide-by-zero protection with views_count = 0
    sqlx::query(
        r#"
        INSERT INTO site_scoring_constants (id, confidence_c, global_ratio_r)
        VALUES (1, 0.0, 0.25)
        ON CONFLICT (id) DO UPDATE SET confidence_c = 0.0, global_ratio_r = 0.25
        "#,
    )
    .execute(&pool)
    .await
    .expect("Failed to seed zero-confidence scoring constants");

    let work_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let deleted_work_id = Uuid::new_v4();
    let deleted_user_id = Uuid::new_v4();
    let slug = format!("orphan-like-work-{}", &work_id.simple().to_string()[..8]);
    let username = format!("orphan_liker_{}", &user_id.simple().to_string()[..8]);
    let email = format!(
        "orphan_liker_{}@example.com",
        &user_id.simple().to_string()[..8]
    );

    sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code) VALUES ($1, $2, $3, 'reader'::user_role, '1990-01-01', true, 'US')",
    )
    .bind(user_id)
    .bind(&username)
    .bind(&email)
    .execute(&pool)
    .await
    .expect("Failed to seed user");

    sqlx::query(
        r#"
        INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, bayesian_score, status)
        VALUES ($1, 'Orphan Likes Test', $2, 'Testing orphan recovery and zero denom', 'general'::content_rating, 'en', 0, 0, 0.5, 'published'::work_status)
        "#,
    )
    .bind(work_id)
    .bind(&slug)
    .execute(&pool)
    .await
    .expect("Failed to seed work");

    // 1. Seed an orphaned flushing hash & set (TTL <= ORPHAN_MAX_TTL_SECS)
    let orphan_hash_key = format!("{}{}", REDIS_FLUSHING_LIKES_HASH_PREFIX, Uuid::new_v4());
    let orphan_set_key = format!("{}{}", REDIS_FLUSHING_LIKES_SET_PREFIX, Uuid::new_v4());
    let _: () = deadpool_redis::redis::cmd("HSET")
        .arg(&orphan_hash_key)
        .arg(work_id.to_string())
        .arg(4)
        .query_async(&mut conn)
        .await
        .unwrap();
    let _: () = conn
        .expire(&orphan_hash_key, ORPHAN_MAX_TTL_SECS - 10)
        .await
        .unwrap();

    let valid_pair = format!("{}:{}", work_id, user_id);
    let stale_fk_pair = format!("{}:{}", deleted_work_id, deleted_user_id);
    let _: () = deadpool_redis::redis::cmd("SADD")
        .arg(&orphan_set_key)
        .arg(&valid_pair)
        .arg(&stale_fk_pair)
        .query_async(&mut conn)
        .await
        .unwrap();
    let _: () = conn
        .expire(&orphan_set_key, ORPHAN_MAX_TTL_SECS - 10)
        .await
        .unwrap();

    // 2. Seed an active in-flight flushing hash (TTL near FLUSH_KEY_TTL_SECS) that must NOT be stolen
    let active_hash_key = format!("{}{}", REDIS_FLUSHING_LIKES_HASH_PREFIX, Uuid::new_v4());
    let _: () = deadpool_redis::redis::cmd("HSET")
        .arg(&active_hash_key)
        .arg(work_id.to_string())
        .arg(100)
        .query_async(&mut conn)
        .await
        .unwrap();
    let _: () = conn
        .expire(&active_hash_key, FLUSH_KEY_TTL_SECS)
        .await
        .unwrap();

    // 3. Flush should recover the orphan keys, skip the active key, survive the deleted FK pair,
    //    and compute bayesian_score = 0.0 without dividing by zero.
    let updated = handle_flush_likes(&pool, &redis_pool)
        .await
        .expect("handle_flush_likes should succeed");
    assert_eq!(updated, 1);

    let (db_likes, db_bayes): (i32, f64) =
        sqlx::query_as("SELECT likes_count, bayesian_score FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        db_likes, 4,
        "Only orphaned delta (4) should be flushed, not active key (100)"
    );
    assert!(
        (db_bayes - 0.0).abs() < 1e-6,
        "Zero denominator should yield 0.0 bayesian_score, got {}",
        db_bayes
    );

    let has_valid_like: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM work_likes WHERE work_id = $1 AND user_id = $2)",
    )
    .bind(work_id)
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        has_valid_like,
        "Valid (work_id, user_id) pair must still be inserted"
    );

    let orphan_hash_exists: bool = conn.exists(&orphan_hash_key).await.unwrap();
    let orphan_set_exists: bool = conn.exists(&orphan_set_key).await.unwrap();
    let active_hash_exists: bool = conn.exists(&active_hash_key).await.unwrap();
    assert!(!orphan_hash_exists, "Recovered orphan hash must be deleted");
    assert!(!orphan_set_exists, "Recovered orphan set must be deleted");
    assert!(
        active_hash_exists,
        "Fresh in-flight flushing key must not be stolen"
    );

    // Cleanup
    let _: () = conn.del(&active_hash_key).await.unwrap_or(());
    let _ = sqlx::query(
        "UPDATE site_scoring_constants SET confidence_c = 50.0, global_ratio_r = 0.0 WHERE id = 1",
    )
    .execute(&pool)
    .await;
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&pool)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&pool)
        .await;
}

#[tokio::test]
async fn test_likes_and_views_flush_remerge_pending_keys_on_db_error() {
    let _guard = FLUSH_TEST_MUTEX.lock().await;
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };
    let pool = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };
    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis_pool = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(p) => p,
        Err(_) => return,
    };
    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(_) => return,
    };

    // Close the pool so all Postgres queries fail deterministically
    pool.close().await;

    let work_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let auth_pair = format!("{}:{}", work_id, user_id);

    // Seed pending likes + auth set + pending views
    let _: () = deadpool_redis::redis::cmd("HSET")
        .arg(REDIS_PENDING_LIKES_KEY)
        .arg(work_id.to_string())
        .arg(7)
        .query_async(&mut conn)
        .await
        .unwrap();
    let _: () = deadpool_redis::redis::cmd("SADD")
        .arg(REDIS_PENDING_AUTH_LIKES_KEY)
        .arg(&auth_pair)
        .query_async(&mut conn)
        .await
        .unwrap();
    let _: () = deadpool_redis::redis::cmd("HSET")
        .arg(REDIS_PENDING_VIEWS_KEY)
        .arg(work_id.to_string())
        .arg(11)
        .query_async(&mut conn)
        .await
        .unwrap();

    // Both flushes must return Err and re-merge all pending data back into Redis
    assert!(
        handle_flush_likes(&pool, &redis_pool).await.is_err(),
        "handle_flush_likes must propagate DB error"
    );
    assert!(
        handle_flush_views(&pool, &redis_pool).await.is_err(),
        "handle_flush_views must propagate DB error"
    );

    let preserved_likes: Option<i32> = conn
        .hget(REDIS_PENDING_LIKES_KEY, work_id.to_string())
        .await
        .unwrap();
    let preserved_auth: bool = conn
        .sismember(REDIS_PENDING_AUTH_LIKES_KEY, &auth_pair)
        .await
        .unwrap();
    let preserved_views: Option<i32> = conn
        .hget(REDIS_PENDING_VIEWS_KEY, work_id.to_string())
        .await
        .unwrap();

    assert_eq!(
        preserved_likes,
        Some(7),
        "Pending likes count must be re-merged on DB error"
    );
    assert!(
        preserved_auth,
        "Pending auth like pair must be re-merged on DB error"
    );
    assert_eq!(
        preserved_views,
        Some(11),
        "Pending views count must be re-merged on DB error"
    );

    // Also verify orphaned views flushing key recovery
    let orphan_views_key = format!("{}{}", REDIS_FLUSHING_VIEWS_PREFIX, Uuid::new_v4());
    let _: () = deadpool_redis::redis::cmd("HSET")
        .arg(&orphan_views_key)
        .arg(work_id.to_string())
        .arg(5)
        .query_async(&mut conn)
        .await
        .unwrap();
    let _: () = conn
        .expire(&orphan_views_key, ORPHAN_MAX_TTL_SECS - 10)
        .await
        .unwrap();

    assert!(handle_flush_views(&pool, &redis_pool).await.is_err());
    let merged_views: Option<i32> = conn
        .hget(REDIS_PENDING_VIEWS_KEY, work_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        merged_views,
        Some(16),
        "Orphaned views delta (5) should merge with existing pending views (11) = 16"
    );

    // Cleanup test Redis entries
    let _: () = conn
        .hdel(REDIS_PENDING_LIKES_KEY, work_id.to_string())
        .await
        .unwrap_or(());
    let _: () = conn
        .srem(REDIS_PENDING_AUTH_LIKES_KEY, &auth_pair)
        .await
        .unwrap_or(());
    let _: () = conn
        .hdel(REDIS_PENDING_VIEWS_KEY, work_id.to_string())
        .await
        .unwrap_or(());
}
