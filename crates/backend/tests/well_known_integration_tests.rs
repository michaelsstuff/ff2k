use backend::{routes, state::AppState};
use deadpool_redis::{Config as RedisConfig, Runtime};
use shared::{config::AppConfig, BlobStorageClient};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tower::ServiceExt;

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
async fn test_security_txt_endpoint() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/.well-known/security.txt")
        .header(axum::http::header::HOST, "ff2k.net")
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

    assert!(body_str.contains("Contact: mailto:security@ff2k.net"));
    assert!(body_str.contains("Expires:"));
    assert!(body_str.contains("Encryption: https://ff2k.net/.well-known/pgp-key.txt"));
    assert!(body_str.contains("Canonical: https://ff2k.net/.well-known/security.txt"));
}

#[tokio::test]
async fn test_security_txt_legacy_redirect() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/security.txt")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::PERMANENT_REDIRECT);
    let location = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(location, "/.well-known/security.txt");
}

#[tokio::test]
async fn test_pgp_key_endpoint() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/.well-known/pgp-key.txt")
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

    assert!(body_str.contains("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
    assert!(body_str.contains("-----END PGP PUBLIC KEY BLOCK-----"));
}

#[tokio::test]
async fn test_change_password_redirect() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/.well-known/change-password")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::SEE_OTHER);
    let location = res
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(location, "/profile");
}

#[tokio::test]
async fn test_apple_app_site_association_endpoint() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/.well-known/apple-app-site-association")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);

    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert!(json.get("applinks").is_some());
}

#[tokio::test]
async fn test_assetlinks_endpoint() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/.well-known/assetlinks.json")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);

    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert!(json.is_array());
}

#[tokio::test]
async fn test_traffic_advice_endpoint() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/.well-known/traffic-advice")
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
    assert!(content_type.contains("application/trafficadvice+json"));
}

#[tokio::test]
async fn test_openid_configuration_endpoint() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/.well-known/openid-configuration")
        .header(axum::http::header::HOST, "ff2k.net")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);

    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(json["issuer"], "https://ff2k.net");
    assert_eq!(json["jwks_uri"], "https://ff2k.net/.well-known/jwks.json");
}

#[tokio::test]
async fn test_jwks_endpoint() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    let req = axum::http::Request::builder()
        .uri("/.well-known/jwks.json")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::OK);

    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert!(json["keys"].is_array());
}

#[tokio::test]
async fn test_webfinger_endpoint() {
    let (_, app) = match setup_test_app().await {
        Some(a) => a,
        None => return,
    };

    // 1. Missing resource parameter -> 400 Bad Request
    let req = axum::http::Request::builder()
        .uri("/.well-known/webfinger")
        .body(axum::body::Body::empty())
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), axum::http::StatusCode::BAD_REQUEST);

    // 2. Valid resource parameter -> 200 OK
    let req = axum::http::Request::builder()
        .uri("/.well-known/webfinger?resource=acct:author1@ff2k.net")
        .header(axum::http::header::HOST, "ff2k.net")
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
    assert!(content_type.contains("application/jrd+json"));

    let body_bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(json["subject"], "acct:author1@ff2k.net");
    assert_eq!(json["links"][0]["href"], "https://ff2k.net/users/author1");
}
