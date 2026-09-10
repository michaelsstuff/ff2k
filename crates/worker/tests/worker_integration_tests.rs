use deadpool_redis::{redis::AsyncCommands, Config as RedisConfig, Runtime};
use shared::config::AppConfig;
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use uuid::Uuid;
use worker::handlers::views::{handle_flush_views, REDIS_PENDING_VIEWS_KEY};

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
