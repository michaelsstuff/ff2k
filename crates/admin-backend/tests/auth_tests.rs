use admin_backend::{auth::cloudflare::CfClaims, config::AdminConfig, routes, state::AdminState};
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use deadpool_redis::{Config as RedisConfig, Runtime};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

#[test]
fn test_cf_claims_deserialization_single_aud() {
    let json_data = r#"{
        "aud": "my-policy-aud-tag",
        "email": "admin@example.com",
        "sub": "user_12345",
        "iss": "https://myteam.cloudflareaccess.com",
        "exp": 1893456000
    }"#;

    let claims: CfClaims = serde_json::from_str(json_data).expect("Failed to deserialize claims");
    assert_eq!(claims.aud, vec!["my-policy-aud-tag".to_string()]);
    assert_eq!(claims.email, "admin@example.com");
    assert_eq!(claims.sub, "user_12345");
    assert_eq!(claims.iss, "https://myteam.cloudflareaccess.com");
    assert_eq!(claims.exp, 1893456000);
}

#[test]
fn test_cf_claims_deserialization_multiple_aud() {
    let json_data = r#"{
        "aud": ["primary-aud-tag", "secondary-aud-tag"],
        "email": "mod@example.com",
        "sub": "user_67890",
        "iss": "https://myteam.cloudflareaccess.com",
        "exp": 1893456000
    }"#;

    let claims: CfClaims = serde_json::from_str(json_data).expect("Failed to deserialize claims");
    assert_eq!(
        claims.aud,
        vec![
            "primary-aud-tag".to_string(),
            "secondary-aud-tag".to_string()
        ]
    );
    assert_eq!(claims.email, "mod@example.com");
}

async fn get_test_context() -> Option<(sqlx::PgPool, AdminConfig)> {
    let config = match AdminConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return None,
    };

    let pool = match PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(2))
        .connect(&config.database_url)
        .await
    {
        Ok(p) => p,
        Err(_) => return None,
    };

    let _ = sqlx::migrate!("../../migrations").run(&pool).await;
    Some((pool, config))
}

#[tokio::test]
async fn test_healthz_endpoint() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = false;

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db, redis, config);
    let app = routes::create_router(state);

    let req = Request::builder()
        .uri("/healthz")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], "ok");
    assert_eq!(json["service"], "admin-backend");
}

#[tokio::test]
async fn test_unauthorized_when_not_in_dev_mode_and_no_jwt() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = false; // Dev mode disabled

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db, redis, config);
    let app = routes::create_router(state);

    let req = Request::builder().uri("/").body(Body::empty()).unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_dev_mode_mock_identity_jit_provisioning() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db, redis, config);
    let app = routes::create_router(state);

    let random_admin_email = format!("jit_admin_{}@ff2k.local", Uuid::new_v4().simple());

    let req = Request::builder()
        .uri("/")
        .header("x-mock-email", &random_admin_email)
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body_bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body_str = String::from_utf8_lossy(&body_bytes);
    assert!(body_str.contains("Administration Overview"));
    assert!(body_str.contains(&random_admin_email));
}

