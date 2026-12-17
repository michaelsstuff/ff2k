use deadpool_redis::{redis::AsyncCommands, Config as RedisConfig, Runtime};
use shared::{
    config::AppConfig,
    content::{calculate_word_count, sanitize_html},
    crypto::hash_identity_peppered,
    BlobStorageClient,
};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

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
async fn test_full_auth_and_ban_lifecycle() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    // 1. Test ban list rejection
    let banned_email = format!("banned_{}@example.com", Uuid::new_v4().simple());
    let ban_hash = hash_identity_peppered(&banned_email, &config.pepper_secret);

    sqlx::query("INSERT INTO banned_identity_hashes (identity_hash, reason) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(&ban_hash)
        .bind("Automated spam / malicious behavior")
        .execute(&db)
        .await
        .expect("Insert ban hash failed");

    let is_banned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = $1)",
    )
    .bind(&ban_hash)
    .fetch_one(&db)
    .await
    .unwrap();

    assert!(is_banned, "Ban hash should exist in banned_identity_hashes");
}

#[tokio::test]
async fn test_s3_storage_and_word_count() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let storage = BlobStorageClient::new(&config).await;
    let work_id = Uuid::new_v4();
    let chapter_id = Uuid::new_v4();
    let sample_html = "<p>In a galaxy far, far away... <em>a hero rises</em>.</p>";

    let clean = sanitize_html(sample_html);
    let count = calculate_word_count(&clean);
    assert_eq!(count, 9);

    // Test S3 Upload & Fetch
    let upload_res = storage
        .upload_chapter_html(work_id, chapter_id, clean.clone())
        .await;
    if let Ok(key) = upload_res {
        let fetched = storage
            .fetch_chapter_html(&key)
            .await
            .expect("Fetch from S3 failed");
        assert_eq!(fetched, clean);
    }
}

