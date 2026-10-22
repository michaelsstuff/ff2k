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

    let reader_email = format!("regular_reader_{}@ff2k.local", Uuid::new_v4().simple());
    let username = format!("reader_{}", &Uuid::new_v4().to_string()[..6]);

    let _ = sqlx::query(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'reader', '1995-05-05', 'active')",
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
async fn test_user_role_update_ban_and_unban_lifecycle_with_audit_logs() {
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
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'reader', '1992-02-02', 'active') RETURNING id",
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

    // Verify role_change audit log entry was written
    let role_audit_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM moderation_audit_logs WHERE target_user_id = $1 AND action_type = 'role_change')",
    )
    .bind(target_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(role_audit_exists);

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

    // 3. Revert/override the ban via POST /users/:id/unban
    let app = routes::create_router(state.clone());
    let req = Request::builder()
        .method("POST")
        .uri(format!("/users/{}/unban", target_id))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .body(Body::from("reason=Appeal+granted+by+senior+admin"))
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let restored_status: String =
        sqlx::query_scalar("SELECT status::text FROM users WHERE id = $1")
            .bind(target_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(restored_status, "active");

    let ban_hash_after_unban: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = $1)",
    )
    .bind(&ban_hash)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(!ban_hash_after_unban);

    let unban_audit_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM moderation_audit_logs WHERE target_user_id = $1 AND action_type = 'unban_user')",
    )
    .bind(target_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(unban_audit_exists);
}