#[tokio::test]
async fn test_dev_mode_reader_role_forbidden() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    // Create an explicit reader in DB that is NOT in super_admin_emails
    let reader_email = format!("regular_reader_{}@ff2k.local", Uuid::new_v4().simple());
    let username = format!("reader_{}", &Uuid::new_v4().to_string()[..6]);

    let _ = sqlx::query(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'reader', '1995-05-05', 'active')"
    )
    .bind(&username)
    .bind(&reader_email)
    .execute(&db)
    .await;

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db, redis, config);
    let app = routes::create_router(state);

    let req = Request::builder()
        .uri("/")
        .header("x-mock-email", &reader_email)
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_user_role_update_and_ban_lifecycle() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    let admin_email = format!("superadmin_{}@ff2k.local", Uuid::new_v4().simple());
    config.super_admin_emails.push(admin_email.clone());

    let target_email = format!("target_user_{}@ff2k.local", Uuid::new_v4().simple());
    let target_username = format!("target_{}", &Uuid::new_v4().to_string()[..6]);

    let target_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'reader', '1992-02-02', 'active') RETURNING id"
    )
    .bind(&target_username)
    .bind(&target_email)
    .fetch_one(&db)
    .await
    .unwrap();

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db.clone(), redis, config.clone());

    // 1. Update user role to moderator
    let app = routes::create_router(state.clone());
    let req = Request::builder()
        .method("POST")
        .uri(format!("/users/{}/role", target_id))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("role=moderator"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let updated_role: String = sqlx::query_scalar("SELECT role::text FROM users WHERE id = $1")
        .bind(target_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(updated_role, "moderator");

    // 2. Ban the user
    let app = routes::create_router(state.clone());
    let req = Request::builder()
        .method("POST")
        .uri(format!("/users/{}/ban", target_id))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("reason=Severe+Terms+Violation"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let updated_status: String = sqlx::query_scalar("SELECT status::text FROM users WHERE id = $1")
        .bind(target_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(updated_status, "banned");

    let ban_hash = shared::crypto::hash_identity_peppered(&target_email, &config.pepper_secret);
    let ban_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = $1)",
    )
    .bind(&ban_hash)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(ban_exists);
}

#[tokio::test]
async fn test_report_resolution_flow() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    let admin_email = format!("admin_resolver_{}@ff2k.local", Uuid::new_v4().simple());
    config.super_admin_emails.push(admin_email.clone());

    // Create a dummy report
    let dummy_target_id = Uuid::new_v4();
    let report_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO moderation_reports (target_type, target_id, reason, status)
        VALUES ('comment', $1, 'Harassment in comments', 'pending')
        RETURNING id
        "#,
    )
    .bind(dummy_target_id)
    .fetch_one(&db)
    .await
    .unwrap();

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db.clone(), redis, config);
    let app = routes::create_router(state);

    let req = Request::builder()
        .method("POST")
        .uri(format!("/reports/{}/resolve", report_id))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("status=resolved&notes=Comment+was+removed"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let status_str: String =
        sqlx::query_scalar("SELECT status::text FROM moderation_reports WHERE id = $1")
            .bind(report_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(status_str, "resolved");

    let notes: Option<String> =
        sqlx::query_scalar("SELECT moderator_notes FROM moderation_reports WHERE id = $1")
            .bind(report_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(notes.as_deref(), Some("Comment was removed"));
}

#[tokio::test]
async fn test_cannot_modify_own_role() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    let admin_email = format!("admin_self_{}@ff2k.local", Uuid::new_v4().simple());
    config.super_admin_emails.push(admin_email.clone());

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db.clone(), redis, config);
    let app = routes::create_router(state);

    // First, trigger JIT provisioning for the admin by visiting /
    let req = Request::builder()
        .uri("/")
        .header("x-mock-email", &admin_email)
        .body(Body::empty())
        .unwrap();
    let _ = app.clone().oneshot(req).await.unwrap();

    let admin_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&admin_email)
        .fetch_one(&db)
        .await
        .unwrap();

    // Now try to demote oneself
    let req = Request::builder()
        .method("POST")
        .uri(format!("/users/{}/role", admin_id))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("role=reader"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_cannot_ban_admin_account() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    let admin1_email = format!("admin_one_{}@ff2k.local", Uuid::new_v4().simple());
    let admin2_email = format!("admin_two_{}@ff2k.local", Uuid::new_v4().simple());
    config.super_admin_emails.push(admin1_email.clone());
    config.super_admin_emails.push(admin2_email.clone());

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db.clone(), redis, config);
    let app = routes::create_router(state);

    // JIT provision admin2
    let req = Request::builder()
        .uri("/")
        .header("x-mock-email", &admin2_email)
        .body(Body::empty())
        .unwrap();
    let _ = app.clone().oneshot(req).await.unwrap();

    let admin2_id: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&admin2_email)
        .fetch_one(&db)
        .await
        .unwrap();

    // Admin1 attempts to ban Admin2
    let req = Request::builder()
        .method("POST")
        .uri(format!("/users/{}/ban", admin2_id))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin1_email)
        .body(Body::from("reason=Some+reason"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_security_headers_present() {
    let (db, config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db, redis, config);
    let app = routes::create_router(state);

    let req = Request::builder()
        .uri("/healthz")
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    let headers = response.headers();

    assert_eq!(
        headers.get("cache-control").unwrap(),
        "no-store, no-cache, must-revalidate"
    );
    assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(headers.get("referrer-policy").unwrap(), "same-origin");
    assert!(headers.get("content-security-policy").is_some());
}

#[tokio::test]
async fn test_csrf_cross_site_rejected() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    let admin_email = format!("admin_csrf_{}@ff2k.local", Uuid::new_v4().simple());
    config.super_admin_emails.push(admin_email.clone());

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db, redis, config);
    let app = routes::create_router(state);

    let req = Request::builder()
        .method("POST")
        .uri(format!("/reports/{}/resolve", Uuid::new_v4()))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .header("sec-fetch-site", "cross-site")
        .body(Body::from("status=resolved"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_cannot_modify_or_ban_anonymous_system_user() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    let admin_email = format!("admin_anon_guard_{}@ff2k.local", Uuid::new_v4().simple());
    config.super_admin_emails.push(admin_email.clone());

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db, redis, config);

    // Try to change Anonymous user role
    let app = routes::create_router(state.clone());
    let req = Request::builder()
        .method("POST")
        .uri(format!("/users/{}/role", Uuid::nil()))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("role=admin"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Try to ban Anonymous user
    let app = routes::create_router(state);
    let req = Request::builder()
        .method("POST")
        .uri(format!("/users/{}/ban", Uuid::nil()))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("reason=Test"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_not_found_on_non_existent_report_or_user() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;

    let admin_email = format!("admin_notfound_{}@ff2k.local", Uuid::new_v4().simple());
    config.super_admin_emails.push(admin_email.clone());

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db, redis, config);

    // Non-existent report
    let app = routes::create_router(state.clone());
    let non_existent_report_id = Uuid::new_v4();
    let req = Request::builder()
        .method("POST")
        .uri(format!("/reports/{}/resolve", non_existent_report_id))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("status=resolved"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Non-existent user role update
    let app = routes::create_router(state);
    let non_existent_user_id = Uuid::new_v4();
    let req = Request::builder()
        .method("POST")
        .uri(format!("/users/{}/role", non_existent_user_id))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("role=author"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