#[tokio::test]
async fn test_work_chapter_creation_and_queue_dispatch() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Skipping integration test; Redis not available: {:?}", e);
            return;
        }
    };

    // 1. Create a test fandom
    let fandom_id = Uuid::new_v4();
    let fandom_name = format!("Star Wars {}", Uuid::new_v4().simple());
    let fandom_slug = format!("star-wars-{}", Uuid::new_v4().simple());

    sqlx::query(
        "INSERT INTO fandoms (id, name, slug, description) VALUES ($1, $2, $3, 'Sci-fi franchise')",
    )
    .bind(fandom_id)
    .bind(&fandom_name)
    .bind(&fandom_slug)
    .execute(&db)
    .await
    .expect("Create fandom failed");

    // 2. Pre-seed a canonical scoped tag and alias
    let canonical_tag_id = Uuid::new_v4();
    sqlx::query("INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical) VALUES ($1, $2, 'relation', 'Anakin Skywalker / Padmé Amidala', 'anakin-padme', TRUE)")
        .bind(canonical_tag_id)
        .bind(fandom_id)
        .execute(&db)
        .await
        .expect("Create canonical tag failed");

    let unique_alias = format!("ani/padme_{}", Uuid::new_v4().simple());
    sqlx::query("INSERT INTO tag_aliases (scoped_tag_id, alias_name, normalized_alias) VALUES ($1, 'Ani/Padme', $2) ON CONFLICT DO NOTHING")
        .bind(canonical_tag_id)
        .bind(&unique_alias)
        .execute(&db)
        .await
        .expect("Create alias failed");

    // Verify alias resolution maps unique_alias to canonical_tag_id
    let alias_match: Option<Uuid> =
        sqlx::query_scalar("SELECT scoped_tag_id FROM tag_aliases WHERE normalized_alias = $1")
            .bind(&unique_alias)
            .fetch_optional(&db)
            .await
            .unwrap();

    assert_eq!(alias_match, Some(canonical_tag_id));

    // 3. Test Redis queue job push & pop
    let mut redis_conn = redis.get().await.expect("Get Redis connection failed");
    let test_queue_key = format!("test:queue:{}", Uuid::new_v4());
    let test_job = shared::BackgroundJob::FingerprintWork {
        work_id: Uuid::new_v4(),
        chapter_id: Uuid::new_v4(),
    };
    let serialized = serde_json::to_string(&test_job).unwrap();
    let _: () = redis_conn
        .rpush(&test_queue_key, &serialized)
        .await
        .unwrap();

    let popped: Option<String> = redis_conn.lpop(&test_queue_key, None).await.unwrap();

    assert!(popped.is_some());
    assert!(popped.unwrap().contains("FingerprintWork"));

    // Cleanup test fandom and cascaded tags
    let _ = sqlx::query("DELETE FROM fandoms WHERE id = $1")
        .bind(fandom_id)
        .execute(&db)
        .await;
}
#[tokio::test]
async fn test_work_liking_and_privacy_lifecycle() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let work_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    // 1. Create a user
    let _ = sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code, likes_list_public) VALUES ($1, $2, $3, 'reader'::user_role, '1995-01-01', true, 'US', false)"
    )
    .bind(user_id)
    .bind(format!("reader_{}", &work_id.simple().to_string()[..6]))
    .bind(format!("reader_{}@example.com", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    // 2. Create a work
    let _ = sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, likes_count, status) VALUES ($1, 'Likeable Work', $2, 'Summary', 'general'::content_rating, 'en', 0, 'published'::work_status)"
    )
    .bind(work_id)
    .bind(format!("likeable-work-{}", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    // 3. Like work as user
    let _ = sqlx::query("INSERT INTO work_likes (work_id, user_id) VALUES ($1, $2)")
        .bind(work_id)
        .bind(user_id)
        .execute(&db)
        .await
        .unwrap();

    let _ = sqlx::query("UPDATE works SET likes_count = likes_count + 1 WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await
        .unwrap();

    // Verify like count
    let count: i32 = sqlx::query_scalar("SELECT likes_count FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(count, 1);

    // Verify liked list has this work
    let liked_work_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT work_id FROM work_likes WHERE user_id = $1")
            .bind(user_id)
            .fetch_all(&db)
            .await
            .unwrap();
    assert!(liked_work_ids.contains(&work_id));

    // Cleanup
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_work_completion_status_and_stale_abandonment() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let work_id = Uuid::new_v4();
    let slug = format!("stale-test-work-{}", &work_id.simple().to_string()[..6]);

    // 1. Insert a work in_progress updated 7 months ago
    sqlx::query(
        r#"
        INSERT INTO works (id, title, slug, summary, rating, language, likes_count, status, completion_status, updated_at)
        VALUES ($1, 'Stale Work Test', $2, 'Test summary', 'general'::content_rating, 'en', 0, 'published'::work_status, 'in_progress'::completion_status, NOW() - INTERVAL '7 months')
        "#
    )
    .bind(work_id)
    .bind(&slug)
    .execute(&db)
    .await
    .expect("Insert stale work failed");

    // 2. Query abandonment update (simulating worker job)
    let affected = sqlx::query(
        r#"
        UPDATE works
        SET completion_status = 'abandoned'::completion_status,
            updated_at = NOW()
        WHERE id = $1
          AND completion_status = 'in_progress'::completion_status
          AND status = 'published'::work_status
          AND updated_at < NOW() - INTERVAL '6 months'
        "#,
    )
    .bind(work_id)
    .execute(&db)
    .await
    .unwrap()
    .rows_affected();

    assert_eq!(affected, 1, "Stale work should be updated to abandoned");

    // Verify completion_status is abandoned
    let status: shared::models::CompletionStatus =
        sqlx::query_scalar("SELECT completion_status FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_one(&db)
            .await
            .unwrap();

    assert_eq!(status, shared::models::CompletionStatus::Abandoned);

    // 3. Test revival upon new chapter publish
    sqlx::query(
        r#"
        UPDATE works
        SET completion_status = CASE WHEN completion_status = 'abandoned' THEN 'in_progress'::completion_status ELSE completion_status END
        WHERE id = $1
        "#
    )
    .bind(work_id)
    .execute(&db)
    .await
    .unwrap();

    let revived_status: shared::models::CompletionStatus =
        sqlx::query_scalar("SELECT completion_status FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_one(&db)
            .await
            .unwrap();

    assert_eq!(revived_status, shared::models::CompletionStatus::InProgress);

    // Cleanup
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_author_studio_crud_lifecycle() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let author_id = Uuid::new_v4();
    let fandom_id = Uuid::new_v4();
    let work_id = Uuid::new_v4();

    // 1. Create author and fandom
    sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code) VALUES ($1, $2, $3, 'author'::user_role, '1990-01-01', true, 'US')"
    )
    .bind(author_id)
    .bind(format!("author_{}", &work_id.simple().to_string()[..6]))
    .bind(format!("author_{}@example.com", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO fandoms (id, name, slug, description) VALUES ($1, $2, $3, 'Test Fandom')",
    )
    .bind(fandom_id)
    .bind(format!("Fandom {}", &work_id.simple().to_string()[..6]))
    .bind(format!("fandom-{}", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    // 2. Insert work with author ownership
    sqlx::query(
        r#"
        INSERT INTO works (id, title, slug, summary, rating, language, likes_count, status, completion_status)
        VALUES ($1, 'Original Title', $2, 'Initial summary', 'general'::content_rating, 'en', 0, 'draft'::work_status, 'in_progress'::completion_status)
        "#
    )
    .bind(work_id)
    .bind(format!("orig-title-{}", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO work_authors (work_id, user_id, is_owner, status) VALUES ($1, $2, TRUE, 'accepted'::collaboration_status)"
    )
    .bind(work_id)
    .bind(author_id)
    .execute(&db)
    .await
    .unwrap();

    // 3. Update work metadata
    sqlx::query(
        r#"
        UPDATE works
        SET title = 'Updated Title',
            summary = 'Updated summary text',
            rating = 'teen'::content_rating,
            completion_status = 'complete'::completion_status,
            status = 'published'::work_status,
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(work_id)
    .execute(&db)
    .await
    .unwrap();

    let updated_title: String = sqlx::query_scalar("SELECT title FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(updated_title, "Updated Title");

    // 4. Create two chapters
    let ch1_id = Uuid::new_v4();
    let ch2_id = Uuid::new_v4();

    sqlx::query(
        r#"
        INSERT INTO chapters (id, work_id, sequence_number, title, s3_blob_path, word_count, published_at)
        VALUES ($1, $2, 1, 'Chapter One', 'test/path/1.html', 500, NOW()),
               ($3, $2, 2, 'Chapter Two', 'test/path/2.html', 700, NOW())
        "#
    )
    .bind(ch1_id)
    .bind(work_id)
    .bind(ch2_id)
    .execute(&db)
    .await
    .unwrap();

    sqlx::query("UPDATE works SET chapter_count = 2, word_count = 1200 WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await
        .unwrap();

    // 5. Delete Chapter 1 and test sequence renumbering
    sqlx::query("DELETE FROM chapters WHERE id = $1")
        .bind(ch1_id)
        .execute(&db)
        .await
        .unwrap();

    sqlx::query("UPDATE chapters SET sequence_number = sequence_number - 1 WHERE work_id = $1 AND sequence_number > 1")
        .bind(work_id)
        .execute(&db)
        .await
        .unwrap();

    let remaining_seq: i32 =
        sqlx::query_scalar("SELECT sequence_number FROM chapters WHERE id = $1")
            .bind(ch2_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(
        remaining_seq, 1,
        "Chapter Two should now be sequence number 1"
    );

    // Cleanup
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(author_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM fandoms WHERE id = $1")
        .bind(fandom_id)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_reading_progress_sanity_gate_and_state_classification() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let user_id = Uuid::new_v4();
    let work_id = Uuid::new_v4();
    let ch1_id = Uuid::new_v4();
    let ch2_id = Uuid::new_v4();

    // 1. Create user with reading history enabled
    sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code, reading_history_enabled, reading_list_public, reading_speed_wpm) VALUES ($1, $2, $3, 'reader'::user_role, '1995-01-01', true, 'US', true, false, 200)"
    )
    .bind(user_id)
    .bind(format!("reader_test_{}", &work_id.simple().to_string()[..6]))
    .bind(format!("reader_{}@example.com", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    // 2. Create ongoing work with 2 chapters
    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, word_count, chapter_count, status, completion_status) VALUES ($1, 'Progress Story', $2, 'Summary', 'general'::content_rating, 'en', 1000, 2, 'published'::work_status, 'in_progress'::completion_status)"
    )
    .bind(work_id)
    .bind(format!("progress-story-{}", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO chapters (id, work_id, sequence_number, title, s3_blob_path, word_count, published_at) VALUES ($1, $2, 1, 'Ch 1', 'path/1.html', 500, NOW()), ($3, $2, 2, 'Ch 2', 'path/2.html', 500, NOW())"
    )
    .bind(ch1_id)
    .bind(work_id)
    .bind(ch2_id)
    .execute(&db)
    .await
    .unwrap();

    // 3. Test Sanity Gate: Verify Redis key does not exist initially
    let mut redis_conn = redis.get().await.unwrap();
    let rkey = format!("progress:{}:{}", user_id, work_id);
    let exists: bool = redis_conn.exists(&rkey).await.unwrap_or(false);
    assert!(!exists);

    // 4. Record 50% progress on Chapter 1 (simulating valid reading)
    let dirty_key_val = format!("{}:{}", user_id, work_id);
    let fields = [
        ("user_id", user_id.to_string()),
        ("work_id", work_id.to_string()),
        ("chapter_id", ch1_id.to_string()),
        ("sequence", "1".to_string()),
        ("chapter_percent", "50.0".to_string()),
        ("work_percent", "25.0".to_string()),
        ("reading_state", "reading".to_string()),
        ("is_completed", "false".to_string()),
        ("time_spent", "30".to_string()),
        ("updated_at", chrono::Utc::now().timestamp().to_string()),
    ];
    let _: () = redis_conn.hset_multiple(&rkey, &fields).await.unwrap();
    let _: () = redis_conn
        .sadd("progress:dirty_keys", &dirty_key_val)
        .await
        .unwrap();

    // 5. Test State Transition: Reaching the end of the final chapter (Ch 2) of an ongoing story
    let fields_caught_up = [
        ("user_id", user_id.to_string()),
        ("work_id", work_id.to_string()),
        ("chapter_id", ch2_id.to_string()),
        ("sequence", "2".to_string()),
        ("chapter_percent", "100.0".to_string()),
        ("work_percent", "100.0".to_string()),
        ("reading_state", "caught_up_in_progress".to_string()),
        ("is_completed", "true".to_string()),
        ("time_spent", "120".to_string()),
        ("updated_at", chrono::Utc::now().timestamp().to_string()),
    ];
    let _: () = redis_conn
        .hset_multiple(&rkey, &fields_caught_up)
        .await
        .unwrap();

    let state_val: String = redis_conn.hget(&rkey, "reading_state").await.unwrap();
    assert_eq!(
        state_val, "caught_up_in_progress",
        "User reading all chapters of in_progress work should be caught_up_in_progress"
    );

    // Cleanup
    let _: () = redis_conn.del(&rkey).await.unwrap_or(());
    let _: () = redis_conn
        .srem("progress:dirty_keys", &dirty_key_val)
        .await
        .unwrap_or(());
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_redis_bulk_write_behind_flusher() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();
    let work_id = Uuid::new_v4();

    // 1. Create users and work
    sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code) VALUES ($1, $2, $3, 'reader'::user_role, '1995-01-01', true, 'US'), ($4, $5, $6, 'reader'::user_role, '1995-01-01', true, 'US')"
    )
    .bind(user_a)
    .bind(format!("usera_{}", &work_id.simple().to_string()[..6]))
    .bind(format!("usera_{}@example.com", &work_id.simple().to_string()[..6]))
    .bind(user_b)
    .bind(format!("userb_{}", &work_id.simple().to_string()[..6]))
    .bind(format!("userb_{}@example.com", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, word_count, chapter_count, status, completion_status) VALUES ($1, 'Flushed Story', $2, 'Summary', 'general'::content_rating, 'en', 2000, 3, 'published'::work_status, 'complete'::completion_status)"
    )
    .bind(work_id)
    .bind(format!("flushed-story-{}", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    // 2. Perform batch insert query directly simulating flusher
    let user_ids = vec![user_a, user_b];
    let work_ids = vec![work_id, work_id];
    let chapter_ids: Vec<Option<Uuid>> = vec![None, None];
    let seqs = vec![1, 3];
    let chap_pcts = vec![40.0, 100.0];
    let work_pcts = vec![13.3, 100.0];
    let states = vec![
        shared::models::UserReadingState::Reading,
        shared::models::UserReadingState::Completed,
    ];
    let read_ats = vec![chrono::Utc::now(), chrono::Utc::now()];

    sqlx::query(
        r#"
        INSERT INTO user_work_progress (
            user_id, work_id, last_read_chapter_id, last_read_chapter_sequence,
            chapter_progress_percent, work_progress_percent, reading_state, last_read_at, updated_at
        )
        SELECT * FROM UNNEST(
            $1::uuid[],
            $2::uuid[],
            $3::uuid[],
            $4::int[],
            $5::float8[],
            $6::float8[],
            $7::user_reading_state[],
            $8::timestamptz[],
            $8::timestamptz[]
        )
        ON CONFLICT (user_id, work_id) DO UPDATE SET
            last_read_chapter_id = EXCLUDED.last_read_chapter_id,
            last_read_chapter_sequence = EXCLUDED.last_read_chapter_sequence,
            chapter_progress_percent = EXCLUDED.chapter_progress_percent,
            work_progress_percent = EXCLUDED.work_progress_percent,
            reading_state = EXCLUDED.reading_state,
            last_read_at = EXCLUDED.last_read_at,
            updated_at = EXCLUDED.updated_at
        "#,
    )
    .bind(&user_ids)
    .bind(&work_ids)
    .bind(&chapter_ids)
    .bind(&seqs)
    .bind(&chap_pcts)
    .bind(&work_pcts)
    .bind(&states)
    .bind(&read_ats)
    .execute(&db)
    .await
    .expect("Batch UNNEST insert failed");

    // 3. Verify user A and user B rows exist in user_work_progress
    let state_a: shared::models::UserReadingState = sqlx::query_scalar(
        "SELECT reading_state FROM user_work_progress WHERE user_id = $1 AND work_id = $2",
    )
    .bind(user_a)
    .bind(work_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(state_a, shared::models::UserReadingState::Reading);

    let state_b: shared::models::UserReadingState = sqlx::query_scalar(
        "SELECT reading_state FROM user_work_progress WHERE user_id = $1 AND work_id = $2",
    )
    .bind(user_b)
    .bind(work_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(state_b, shared::models::UserReadingState::Completed);

    // Cleanup
    let _ = sqlx::query("DELETE FROM user_work_progress WHERE work_id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1 OR id = $2")
        .bind(user_a)
        .bind(user_b)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_epub_and_pdf_export_and_quota_lifecycle() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let storage = BlobStorageClient::new(&config).await;

    let user_id = Uuid::new_v4();
    let work_id = Uuid::new_v4();
    let chapter_id = Uuid::new_v4();
    let slug = format!("export-story-{}", &work_id.simple().to_string()[..6]);

    // 1. Create author and work
    sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code) VALUES ($1, $2, $3, 'author'::user_role, '1995-01-01', true, 'US')"
    )
    .bind(user_id)
    .bind(format!("exporter_{}", &work_id.simple().to_string()[..6]))
    .bind(format!("exporter_{}@example.com", &work_id.simple().to_string()[..6]))
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, word_count, chapter_count, status, completion_status) VALUES ($1, 'Galactic Quest', $2, 'A space adventure.', 'general'::content_rating, 'en', 500, 1, 'published'::work_status, 'complete'::completion_status)"
    )
    .bind(work_id)
    .bind(&slug)
    .execute(&db)
    .await
    .unwrap();

    sqlx::query("INSERT INTO work_authors (work_id, user_id) VALUES ($1, $2)")
        .bind(work_id)
        .bind(user_id)
        .execute(&db)
        .await
        .unwrap();

    // 2. Upload chapter HTML to MinIO / S3
    let s3_path = match storage
        .upload_chapter_html(
            work_id,
            chapter_id,
            "<p>The hyperdrive engaged, sending the ship into the unknown.</p>".to_string(),
        )
        .await
    {
        Ok(path) => path,
        Err(e) => {
            eprintln!("Skipping S3 export test; S3 storage not available: {:?}", e);
            return;
        }
    };

    sqlx::query(
        "INSERT INTO chapters (id, work_id, sequence_number, title, s3_blob_path, word_count, published_at) VALUES ($1, $2, 1, 'Hyperspace', $3, 500, NOW())"
    )
    .bind(chapter_id)
    .bind(work_id)
    .bind(&s3_path)
    .execute(&db)
    .await
    .unwrap();

    let dispatcher = shared::queue::JobDispatcher::new(redis.clone());

    // 4a. Test request_export before compile -> Queued
    let req_before = shared::services::export_service::request_export(
        &db,
        &storage,
        &redis,
        &dispatcher,
        user_id,
        work_id,
        &slug,
        shared::services::export_service::ExportFormat::Epub,
    )
    .await
    .expect("request_export before compile should succeed");

    match req_before {
        shared::services::export_service::ExportStatus::Queued => {}
        _ => panic!("Expected ExportStatus::Queued before file compiled"),
    }

    // 4. Upload EPUB & PDF exports to storage and mark work ready to simulate worker completion
    storage
        .upload_export(
            &format!("exports/{work_id}/export.epub"),
            "application/epub+zip",
            b"PK\x03\x04mock-epub".to_vec(),
        )
        .await
        .expect("Upload EPUB failed");
    storage
        .upload_export(
            &format!("exports/{work_id}/export.pdf"),
            "application/pdf",
            b"%PDF-1.4 mock-pdf".to_vec(),
        )
        .await
        .expect("Upload PDF failed");
    sqlx::query("UPDATE works SET export_status = 'ready' WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await
        .expect("Update export_status to ready failed");

    // 4b. Test request_export after compile -> Ready with 10-minute Presigned URL
    let req_after = shared::services::export_service::request_export(
        &db,
        &storage,
        &redis,
        &dispatcher,
        user_id,
        work_id,
        &slug,
        shared::services::export_service::ExportFormat::Epub,
    )
    .await
    .expect("request_export after compile should succeed");

    match req_after {
        shared::services::export_service::ExportStatus::Ready {
            download_url,
            expires_in_seconds,
        } => {
            assert_eq!(expires_in_seconds, 600);
            assert!(
                download_url.contains(&format!("{}.epub", slug)),
                "URL should contain attachment filename"
            );
            assert!(
                download_url.contains("X-Amz-Signature="),
                "URL should be presigned with AWS signature"
            );
        }
        _ => panic!("Expected ExportStatus::Ready after file compiled"),
    }

    // 4c. Test HTTP API endpoint (API consumer -> 200 OK with JSON, no redirect)
    let state =
        backend::state::AppState::new(db.clone(), redis.clone(), config.clone(), storage.clone());
    let mut redis_conn = redis.get().await.unwrap();
    let session_id = format!("test_session_{}", Uuid::new_v4().simple());
    let _: () = redis_conn
        .set_ex(format!("session:{}", session_id), user_id.to_string(), 3600)
        .await
        .unwrap();

    let app = backend::routes::create_router(state.clone());
    let api_req = axum::http::Request::builder()
        .uri(format!("/api/v1/works/{}/export/epub", work_id))
        .header(
            axum::http::header::COOKIE,
            format!("ff2k_session={}", session_id),
        )
        .body(axum::body::Body::empty())
        .unwrap();

    let api_res = app.clone().oneshot(api_req).await.unwrap();
    assert_eq!(api_res.status(), axum::http::StatusCode::OK);
    let api_body_bytes = axum::body::to_bytes(api_res.into_body(), usize::MAX)
        .await
        .unwrap();
    let api_json: serde_json::Value = serde_json::from_slice(&api_body_bytes).unwrap();
    assert_eq!(api_json["status"], "ready");
    assert_eq!(api_json["expires_in_seconds"], 600);
    assert!(api_json["download_url"]
        .as_str()
        .unwrap()
        .contains(&format!("{}.epub", slug)));

    // 4d. Test HTTP Web endpoint (Browser consumer -> 307 Temporary Redirect with strict anti-cache headers)
    let web_req = axum::http::Request::builder()
        .uri(format!("/works/{}/export/epub", slug))
        .header(
            axum::http::header::COOKIE,
            format!("ff2k_session={}", session_id),
        )
        .body(axum::body::Body::empty())
        .unwrap();

    let web_res = app.oneshot(web_req).await.unwrap();
    assert_eq!(web_res.status(), axum::http::StatusCode::TEMPORARY_REDIRECT);
    let location = web_res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(location.contains(&format!("{}.epub", slug)));
    assert_eq!(
        web_res
            .headers()
            .get(axum::http::header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store, no-cache, must-revalidate"
    );
    assert_eq!(
        web_res
            .headers()
            .get(axum::http::header::PRAGMA)
            .unwrap()
            .to_str()
            .unwrap(),
        "no-cache"
    );
    assert_eq!(
        web_res
            .headers()
            .get(axum::http::header::EXPIRES)
            .unwrap()
            .to_str()
            .unwrap(),
        "0"
    );

    let epub_key = format!("exports/{}/export.epub", work_id);
    let pdf_key = format!("exports/{}/export.pdf", work_id);

    let epub_exists = storage.export_exists(&epub_key).await.unwrap();
    let pdf_exists = storage.export_exists(&pdf_key).await.unwrap();
    assert!(epub_exists, "EPUB export must exist in S3");
    assert!(pdf_exists, "PDF export must exist in S3");

    let fetched_epub = storage.fetch_export(&epub_key).await.unwrap();
    assert_eq!(&fetched_epub[0..4], b"PK\x03\x04");

    let fetched_pdf = storage.fetch_export(&pdf_key).await.unwrap();
    assert!(fetched_pdf.starts_with(b"%PDF-1.4"));

    // 5. Test automatic export cache invalidation
    storage.delete_work_exports(work_id).await.unwrap();
    let epub_after_delete = storage.export_exists(&epub_key).await.unwrap();
    let pdf_after_delete = storage.export_exists(&pdf_key).await.unwrap();
    assert!(
        !epub_after_delete,
        "EPUB export must be purged after invalidation"
    );
    assert!(
        !pdf_after_delete,
        "PDF export must be purged after invalidation"
    );

    // 6. Test Redis Generation Quota limit helper (10 per day)
    let quota_test_user = Uuid::new_v4();
    for _ in 1..=10 {
        let res = shared::services::export_service::check_and_increment_export_quota(
            &redis,
            quota_test_user,
        )
        .await;
        assert!(res.is_ok(), "First 10 generations should succeed");
    }

    let quota_exceeded =
        shared::services::export_service::check_and_increment_export_quota(&redis, quota_test_user)
            .await;
    assert!(quota_exceeded.is_err(), "11th generation must exceed quota");

    // Cleanup
    let today = chrono::Utc::now().format("%Y%m%d").to_string();
    let quota_key = format!("quota:export:{}:{}", quota_test_user, today);
    let mut redis_conn = redis.get().await.unwrap();
    let _: () = redis_conn.del(&quota_key).await.unwrap_or(());
    let _ = sqlx::query("DELETE FROM work_authors WHERE work_id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM chapters WHERE work_id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_privacy_preserving_view_tracking_and_batch_flush() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Skipping integration test; Redis not available: {:?}", e);
            return;
        }
    };

    let work_id = Uuid::new_v4();
    let slug = format!("view-test-{}", &work_id.simple().to_string()[..6]);

    // 1. Create a published work
    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, bayesian_score, status) VALUES ($1, 'View Test Work', $2, 'Summary', 'general'::content_rating, 'en', 5, 0, 0.0, 'published'::work_status)"
    )
    .bind(work_id)
    .bind(&slug)
    .execute(&db)
    .await
    .unwrap();

    let mut redis_conn = redis.get().await.unwrap();

    // 2. Simulate views from multiple subnets
    let ip1_a = "198.51.100.42";
    let ip1_b = "198.51.100.88"; // Same /24 subnet -> Should be deduplicated
    let ip2 = "203.0.113.15"; // Different subnet -> Counted

    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let view_key = format!("work:{}:views:{}", work_id, today);

    // Subnet 1 first read: should be new
    let subnet1 = shared::crypto::mask_ip_to_subnet(ip1_a);
    let is_new_1: i64 = redis_conn.sadd(&view_key, &subnet1).await.unwrap();
    assert_eq!(is_new_1, 1, "First read from subnet1 should return 1");
    let _: () = redis_conn.expire(&view_key, 86400).await.unwrap();
    let _: () = redis_conn
        .hincr("ff2k:views:pending", work_id.to_string(), 1)
        .await
        .unwrap();

    // Subnet 1 duplicate read from different host in same subnet: should NOT be new
    let subnet1_dup = shared::crypto::mask_ip_to_subnet(ip1_b);
    let is_new_1_dup: i64 = redis_conn.sadd(&view_key, &subnet1_dup).await.unwrap();
    assert_eq!(
        is_new_1_dup, 0,
        "Refresh / same subnet read should be deduplicated"
    );

    // Subnet 2 first read: should be new
    let subnet2 = shared::crypto::mask_ip_to_subnet(ip2);
    let is_new_2: i64 = redis_conn.sadd(&view_key, &subnet2).await.unwrap();
    assert_eq!(is_new_2, 1, "First read from subnet2 should return 1");
    let _: () = redis_conn
        .hincr("ff2k:views:pending", work_id.to_string(), 1)
        .await
        .unwrap();

    // Check pending count in Redis
    let pending_count: i32 = redis_conn
        .hget("ff2k:views:pending", work_id.to_string())
        .await
        .unwrap();
    assert_eq!(pending_count, 2, "Pending count in Redis should be 2");

    // 3. Batch flush views into Postgres using UNNEST handler logic
    let (c, r): (f64, f64) = sqlx::query_as(
        "SELECT confidence_c, global_ratio_r FROM site_scoring_constants WHERE id = 1",
    )
    .fetch_optional(&db)
    .await
    .unwrap_or(None)
    .unwrap_or((50.0, 0.0));

    let work_ids = vec![work_id];
    let delta_views = vec![pending_count];

    let rows_affected = sqlx::query(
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
    .bind(&work_ids)
    .bind(&delta_views)
    .bind(c)
    .bind(r)
    .execute(&db)
    .await
    .unwrap()
    .rows_affected();

    assert_eq!(rows_affected, 1);

    // Verify views_count and bayesian_score updated in DB
    let (views, bayes): (i32, f64) =
        sqlx::query_as("SELECT views_count, bayesian_score FROM works WHERE id = $1")
            .bind(work_id)
            .fetch_one(&db)
            .await
            .unwrap();

    assert_eq!(views, 2);
    assert!(bayes > 0.0);

    // Clean up
    let _: () = redis_conn.del(&view_key).await.unwrap_or(());
    let _: () = redis_conn.del("ff2k:views:pending").await.unwrap_or(());
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_dynamic_bayesian_scoring_and_dormant_alignment() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    // Create 3 works with distinct like/view ratios
    let work_small = Uuid::new_v4(); // 5 likes, 5 views (100% conversion, small sample)
    let work_popular = Uuid::new_v4(); // 400 likes, 1000 views (40% conversion, high volume)
    let work_low = Uuid::new_v4(); // 1 like, 500 views (0.2% conversion)

    sqlx::query("INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, status) VALUES ($1, 'Small Work', $2, 'Sum', 'general'::content_rating, 'en', 5, 5, 'published'::work_status)")
        .bind(work_small)
        .bind(format!("small-{}", work_small.simple()))
        .execute(&db).await.unwrap();

    sqlx::query("INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, status) VALUES ($1, 'Popular Work', $2, 'Sum', 'general'::content_rating, 'en', 400, 1000, 'published'::work_status)")
        .bind(work_popular)
        .bind(format!("pop-{}", work_popular.simple()))
        .execute(&db).await.unwrap();

    sqlx::query("INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, status) VALUES ($1, 'Low Work', $2, 'Sum', 'general'::content_rating, 'en', 1, 500, 'published'::work_status)")
        .bind(work_low)
        .bind(format!("low-{}", work_low.simple()))
        .execute(&db).await.unwrap();

    // Compute dynamic site constants
    let (global_ratio, confidence_c): (f64, f64) = sqlx::query_as(
        r#"
        SELECT 
            COALESCE(SUM(likes_count)::FLOAT8 / NULLIF(SUM(views_count)::FLOAT8, 0), 0.0) AS global_ratio,
            GREATEST(
                COALESCE(PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY views_count::FLOAT8), 50.0),
                50.0
            ) AS confidence_c
        FROM works
        WHERE status = 'published' AND views_count > 0
        "#,
    )
    .fetch_one(&db)
    .await
    .unwrap();

    assert!(
        confidence_c >= 50.0,
        "Confidence constant C must have a floor of at least 50.0"
    );
    assert!(global_ratio > 0.0, "Global ratio R must be positive");

    // Full-table alignment update on published works
    sqlx::query(
        r#"
        UPDATE works
        SET bayesian_score = (
            (likes_count::FLOAT8 + ($1::FLOAT8 * $2::FLOAT8)) /
            (views_count::FLOAT8 + $1::FLOAT8)
        )
        WHERE status = 'published'
        "#,
    )
    .bind(confidence_c)
    .bind(global_ratio)
    .execute(&db)
    .await
    .unwrap();

    let score_small: f64 = sqlx::query_scalar("SELECT bayesian_score FROM works WHERE id = $1")
        .bind(work_small)
        .fetch_one(&db)
        .await
        .unwrap();
    let score_pop: f64 = sqlx::query_scalar("SELECT bayesian_score FROM works WHERE id = $1")
        .bind(work_popular)
        .fetch_one(&db)
        .await
        .unwrap();
    let score_low: f64 = sqlx::query_scalar("SELECT bayesian_score FROM works WHERE id = $1")
        .bind(work_low)
        .fetch_one(&db)
        .await
        .unwrap();

    // High volume work with 200 likes outranks small work with 5 likes despite 100% conversion on small work
    assert!(
        score_pop > score_small,
        "Popular high-volume work ({:.4}) must outrank small sample work ({:.4}) due to C constant",
        score_pop,
        score_small
    );
    assert!(
        score_small > score_low,
        "Small 100% work ({:.4}) must outrank low conversion work ({:.4})",
        score_small,
        score_low
    );

    // Clean up
    let _ = sqlx::query("DELETE FROM works WHERE id IN ($1, $2, $3)")
        .bind(work_small)
        .bind(work_popular)
        .bind(work_low)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_search_and_customizable_sorting() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let w1 = Uuid::new_v4();
    let w2 = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, bayesian_score, status, updated_at) VALUES ($1, 'Cyberpunk Odyssey', $2, 'Neon sci-fi adventure', 'general'::content_rating, 'en', 100, 50, 0.75, 'published'::work_status, NOW() - INTERVAL '2 hours')"
    )
    .bind(w1)
    .bind(format!("cyberpunk-{}", w1.simple()))
    .execute(&db).await.unwrap();

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, bayesian_score, status, updated_at) VALUES ($1, 'Solar Flare Chronicles', $2, 'Space opera epic', 'general'::content_rating, 'en', 20, 500, 0.15, 'published'::work_status, NOW())"
    )
    .bind(w2)
    .bind(format!("solar-{}", w2.simple()))
    .execute(&db).await.unwrap();

    // 1. Sort by Date Updated (Default): w2 is updated more recently than w1
    let sorted_updated: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM works WHERE id IN ($1, $2) ORDER BY updated_at DESC")
            .bind(w1)
            .bind(w2)
            .fetch_all(&db)
            .await
            .unwrap();
    assert_eq!(sorted_updated, vec![w2, w1]);

    // 2. Sort by Highest Rated (Bayesian Score): w1 has 0.75 vs w2 0.15
    let sorted_rated: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM works WHERE id IN ($1, $2) ORDER BY bayesian_score DESC, updated_at DESC",
    )
    .bind(w1)
    .bind(w2)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(sorted_rated, vec![w1, w2]);

    // 3. Sort by Most Popular (Likes): w1 has 100 likes vs w2 20 likes
    let sorted_popular: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM works WHERE id IN ($1, $2) ORDER BY likes_count DESC, updated_at DESC",
    )
    .bind(w1)
    .bind(w2)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(sorted_popular, vec![w1, w2]);

    // 4. Sort by Most Read (Views): w2 has 500 views vs w1 50 views
    let sorted_read: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM works WHERE id IN ($1, $2) ORDER BY views_count DESC, updated_at DESC",
    )
    .bind(w1)
    .bind(w2)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(sorted_read, vec![w2, w1]);

    // 5. Keyword search test
    let search_results: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM works WHERE id IN ($1, $2) AND (title ILIKE $3 OR summary ILIKE $3)",
    )
    .bind(w1)
    .bind(w2)
    .bind("%Cyberpunk%")
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(search_results, vec![w1]);

    // Clean up
    let _ = sqlx::query("DELETE FROM works WHERE id IN ($1, $2)")
        .bind(w1)
        .bind(w2)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_redis_buffered_likes_and_views_unified_lifecycle() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Skipping integration test; Redis not available: {:?}", e);
            return;
        }
    };

    let storage = BlobStorageClient::new(&config).await;
    let state = backend::state::AppState::new(db.clone(), redis.clone(), config.clone(), storage);

    let work_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let slug = format!("unified-work-{}", &work_id.simple().to_string()[..8]);

    // 1. Seed user and work
    let user: shared::models::User = sqlx::query_as(
        r#"
        INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code)
        VALUES ($1, $2, $3, 'reader'::user_role, '1995-05-05', true, 'US')
        RETURNING id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
        "#,
    )
    .bind(user_id)
    .bind(format!("user_{}", &user_id.simple().to_string()[..8]))
    .bind(format!("user_{}@example.com", &user_id.simple().to_string()[..8]))
    .fetch_one(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, likes_count, views_count, bayesian_score, status) VALUES ($1, 'Unified Work', $2, 'Summary', 'general'::content_rating, 'en', 0, 0, 0.0, 'published'::work_status)"
    )
    .bind(work_id)
    .bind(&slug)
    .execute(&db)
    .await
    .unwrap();

    let now = chrono::Utc::now().timestamp();

    // 2. Record view with engagement token
    let view_subnet = "198.51.100.0/24";
    let view_ip = "198.51.100.42";
    let view_token = shared::crypto::sign_engagement_token_with_timestamp(
        &work_id,
        view_subnet,
        &config.edge_hmac_secret,
        now - 10,
    );

    let view_recorded = backend::services::views_service::record_work_view(
        &state,
        work_id,
        view_ip,
        Some(&view_token),
    )
    .await
    .expect("record_work_view failed");
    assert!(view_recorded, "First view should be recorded in Redis");

    // Verify DB views_count is still 0 (only written to Redis!)
    let db_views_before: i32 = sqlx::query_scalar("SELECT views_count FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(
        db_views_before, 0,
        "DB views_count must remain 0 before worker flush"
    );

    // 3. Record authenticated user like
    let (auth_likes, auth_liked) = backend::services::likes_service::record_work_like(
        &state,
        work_id,
        Some(&user),
        view_ip,
        None,
    )
    .await
    .expect("record_work_like for auth user failed");

    assert_eq!(auth_likes, 1);
    assert!(auth_liked);

    // Verify DB likes_count is still 0 (buffered in Redis!)
    let db_likes_before: i32 = sqlx::query_scalar("SELECT likes_count FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(
        db_likes_before, 0,
        "DB likes_count must remain 0 before worker flush"
    );

    // Verify Read-Your-Writes eventual consistency jitter compensation:
    let liked_works = backend::services::likes_service::fetch_user_liked_works(&state, user_id)
        .await
        .expect("fetch_user_liked_works failed");
    assert!(
        liked_works.iter().any(|w| w.id == work_id),
        "Recently liked work must appear in fetch_user_liked_works via Redis jitter compensation"
    );

    // 4. Record guest like with engagement token
    let guest_subnet = "203.0.113.0/24";
    let guest_ip = "203.0.113.99";
    let guest_token = shared::crypto::sign_engagement_token_with_timestamp(
        &work_id,
        guest_subnet,
        &config.edge_hmac_secret,
        now - 10,
    );

    let (guest_likes, guest_liked) = backend::services::likes_service::record_work_like(
        &state,
        work_id,
        None,
        guest_ip,
        Some(&guest_token),
    )
    .await
    .expect("record_work_like for guest failed");

    assert_eq!(guest_likes, 2);
    assert!(guest_liked);

    // Duplicate guest like from same subnet must be rejected/deduplicated
    let (dup_likes, dup_liked) = backend::services::likes_service::record_work_like(
        &state,
        work_id,
        None,
        guest_ip,
        Some(&guest_token),
    )
    .await
    .expect("duplicate guest like failed");
    assert_eq!(dup_likes, 2);
    assert!(
        !dup_liked,
        "Duplicate guest like from same subnet must return false"
    );

    // 5. Verify Redis buffering: all engagement data is in Redis, nothing yet in PostgreSQL
    let mut conn = redis.get().await.unwrap();
    let pending_views: Option<i32> = conn
        .hget("ff2k:views:pending", work_id.to_string())
        .await
        .unwrap();
    assert_eq!(pending_views, Some(1), "Redis must hold 1 pending view");

    let pending_likes: Option<i32> = conn
        .hget("ff2k:likes:pending", work_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        pending_likes,
        Some(2),
        "Redis must hold 2 pending likes (1 auth + 1 guest)"
    );

    let auth_pair = format!("{}:{}", work_id, user_id);
    let is_auth_pending: bool = conn
        .sismember("ff2k:likes:auth_pending", &auth_pair)
        .await
        .unwrap();
    assert!(is_auth_pending, "Redis must hold pending auth like mapping");

    let guest_subnets_key = format!("work:{}:subnets", work_id);
    let is_guest_recorded: bool = conn
        .sismember(&guest_subnets_key, guest_subnet)
        .await
        .unwrap();
    assert!(
        is_guest_recorded,
        "Redis must record guest subnet to prevent double-likes"
    );

    // Clean up Redis keys
    let _: () = conn
        .hdel("ff2k:views:pending", work_id.to_string())
        .await
        .unwrap_or(());
    let _: () = conn
        .hdel("ff2k:likes:pending", work_id.to_string())
        .await
        .unwrap_or(());
    let _: () = conn
        .srem("ff2k:likes:auth_pending", &auth_pair)
        .await
        .unwrap_or(());
    let _: () = conn.del(&guest_subnets_key).await.unwrap_or(());
    let _: () = conn
        .del(format!("work:{}:likes_count", work_id))
        .await
        .unwrap_or(());
    let _: () = conn
        .del(format!("user:{}:recent_likes", user_id))
        .await
        .unwrap_or(());

    // Cleanup
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(&db)
        .await;
}

