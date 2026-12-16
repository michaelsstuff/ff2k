use backend::{routes, state::AppState};
use deadpool_redis::{redis::AsyncCommands, Config as RedisConfig, Runtime};
use shared::{config::AppConfig, BlobStorageClient};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

async fn setup_test_app() -> Option<(AppState, axum::Router)> {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return None,
    };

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

    let _ = sqlx::migrate!("../../migrations").run(&db).await;

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!(
                "Skipping integration test; Redis pool creation failed: {:?}",
                e
            );
            return None;
        }
    };

    let storage = BlobStorageClient::new(&config).await;
    let state = AppState::new(db, redis, config, storage);
    let app = routes::create_router(state.clone());

    Some((state, app))
}

#[tokio::test]
async fn test_robots_txt_explicit_ia_archiver() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/robots.txt")
        .header(axum::http::header::HOST, "localhost:3000")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);

    let content_type = res
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(content_type.contains("text/plain"));

    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let body_str = String::from_utf8(body_bytes.to_vec()).unwrap();

    // Verify ia_archiver is explicitly allowed
    assert!(body_str.contains("User-agent: ia_archiver\nAllow: /"));

    // Verify general crawlers are restricted from sensitive endpoints & search traps
    assert!(body_str.contains("User-agent: *"));
    assert!(body_str.contains("Disallow: /auth/"));
    assert!(body_str.contains("Disallow: /login"));
    assert!(body_str.contains("Disallow: /admin/"));
    assert!(body_str.contains("Disallow: /*?*sort="));
    assert!(body_str.contains("Disallow: /*?*search="));

    // Verify dynamic sitemap link
    assert!(body_str.contains("Sitemap: http://localhost:3000/sitemap.xml"));
}

#[tokio::test]
async fn test_sitemap_index_and_sub_sitemaps() {
    let (state, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    // 1. Create a published test work and an active test user with public list
    let work_slug = format!("sitemap-test-story-{}", Uuid::new_v4().simple());
    let username = format!("sitemap_user_{}", Uuid::new_v4().simple());
    let user_id = Uuid::new_v4();

    let _ = sqlx::query(
        "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, country_code, likes_list_public, reading_list_public) \
         VALUES ($1, $2, $3, 'author'::user_role, '1990-01-01', true, 'US', true, true)"
    )
    .bind(user_id)
    .bind(&username)
    .bind(format!("{}@example.com", username))
    .execute(state.db())
    .await;

    let work_id = Uuid::new_v4();
    let _ = sqlx::query(
        "INSERT INTO works (id, title, slug, summary, rating, language, word_count, status) \
         VALUES ($1, 'Sitemap Story', $2, 'A story summary', 'explicit', 'en', 1200, 'published')",
    )
    .bind(work_id)
    .bind(&work_slug)
    .execute(state.db())
    .await;

    // 2. Test Sitemap Index (/sitemap.xml)
    let req = axum::http::Request::builder()
        .uri("/sitemap.xml")
        .header(axum::http::header::HOST, "localhost:3000")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);

    let content_type = res
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(content_type.contains("application/xml"));

    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let index_xml = String::from_utf8(body_bytes.to_vec()).unwrap();

    assert!(index_xml.contains("<sitemapindex"));
    assert!(index_xml.contains("http://localhost:3000/sitemap-pages.xml"));
    assert!(index_xml.contains("http://localhost:3000/sitemap-works.xml"));
    assert!(index_xml.contains("http://localhost:3000/sitemap-fandoms.xml"));
    assert!(index_xml.contains("http://localhost:3000/sitemap-users.xml"));

    // 3. Test Pages Sitemap (/sitemap-pages.xml)
    let req = axum::http::Request::builder()
        .uri("/sitemap-pages.xml")
        .header(axum::http::header::HOST, "localhost:3000")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let pages_xml = String::from_utf8(body_bytes.to_vec()).unwrap();
    assert!(pages_xml.contains("<urlset"));
    assert!(pages_xml.contains("http://localhost:3000/search"));
    assert!(pages_xml.contains("http://localhost:3000/fandoms"));
    assert!(pages_xml.contains("http://localhost:3000/legal/privacy"));

    // 4. Test Works Sitemap (/sitemap-works.xml)
    let req = axum::http::Request::builder()
        .uri("/sitemap-works.xml")
        .header(axum::http::header::HOST, "localhost:3000")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let works_xml = String::from_utf8(body_bytes.to_vec()).unwrap();
    assert!(works_xml.contains(&format!("http://localhost:3000/works/{}", work_slug)));
    assert!(works_xml.contains("<changefreq>daily</changefreq>"));
    assert!(works_xml.contains("<priority>0.4</priority>"));

    // 5. Test Users Sitemap (/sitemap-users.xml & /sitemap-authors.xml alias)
    let req = axum::http::Request::builder()
        .uri("/sitemap-users.xml")
        .header(axum::http::header::HOST, "localhost:3000")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);
    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let users_xml = String::from_utf8(body_bytes.to_vec()).unwrap();
    assert!(users_xml.contains(&format!("http://localhost:3000/users/{}/likes", username)));
    assert!(users_xml.contains(&format!(
        "http://localhost:3000/users/{}/reading-list",
        username
    )));

    // Test alias /sitemap-authors.xml
    let req_alias = axum::http::Request::builder()
        .uri("/sitemap-authors.xml")
        .header(axum::http::header::HOST, "localhost:3000")
        .body(axum::body::Body::empty())
        .unwrap();
    let res_alias = app.oneshot(req_alias).await.unwrap();
    assert_eq!(res_alias.status(), axum::http::StatusCode::OK);

    // Cleanup
    let _ = sqlx::query("DELETE FROM works WHERE id = $1")
        .bind(work_id)
        .execute(state.db())
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(state.db())
        .await;
}

#[tokio::test]
async fn test_sitemap_redis_caching() {
    let (state, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let cache_key = "sitemap:works:http://localhost:3000";
    let mut redis_conn = state.redis().get().await.unwrap();
    let _: () = redis_conn.del(cache_key).await.unwrap_or(());

    // 1. First call populates cache
    let req = axum::http::Request::builder()
        .uri("/sitemap-works.xml")
        .header(axum::http::header::HOST, "localhost:3000")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);

    // Verify key is now present in Redis and has a TTL
    let cached: Option<String> = redis_conn.get(cache_key).await.unwrap();
    assert!(cached.is_some());
    let ttl: i64 = redis_conn.ttl(cache_key).await.unwrap();
    assert!(ttl > 0 && ttl <= 43200);

    // 2. Second call returns cached content
    let req2 = axum::http::Request::builder()
        .uri("/sitemap-works.xml")
        .header(axum::http::header::HOST, "localhost:3000")
        .body(axum::body::Body::empty())
        .unwrap();

    let res2 = app.oneshot(req2).await.unwrap();
    assert_eq!(res2.status(), axum::http::StatusCode::OK);
    let body_bytes = axum::body::to_bytes(res2.into_body(), usize::MAX)
        .await
        .unwrap();
    let works_xml = String::from_utf8(body_bytes.to_vec()).unwrap();
    assert_eq!(works_xml, cached.unwrap());

    // Cleanup
    let _: () = redis_conn.del(cache_key).await.unwrap_or(());
}