#[tokio::test]
async fn test_webhook_resolve_report_dismiss_and_quarantine_macros() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;
    config.webhook_hmac_secret = "test_zammad_webhook_secret_key".to_string();

    // Create a staff moderator account
    let mod_email = format!("mod_triage_{}@ff2k.local", Uuid::new_v4().simple());
    let mod_username = format!("mod_{}", &Uuid::new_v4().to_string()[..6]);
    let mod_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'moderator', '1990-01-01', 'active') RETURNING id",
    )
    .bind(&mod_username)
    .bind(&mod_email)
    .fetch_one(&db)
    .await
    .unwrap();

    // Create an author and a reporter
    let author_email = format!("author_{}@ff2k.local", Uuid::new_v4().simple());
    let author_username = format!("author_{}", &Uuid::new_v4().to_string()[..6]);
    let author_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'author', '1993-03-03', 'active') RETURNING id",
    )
    .bind(&author_username)
    .bind(&author_email)
    .fetch_one(&db)
    .await
    .unwrap();

    let reporter_email = format!("reporter_{}@ff2k.local", Uuid::new_v4().simple());
    let reporter_username = format!("rep_{}", &Uuid::new_v4().to_string()[..6]);
    let reporter_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'reader', '1996-06-06', 'active') RETURNING id",
    )
    .bind(&reporter_username)
    .bind(&reporter_email)
    .fetch_one(&db)
    .await
    .unwrap();

    // Create a published work owned by the author
    let work_id = Uuid::new_v4();
    let work_slug = format!("reported-work-{}", &work_id.simple().to_string()[..8]);
    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, status) VALUES ($1, 'Reported Story', $2, 'Summary', 'general', 'published')",
    )
    .bind(work_id)
    .bind(&work_slug)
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

    // Create two user_reports: Report 1 (to be dismissed) and Report 2 (to be quarantined)
    let report1_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO user_reports (reporter_id, target_type, target_entity_id, category, details, content_snapshot, status)
        VALUES ($1, 'work', $2, 'spam', 'Looks like spam', 'Snapshot 1', 'open')
        RETURNING id
        "#,
    )
    .bind(reporter_id)
    .bind(work_id)
    .fetch_one(&db)
    .await
    .unwrap();

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db.clone(), redis, config.clone());

    // 1. Test missing signature is rejected with 401
    let app = routes::create_router(state.clone());
    let unsigned_req = Request::builder()
        .method("POST")
        .uri("/api/admin/webhooks/resolve-report")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"action":"dismiss_report"}"#))
        .unwrap();
    let resp = app.oneshot(unsigned_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Execute False Claim / Dismiss Macro via HMAC-signed webhook
    let dismiss_payload = serde_json::json!({
        "report_id": report1_id,
        "agent_email": mod_email,
        "action": "dismiss_report",
        "reason": "False claim: content complies with community guidelines",
        "ticket_reference": "ZAMMAD-1001"
    })
    .to_string();
    let dismiss_sig = shared::crypto::sign_webhook_payload(
        dismiss_payload.as_bytes(),
        &config.webhook_hmac_secret,
    );

    let app = routes::create_router(state.clone());
    let dismiss_req = Request::builder()
        .method("POST")
        .uri("/api/admin/webhooks/resolve-report")
        .header("content-type", "application/json")
        .header("x-helpdesk-signature", format!("sha256={}", dismiss_sig))
        .body(Body::from(dismiss_payload))
        .unwrap();

    let resp = app.oneshot(dismiss_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let report1_status: String =
        sqlx::query_scalar("SELECT status::text FROM user_reports WHERE id = $1")
            .bind(report1_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(report1_status, "dismissed");

    // 3. Create Report 2 on the work and execute Content Removal (Quarantine) Macro
    let report2_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO user_reports (reporter_id, target_type, target_entity_id, category, details, content_snapshot, status)
        VALUES ($1, 'work', $2, 'plagiarism', 'Plagiarized work', 'Snapshot 2', 'open')
        RETURNING id
        "#,
    )
    .bind(reporter_id)
    .bind(work_id)
    .fetch_one(&db)
    .await
    .unwrap();

    let quarantine_payload = serde_json::json!({
        "report_id": report2_id,
        "agent_email": mod_email,
        "action": "quarantine_work",
        "reason": "Confirmed plagiarism violation",
        "ticket_reference": "https://helpdesk.ff2k.net/tickets/1002"
    })
    .to_string();
    let quarantine_sig = shared::crypto::sign_webhook_payload(
        quarantine_payload.as_bytes(),
        &config.webhook_hmac_secret,
    );

    let app = routes::create_router(state.clone());
    let quarantine_req = Request::builder()
        .method("POST")
        .uri("/api/admin/webhooks/resolve-report")
        .header("content-type", "application/json")
        .header("x-helpdesk-signature", quarantine_sig)
        .body(Body::from(quarantine_payload))
        .unwrap();

    let resp = app.oneshot(quarantine_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Work should now be held_for_review, report resolved, author notified, and audit log created
    let work_status: String = sqlx::query_scalar("SELECT status::text FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(work_status, "held_for_review");

    let report2_status: String =
        sqlx::query_scalar("SELECT status::text FROM user_reports WHERE id = $1")
            .bind(report2_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(report2_status, "resolved");

    let notice_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM author_moderation_notices WHERE author_id = $1 AND target_entity_id = $2)",
    )
    .bind(author_id)
    .bind(work_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(notice_exists);

    let audit_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM moderation_audit_logs WHERE actor_id = $1 AND target_entity_id = $2 AND action_type = 'quarantine_work' AND ticket_reference = 'https://helpdesk.ff2k.net/tickets/1002')",
    )
    .bind(mod_id)
    .bind(work_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(audit_exists);

    // 4. Verify append-only immutability on moderation_audit_logs (UPDATE and DELETE must fail)
    let update_err =
        sqlx::query("UPDATE moderation_audit_logs SET reason = 'tampered' WHERE actor_id = $1")
            .bind(mod_id)
            .execute(&db)
            .await;
    assert!(
        update_err.is_err(),
        "moderation_audit_logs must reject UPDATE"
    );

    let delete_err = sqlx::query("DELETE FROM moderation_audit_logs WHERE actor_id = $1")
        .bind(mod_id)
        .execute(&db)
        .await;
    assert!(
        delete_err.is_err(),
        "moderation_audit_logs must reject DELETE"
    );
}

#[tokio::test]
async fn test_webhook_ban_and_nuke_user_macro() {
    let (db, mut config) = match get_test_context().await {
        Some(ctx) => ctx,
        None => return,
    };
    config.dev_mode = true;
    config.webhook_hmac_secret = "test_ban_webhook_secret".to_string();

    let mod_email = format!("mod_banner_{}@ff2k.local", Uuid::new_v4().simple());
    let mod_username = format!("modban_{}", &Uuid::new_v4().to_string()[..6]);
    let _mod_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'moderator', '1990-01-01', 'active') RETURNING id",
    )
    .bind(&mod_username)
    .bind(&mod_email)
    .fetch_one(&db)
    .await
    .unwrap();

    let spammer_email = format!("spammer_{}@ff2k.local", Uuid::new_v4().simple());
    let spammer_username = format!("spam_{}", &Uuid::new_v4().to_string()[..6]);
    let spammer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'author', '1995-01-01', 'active') RETURNING id",
    )
    .bind(&spammer_username)
    .bind(&spammer_email)
    .fetch_one(&db)
    .await
    .unwrap();

    let reporter_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (username, email, role, date_of_birth, status) VALUES ($1, $2, 'reader', '1995-01-01', 'active') RETURNING id",
    )
    .bind(format!("rep2_{}", &Uuid::new_v4().to_string()[..6]))
    .bind(format!("rep2_{}@ff2k.local", Uuid::new_v4().simple()))
    .fetch_one(&db)
    .await
    .unwrap();

    // Create a work and an open report against the spammer's work
    let work_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, status) VALUES ($1, 'Spam Work', $2, 'Buy crypto', 'general', 'published')",
    )
    .bind(work_id)
    .bind(format!("spam-work-{}", &work_id.simple().to_string()[..8]))
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO work_authors (work_id, user_id, is_owner, status) VALUES ($1, $2, TRUE, 'accepted')",
    )
    .bind(work_id)
    .bind(spammer_id)
    .execute(&db)
    .await
    .unwrap();

    let report_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO user_reports (reporter_id, target_type, target_entity_id, category, content_snapshot, status)
        VALUES ($1, 'work', $2, 'spam', 'Buy crypto snapshot', 'open')
        RETURNING id
        "#,
    )
    .bind(reporter_id)
    .bind(work_id)
    .fetch_one(&db)
    .await
    .unwrap();

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(_) => return,
    };

    let state = AdminState::new(db.clone(), redis, config.clone());
    let app = routes::create_router(state);

    let ban_payload = serde_json::json!({
        "target_user_id": spammer_id,
        "agent_email": mod_email,
        "reason": "Ban & Nuke: Automated commercial spam bot",
        "ticket_reference": "ZAMMAD-9999"
    })
    .to_string();
    let ban_sig =
        shared::crypto::sign_webhook_payload(ban_payload.as_bytes(), &config.webhook_hmac_secret);

    let req = Request::builder()
        .method("POST")
        .uri("/api/admin/webhooks/ban-user")
        .header("content-type", "application/json")
        .header("x-helpdesk-signature", ban_sig)
        .body(Body::from(ban_payload))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Verify user is banned, work is quarantined, open report is resolved, and audit log exists
    let user_status: String = sqlx::query_scalar("SELECT status::text FROM users WHERE id = $1")
        .bind(spammer_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(user_status, "banned");

    let work_status: String = sqlx::query_scalar("SELECT status::text FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(work_status, "held_for_review");

    let report_status: String =
        sqlx::query_scalar("SELECT status::text FROM user_reports WHERE id = $1")
            .bind(report_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(report_status, "resolved");

    let ban_audit_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM moderation_audit_logs WHERE target_user_id = $1 AND action_type = 'ban_user' AND ticket_reference = 'ZAMMAD-9999')",
    )
    .bind(spammer_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(ban_audit_exists);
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
        .uri(format!("/users/{}/ban", Uuid::new_v4()))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-mock-email", &admin_email)
        .header("sec-fetch-site", "cross-site")
        .body(Body::from("reason=test"))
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
async fn test_not_found_on_non_existent_user_and_audit_logs_page() {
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

    // Audit logs page renders 200 OK
    let app = routes::create_router(state.clone());
    let req = Request::builder()
        .method("GET")
        .uri("/audit-logs")
        .header("x-mock-email", &admin_email)
        .body(Body::empty())
        .unwrap();

    let response = app.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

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