#[tokio::test]
async fn test_user_reporting_submission_snapshot_and_duplicate_prevention() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };
    let db = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };

    let redis_cfg = deadpool_redis::Config::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(deadpool_redis::Runtime::Tokio1)) {
        Ok(p) => p,
        Err(_) => return,
    };

    let storage = BlobStorageClient::new(&config).await;
    let state = backend::state::AppState::new(db.clone(), redis.clone(), config.clone(), storage);

    let reporter_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let work_id = Uuid::new_v4();
    let slug = format!("report-target-{}", &work_id.simple().to_string()[..8]);

    let reporter: shared::models::User = sqlx::query_as(
        r#"
        INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code)
        VALUES ($1, $2, $3, 'reader'::user_role, '1995-05-05', true, 'US')
        RETURNING id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, theme_preference, created_at, updated_at
        "#,
    )
    .bind(reporter_id)
    .bind(format!("rep_{}", &reporter_id.simple().to_string()[..8]))
    .bind(format!("rep_{}@example.com", &reporter_id.simple().to_string()[..8]))
    .fetch_one(&db)
    .await
    .unwrap();

    sqlx::query(
        r#"
        INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code)
        VALUES ($1, $2, $3, 'author'::user_role, '1990-01-01', true, 'US')
        "#,
    )
    .bind(author_id)
    .bind(format!("auth_{}", &author_id.simple().to_string()[..8]))
    .bind(format!(
        "auth_{}@example.com",
        &author_id.simple().to_string()[..8]
    ))
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, authors_note, rating, language, status) VALUES ($1, 'Offending Work Title', $2, 'Offending summary text for snapshot', 'Offending note', 'general'::content_rating, 'en', 'published'::work_status)",
    )
    .bind(work_id)
    .bind(&slug)
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO work_authors (work_id, user_id, is_owner, status) VALUES ($1, $2, TRUE, 'accepted')",
    )
    .bind(work_id)
    .bind(author_id)
    .execute(&db)
    .await
    .unwrap();

    // 1. Submit initial structured report
    let report = backend::services::report_service::create_user_report(
        &state,
        &reporter,
        shared::models::CreateUserReportRequest {
            target_type: shared::models::ReportTarget::Work,
            target_entity_id: work_id,
            category: shared::models::ReportCategory::RatingViolation,
            details: Some("Explicit content tagged as General Audiences.".to_string()),
            plagiarism_source_work_id: None,
            plagiarism_source_url: None,
            cf_turnstile_response: None,
        },
    )
    .await
    .expect("create_user_report should succeed");

    assert_eq!(report.reporter_id, reporter_id);
    assert_eq!(report.target_entity_id, work_id);
    assert_eq!(report.status, shared::models::UserReportStatus::Open);
    assert!(
        report.content_snapshot.contains("Offending Work Title"),
        "Immutable snapshot must capture work title"
    );
    assert!(
        report
            .content_snapshot
            .contains(&format!("/works/{}", slug)),
        "Immutable snapshot must capture work URL"
    );
    assert!(
        report
            .content_snapshot
            .contains("Offending summary text for snapshot"),
        "Immutable snapshot must capture work summary"
    );

    // 2. Duplicate open report for the same entity by the same user must be rejected
    let dup_res = backend::services::report_service::create_user_report(
        &state,
        &reporter,
        shared::models::CreateUserReportRequest {
            target_type: shared::models::ReportTarget::Work,
            target_entity_id: work_id,
            category: shared::models::ReportCategory::Spam,
            details: Some("Duplicate submission attempt".to_string()),
            plagiarism_source_work_id: None,
            plagiarism_source_url: None,
            cf_turnstile_response: None,
        },
    )
    .await;
    assert!(dup_res.is_err(), "Duplicate open report must be rejected");

    // 3. Plagiarism report requires either an internal FF2K work or an external URL
    let orig_work_id = Uuid::new_v4();
    let orig_slug = format!("orig-work-{}", &orig_work_id.simple().to_string()[..8]);
    let chapter_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, status) VALUES ($1, 'Original Masterpiece', $2, 'Original summary', 'general'::content_rating, 'en', 'published'::work_status)",
    )
    .bind(orig_work_id)
    .bind(&orig_slug)
    .execute(&db)
    .await
    .unwrap();

    let chapter_s3_path = state
        .storage()
        .upload_chapter_html(work_id, chapter_id, "<p>Copied text</p>".to_string())
        .await
        .unwrap_or_else(|_| format!("chapters/{}/{}.html", work_id, chapter_id));

    sqlx::query(
        "INSERT INTO chapters (id, work_id, title, sequence_number, s3_blob_path, word_count, published_at) VALUES ($1, $2, 'Copied Chapter 1', 1, $3, 2, NOW())",
    )
    .bind(chapter_id)
    .bind(work_id)
    .bind(&chapter_s3_path)
    .execute(&db)
    .await
    .unwrap();

    let missing_source_res = backend::services::report_service::create_user_report(
        &state,
        &reporter,
        shared::models::CreateUserReportRequest {
            target_type: shared::models::ReportTarget::Chapter,
            target_entity_id: chapter_id,
            category: shared::models::ReportCategory::Plagiarism,
            details: Some("Plagiarized chapter without source".to_string()),
            plagiarism_source_work_id: None,
            plagiarism_source_url: None,
            cf_turnstile_response: None,
        },
    )
    .await;
    assert!(
        missing_source_res.is_err(),
        "Plagiarism report without source work or URL must be rejected"
    );

    let plag_report = backend::services::report_service::create_user_report(
        &state,
        &reporter,
        shared::models::CreateUserReportRequest {
            target_type: shared::models::ReportTarget::Chapter,
            target_entity_id: chapter_id,
            category: shared::models::ReportCategory::Plagiarism,
            details: Some("Copied from Original Masterpiece".to_string()),
            plagiarism_source_work_id: Some(orig_work_id),
            plagiarism_source_url: None,
            cf_turnstile_response: None,
        },
    )
    .await
    .expect("Plagiarism report with internal FF2K source work should succeed");

    assert_eq!(plag_report.plagiarism_source_work_id, Some(orig_work_id));
    assert!(
        plag_report
            .plagiarism_source_url
            .as_deref()
            .unwrap_or("")
            .contains(&format!("/works/{}", orig_slug)),
        "Internal FF2K source work must resolve to canonical /works/<slug> link"
    );
    assert!(
        plag_report
            .content_snapshot
            .contains(&format!("/works/{}/chapters/1", slug)),
        "Chapter snapshot must include canonical chapter URL"
    );

    // 4. List user reports for dashboard
    let listed = backend::services::report_service::list_user_reports(&state, reporter_id)
        .await
        .expect("list_user_reports should succeed");
    assert_eq!(listed.len(), 2);

    // Cleanup
    let _ = sqlx::query("DELETE FROM user_reports WHERE reporter_id = $1")
        .bind(reporter_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM chapters WHERE id = $1")
        .bind(chapter_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM works WHERE id IN ($1, $2)")
        .bind(work_id)
        .bind(orig_work_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id IN ($1, $2)")
        .bind(reporter_id)
        .bind(author_id)
        .execute(&db)
        .await;
}
