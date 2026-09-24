use backend::{
    services::views_service::{record_work_view, REDIS_PENDING_VIEWS_KEY},
    state::AppState,
};
use deadpool_redis::{redis::AsyncCommands, Config as RedisConfig, Runtime};
use shared::{config::AppConfig, crypto::mask_ip_to_subnet, BlobStorageClient};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use uuid::Uuid;

#[tokio::test]
async fn test_redis_state_and_ttl_deduplication() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis_pool = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Skipping Redis test; pool creation failed: {:?}", e);
            return;
        }
    };

    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Skipping Redis test; connection failed: {:?}", e);
            return;
        }
    };

    // Attempt connecting to database for AppState initialization; fallback to dummy pool if not available
    let db = match PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(1))
        .connect(&config.database_url)
        .await
    {
        Ok(p) => p,
        Err(_) => {
            // If postgres is not yet up during isolated test, we can use an unpopulated pool
            PgPoolOptions::new()
                .max_connections(1)
                .connect_lazy(&config.database_url)
                .expect("Failed to create lazy pool")
        }
    };

    let storage = BlobStorageClient::new(&config).await;
    let state = AppState::new(db, redis_pool.clone(), config.clone(), storage);

    let work_id = Uuid::new_v4();
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let view_key = format!("work:{}:views:{}", work_id, today);

    // Initial state: key and buffer must not exist for this isolated work
    let initial_exists: bool = conn.exists(&view_key).await.unwrap_or(false);
    assert!(
        !initial_exists,
        "Isolated view key should not exist initially"
    );

    let now = chrono::Utc::now().timestamp();

    // --- Hit 1: First view from Subnet A (198.51.100.25) ---
    let ip_1a = "198.51.100.25";
    let token_1a = shared::crypto::sign_engagement_token_with_timestamp(
        &work_id,
        &mask_ip_to_subnet(ip_1a),
        &config.edge_hmac_secret,
        now - 10,
    );
    let is_first_hit = record_work_view(&state, work_id, ip_1a, Some(&token_1a))
        .await
        .expect("record_work_view failed on first hit");

    assert!(is_first_hit, "First hit from subnet must return true");

    // Verify SADD created set containing masked subnet
    let subnet_a = mask_ip_to_subnet(ip_1a);
    let is_member: bool = conn.sismember(&view_key, &subnet_a).await.unwrap();
    assert!(is_member, "Subnet A must be a member of the view set");

    // Verify TTL was applied (approx 86400 seconds, > 0)
    let ttl: i64 = conn.ttl(&view_key).await.unwrap();
    assert!(
        ttl > 86000 && ttl <= 86400,
        "TTL must be initialized to 24 hours (86400s), got {}",
        ttl
    );

    // Verify HINCRBY incremented pending views buffer to 1
    let pending_1: Option<i32> = conn
        .hget(REDIS_PENDING_VIEWS_KEY, work_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        pending_1,
        Some(1),
        "Pending buffer must be 1 after first hit"
    );

    // --- Hit 2: Duplicate view from Subnet A (198.51.100.99) ---
    let ip_1b = "198.51.100.99"; // Same /24 subnet!
    let token_1b = shared::crypto::sign_engagement_token_with_timestamp(
        &work_id,
        &mask_ip_to_subnet(ip_1b),
        &config.edge_hmac_secret,
        now - 10,
    );
    let is_dup_hit = record_work_view(&state, work_id, ip_1b, Some(&token_1b))
        .await
        .expect("record_work_view failed on duplicate hit");

    assert!(
        !is_dup_hit,
        "Duplicate view from same /24 subnet within 24h must return false"
    );

    // Verify pending views buffer was NOT incremented (remains 1)
    let pending_2: i32 = conn
        .hget(REDIS_PENDING_VIEWS_KEY, work_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        pending_2, 1,
        "Pending buffer must not increment on duplicate hit"
    );

    // --- TTL Sliding Window Check (EXPIRE ... NX) ---
    // Calling EXPIRE ... NX on an existing key with a TTL must return 0 and not slide the window
    let expire_nx_res: i64 = deadpool_redis::redis::cmd("EXPIRE")
        .arg(&view_key)
        .arg(999999)
        .arg("NX")
        .query_async(&mut conn)
        .await
        .unwrap();

    assert_eq!(
        expire_nx_res, 0,
        "EXPIRE ... NX must return 0 when key already has an expiration (no sliding window)"
    );

    let ttl_after_nx: i64 = conn.ttl(&view_key).await.unwrap();
    assert!(
        ttl_after_nx <= 86400,
        "TTL must not have been extended to 999999 by EXPIRE NX"
    );

    // --- Hit 3: View from different Subnet B (203.0.113.7) ---
    let ip_2 = "203.0.113.7";
    let token_2 = shared::crypto::sign_engagement_token_with_timestamp(
        &work_id,
        &mask_ip_to_subnet(ip_2),
        &config.edge_hmac_secret,
        now - 10,
    );
    let is_second_hit = record_work_view(&state, work_id, ip_2, Some(&token_2))
        .await
        .expect("record_work_view failed on hit from subnet B");

    assert!(
        is_second_hit,
        "View from distinct Subnet B must return true"
    );

    let pending_3: i32 = conn
        .hget(REDIS_PENDING_VIEWS_KEY, work_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        pending_3, 2,
        "Pending buffer must increment to 2 after distinct subnet view"
    );

    // Cleanup isolated keys
    let _: () = conn.del(&view_key).await.unwrap_or(());
    let _: () = conn
        .hdel(REDIS_PENDING_VIEWS_KEY, work_id.to_string())
        .await
        .unwrap_or(());
}
