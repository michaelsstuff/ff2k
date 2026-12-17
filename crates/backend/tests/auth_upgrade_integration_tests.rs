use axum::{
    body::Body,
    http::{Request, StatusCode},
    routing::{get, post},
    Json, Router,
};
use backend::{
    routes,
    services::{
        auth_service::{self, RegisterOutcome, VerifyEmailOutcome},
        oauth_service::{self, OAuthCallbackOutcome, OAuthMode},
        user_service::{self, UpdateUserParams},
    },
    state::AppState,
};
use chrono::NaiveDate;
use deadpool_redis::{redis::AsyncCommands, Config as RedisConfig, Runtime};
use shared::{
    config::AppConfig,
    crypto::hash_identity_peppered,
    models::{AuthProvider, LoginRequest, OAuthCompleteRequest, RegisterRequest},
    queue::REDIS_JOB_QUEUE,
    AppError, BackgroundJob, BlobStorageClient,
};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

async fn setup_state() -> Option<AppState> {
    let mut config = AppConfig::load_from_env().ok()?;
    config.hibp_enabled = false;
    config.require_email_verification = true;
    config.smtp_host = None;

    let db = match PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(2))
        .connect(&config.database_url)
        .await
    {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!("Skipping auth integration test; DB not available: {:?}", e);
            return None;
        }
    };

    if let Err(e) = sqlx::migrate!("../../migrations").run(&db).await {
        eprintln!("Migration error: {:?}", e);
        return None;
    }

    let redis = match RedisConfig::from_url(&config.redis_url).create_pool(Some(Runtime::Tokio1)) {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!(
                "Skipping auth integration test; Redis not available: {:?}",
                e
            );
            return None;
        }
    };

    // Confirm Redis responds
    let mut conn = match redis.get().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Skipping auth integration test; Redis unreachable: {:?}", e);
            return None;
        }
    };
    let pong: Result<String, _> = deadpool_redis::redis::cmd("PING")
        .query_async(&mut conn)
        .await;
    if pong.is_err() {
        return None;
    }

    let storage = BlobStorageClient::new(&config).await;
    Some(AppState::new(db, redis, config, storage))
}

async fn pop_latest_email_url(state: &AppState, recipient: &str) -> Option<String> {
    let mut conn = state.redis().get().await.ok()?;
    let items: Vec<String> = conn.lrange(REDIS_JOB_QUEUE, -20, -1).await.ok()?;
    for raw in items.into_iter().rev() {
        if let Ok(BackgroundJob::SendTransactionalEmail { to_email, kind, .. }) =
            serde_json::from_str::<BackgroundJob>(&raw)
        {
            if to_email.eq_ignore_ascii_case(recipient) {
                return Some(match kind {
                    shared::mailer::TransactionalEmailKind::VerifyEmail { verify_url, .. } => {
                        verify_url
                    }
                    shared::mailer::TransactionalEmailKind::ResetPassword { reset_url, .. } => {
                        reset_url
                    }
                    shared::mailer::TransactionalEmailKind::VerifyEmailChange {
                        verify_url,
                        ..
                    } => verify_url,
                });
            }
        }
    }
    None
}

fn extract_token_param(url: &str) -> String {
    url.split("token=").nth(1).unwrap_or("").to_string()
}

#[tokio::test]
async fn test_email_verification_hard_gate_and_password_reset_lifecycle() {
    let Some(state) = setup_state().await else {
        return;
    };

    let suffix = Uuid::new_v4().simple().to_string();
    let username = format!("vuser_{}", &suffix[..8]);
    let email = format!("vuser_{}@example.com", &suffix[..8]);
    let password = "StrongUniquePassword!99";

    // 1. Register -> pending verification (no session issued yet)
    let outcome = auth_service::register_user(
        &state,
        RegisterRequest {
            username: username.clone(),
            email: email.clone(),
            password: password.to_string(),
            date_of_birth: NaiveDate::from_ymd_opt(1996, 5, 10).unwrap(),
            country_code: Some("DE".to_string()),
            next: None,
        },
        None,
        Some("https://test.ff2k.net"),
    )
    .await
    .expect("registration should succeed");

    let user_id = match outcome {
        RegisterOutcome::VerificationPending(p) => {
            assert!(p.verification_required);
            assert_eq!(p.email, email);
            p.user_id
        }
        RegisterOutcome::VerifiedSession(_) => {
            panic!("Expected VerificationPending under hard gate")
        }
    };

    // 2. Hard gate: login with correct password must fail with EmailVerificationRequired
    let login_err = auth_service::login_user(
        &state,
        LoginRequest {
            email_or_username: email.clone(),
            password: password.to_string(),
            next: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(login_err, AppError::EmailVerificationRequired),
        "Expected EmailVerificationRequired, got {:?}",
        login_err
    );

    // 3. Extract verification token from Redis email job
    let verify_url = pop_latest_email_url(&state, &email)
        .await
        .expect("verification email job should be queued");
    assert!(verify_url.starts_with("https://test.ff2k.net/verify-email?token="));
    let raw_token = extract_token_param(&verify_url);

    // 4. Preview must succeed without consuming token (scanner-safe)
    let preview = auth_service::preview_action_token(&state, &raw_token, &["email_verification"])
        .await
        .expect("preview should succeed");
    assert_eq!(preview.username, username);
    assert_eq!(preview.target_email, email);

    // 5. Consume verification token -> creates session & marks user verified
    let verified = auth_service::consume_email_verification_token(&state, &raw_token)
        .await
        .expect("token verification should succeed");
    let first_session_id = match verified {
        VerifyEmailOutcome::AccountVerified(auth) => {
            assert_eq!(auth.user_id, user_id);
            auth.session_id
        }
        other => panic!("Expected AccountVerified, got {:?}", other),
    };

    // Reusing the same token must fail
    assert!(
        auth_service::consume_email_verification_token(&state, &raw_token)
            .await
            .is_err()
    );

    // 6. Standard login now succeeds
    let login_res = auth_service::login_user(
        &state,
        LoginRequest {
            email_or_username: username.clone(),
            password: password.to_string(),
            next: None,
        },
    )
    .await
    .expect("verified user should be able to log in");
    assert_eq!(login_res.user_id, user_id);

    // 7. Forgot password -> reset password revokes all existing sessions
    auth_service::request_password_reset(
        &state,
        &email,
        Some("198.51.100.0/24"),
        Some("https://test.ff2k.net"),
    )
    .await
    .expect("password reset request should succeed");

    let reset_url = pop_latest_email_url(&state, &email)
        .await
        .expect("reset email job should be queued");
    assert!(reset_url.starts_with("https://test.ff2k.net/reset-password?token="));
    let reset_token = extract_token_param(&reset_url);

    let new_password = "AnotherStrongPassword!2026";
    auth_service::reset_password_with_token(&state, &reset_token, new_password)
        .await
        .expect("password reset should succeed");

    // Previous sessions must be revoked in Redis
    let mut conn = state.redis().get().await.unwrap();
    let old_sess_1: Option<String> = conn
        .get(format!("session:{}", first_session_id))
        .await
        .unwrap();
    let old_sess_2: Option<String> = conn
        .get(format!("session:{}", login_res.session_id))
        .await
        .unwrap();
    assert!(old_sess_1.is_none(), "Old session 1 should be revoked");
    assert!(old_sess_2.is_none(), "Old session 2 should be revoked");

    // Old password rejected, new password accepted
    assert!(auth_service::login_user(
        &state,
        LoginRequest {
            email_or_username: email.clone(),
            password: password.to_string(),
            next: None,
        },
    )
    .await
    .is_err());

    let new_login = auth_service::login_user(
        &state,
        LoginRequest {
            email_or_username: email.clone(),
            password: new_password.to_string(),
            next: None,
        },
    )
    .await
    .expect("login with new password should succeed");
    assert_eq!(new_login.user_id, user_id);

    // 8. Email change from profile stays pending until confirmed
    let changed_email = format!("changed_{}@example.com", &suffix[..8]);
    let update_out = user_service::update_user_profile(
        &state,
        user_id,
        UpdateUserParams {
            email: Some(changed_email.clone()),
            base_url: Some("https://test.ff2k.net".to_string()),
            ..Default::default()
        },
    )
    .await
    .expect("profile update should succeed");
    assert_eq!(
        update_out.email_change_pending.as_deref(),
        Some(changed_email.as_str())
    );
    assert_eq!(update_out.user.email.as_deref(), Some(email.as_str()));

    let change_url = pop_latest_email_url(&state, &changed_email)
        .await
        .expect("email change confirmation should be queued");
    let change_token = extract_token_param(&change_url);
    let change_res = auth_service::consume_email_verification_token(&state, &change_token)
        .await
        .expect("email change confirmation should succeed");
    assert!(matches!(
        change_res,
        VerifyEmailOutcome::EmailChanged { ref new_email, .. } if new_email == &changed_email
    ));

    let refreshed = user_service::get_user_by_id(&state, user_id).await.unwrap();
    assert_eq!(refreshed.email.as_deref(), Some(changed_email.as_str()));
    assert!(refreshed.is_email_verified());

    // Cleanup
    let _ = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id)
        .execute(state.db())
        .await;
}

#[tokio::test]
async fn test_oauth_google_onboarding_auto_linking_and_unlink_guard() {
    let Some(base_state) = setup_state().await else {
        return;
    };

    // Generate an ephemeral P-256 EC keypair for a mock OIDC JWKS & token server
    // using OpenSSL CLI if available, or skip if openssl is absent.
    let tmp_dir = std::env::temp_dir().join(format!("ff2k_oidc_test_{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let priv_path = tmp_dir.join("key.pem");
    let pub_path = tmp_dir.join("pub.pem");

    let gen_ok = std::process::Command::new("openssl")
        .args([
            "genpkey",
            "-algorithm",
            "EC",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-out",
            priv_path.to_str().unwrap(),
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !gen_ok {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return;
    }

    // Extract uncompressed EC public key coordinates (x, y) via openssl pkey -pubout -outform DER
    let _ = std::process::Command::new("openssl")
        .args([
            "pkey",
            "-in",
            priv_path.to_str().unwrap(),
            "-pubout",
            "-outform",
            "DER",
            "-out",
            pub_path.to_str().unwrap(),
        ])
        .status();

    let priv_pem = std::fs::read_to_string(&priv_path).unwrap();
    let pub_der = std::fs::read(&pub_path).unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);

    // Uncompressed P-256 point is the final 65 bytes of SubjectPublicKeyInfo DER (0x04 || X(32) || Y(32))
    let point = &pub_der[pub_der.len() - 65..];
    assert_eq!(point[0], 0x04);
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let x_b64 = URL_SAFE_NO_PAD.encode(&point[1..33]);
    let y_b64 = URL_SAFE_NO_PAD.encode(&point[33..65]);

    let jwks_json = serde_json::json!({
        "keys": [{
            "kty": "EC",
            "crv": "P-256",
            "kid": "test-es256-kid",
            "use": "sig",
            "alg": "ES256",
            "x": x_b64,
            "y": y_b64
        }]
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let issuer = format!("http://{}", addr);
    let client_id = "mock-google-client-id";

    // Shared mutable test token claims controlled per step
    let current_id_token = std::sync::Arc::new(tokio::sync::RwLock::new(String::new()));
    let token_slot = current_id_token.clone();
    let jwks_clone = jwks_json.clone();

    let mock_oidc = Router::new()
        .route(
            "/jwks",
            get(move || {
                let jwks = jwks_clone.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/token",
            post(move || {
                let slot = token_slot.clone();
                async move {
                    let id_token = slot.read().await.clone();
                    Json(serde_json::json!({ "id_token": id_token, "access_token": "mock" }))
                }
            }),
        );

    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_oidc).await;
    });

    let mut config = base_state.config().clone();
    config.google_oauth_client_id = Some(client_id.to_string());
    config.google_oauth_client_secret = Some("mock-secret".to_string());
    config.google_oauth_auth_url = format!("{}/auth", issuer);
    config.google_oauth_token_url = format!("{}/token", issuer);
    config.google_oauth_jwks_url = format!("{}/jwks", issuer);
    config.google_oauth_issuer = issuer.clone();
    config.apple_domain_association_txt = Some("apple-domain-verification-token-123".to_string());

    let state = AppState::new(
        base_state.db().clone(),
        base_state.redis().clone(),
        config,
        base_state.storage().clone(),
    );

    let sign_id_token = |sub: &str, email: &str, verified: bool, nonce: &str| -> String {
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::ES256);
        header.kid = Some("test-es256-kid".to_string());
        let claims = serde_json::json!({
            "iss": issuer,
            "aud": client_id,
            "sub": sub,
            "email": email,
            "email_verified": verified,
            "nonce": nonce,
            "name": "OAuth Reader",
            "exp": chrono::Utc::now().timestamp() + 300,
            "iat": chrono::Utc::now().timestamp(),
        });
        let enc_key = jsonwebtoken::EncodingKey::from_ec_pem(priv_pem.as_bytes()).unwrap();
        jsonwebtoken::encode(&header, &claims, &enc_key).unwrap()
    };

    // 1. Brand-new Google user -> NeedsCompletion -> complete_oauth_registration -> Unlink guard rejects sole method
    let suffix = Uuid::new_v4().simple().to_string();
    let sub_new = format!("google-sub-{}", &suffix[..10]);
    let email_new = format!("oauth_{}@example.com", &suffix[..8]);
    let start = oauth_service::start_oauth_flow(
        &state,
        AuthProvider::Google,
        OAuthMode::Login,
        Some("/search".to_string()),
        "http://localhost:3000",
    )
    .await
    .unwrap();

    let state_param = start
        .authorize_url
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    let nonce_param = start
        .authorize_url
        .split("nonce=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();

    *current_id_token.write().await = sign_id_token(&sub_new, &email_new, true, nonce_param);

    let cb = oauth_service::handle_google_callback(
        &state,
        "mock-code",
        state_param,
        Some(&start.browser_binding_cookie_value),
    )
    .await
    .expect("google callback should succeed");

    let pending_token = match cb {
        OAuthCallbackOutcome::NeedsCompletion { pending_token } => pending_token,
        other => panic!("Expected NeedsCompletion, got {:?}", other),
    };

    let (auth_res, next_opt) = oauth_service::complete_oauth_registration(
        &state,
        &pending_token,
        OAuthCompleteRequest {
            username: format!("oauth_user_{}", &suffix[..6]),
            date_of_birth: NaiveDate::from_ymd_opt(1998, 3, 15).unwrap(),
            country_code: Some("US".to_string()),
        },
        None,
    )
    .await
    .expect("oauth completion should succeed");
    assert_eq!(next_opt.as_deref(), Some("/search"));

    // Unlinking sole login method (Google with no password) must be rejected
    assert!(
        user_service::unlink_oauth_identity(&state, auth_res.user_id, AuthProvider::Google)
            .await
            .is_err()
    );

    // Setting a password via profile upserts 'email' identity, allowing Google to be unlinked
    user_service::update_user_profile(
        &state,
        auth_res.user_id,
        UpdateUserParams {
            new_password: Some("BackupPassword!2026".to_string()),
            ..Default::default()
        },
    )
    .await
    .expect("setting backup password should succeed");

    user_service::unlink_oauth_identity(&state, auth_res.user_id, AuthProvider::Google)
        .await
        .expect("unlinking google should now succeed");

    // 2. Unverified existing email user -> Google auto-link MUST be rejected (prevents pre-hijacking)
    let unverified_email = format!("unver_{}@example.com", &suffix[..8]);
    let unverified_uid = match auth_service::register_user(
        &state,
        RegisterRequest {
            username: format!("unver_{}", &suffix[..6]),
            email: unverified_email.clone(),
            password: "UnverifiedPassword!99".to_string(),
            date_of_birth: NaiveDate::from_ymd_opt(1995, 1, 1).unwrap(),
            country_code: Some("US".to_string()),
            next: None,
        },
        None,
        None,
    )
    .await
    .unwrap()
    {
        RegisterOutcome::VerificationPending(p) => p.user_id,
        _ => panic!("expected pending"),
    };

    let start2 = oauth_service::start_oauth_flow(
        &state,
        AuthProvider::Google,
        OAuthMode::Login,
        None,
        "http://localhost:3000",
    )
    .await
    .unwrap();
    let state2 = start2
        .authorize_url
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    let nonce2 = start2
        .authorize_url
        .split("nonce=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    let sub_unver = format!("google-unver-{}", &suffix[..8]);
    *current_id_token.write().await = sign_id_token(&sub_unver, &unverified_email, true, nonce2);

    let err_unver = oauth_service::handle_google_callback(
        &state,
        "mock-code",
        state2,
        Some(&start2.browser_binding_cookie_value),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err_unver, AppError::Forbidden(_)),
        "Expected Forbidden on unverified auto-link, got {:?}",
        err_unver
    );

    // 3. Once the existing account IS verified, Google auto-links cleanly
    sqlx::query("UPDATE users SET email_verified_at = NOW() WHERE id = $1")
        .bind(unverified_uid)
        .execute(state.db())
        .await
        .unwrap();

    let start3 = oauth_service::start_oauth_flow(
        &state,
        AuthProvider::Google,
        OAuthMode::Login,
        None,
        "http://localhost:3000",
    )
    .await
    .unwrap();
    let state3 = start3
        .authorize_url
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    let nonce3 = start3
        .authorize_url
        .split("nonce=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    *current_id_token.write().await = sign_id_token(&sub_unver, &unverified_email, true, nonce3);

    let linked_cb = oauth_service::handle_google_callback(
        &state,
        "mock-code",
        state3,
        Some(&start3.browser_binding_cookie_value),
    )
    .await
    .expect("verified existing account should auto-link");
    match linked_cb {
        OAuthCallbackOutcome::LoggedIn { auth, .. } => assert_eq!(auth.user_id, unverified_uid),
        other => panic!("Expected LoggedIn, got {:?}", other),
    }

    // 4. Banned provider sub is rejected
    let banned_sub = format!("banned-sub-{}", &suffix[..8]);
    let banned_hash = hash_identity_peppered(&banned_sub, &state.config().pepper_secret);
    sqlx::query(
        "INSERT INTO banned_identity_hashes (identity_hash, reason) VALUES ($1, 'test ban') ON CONFLICT DO NOTHING",
    )
    .bind(&banned_hash)
    .execute(state.db())
    .await
    .unwrap();

    let start4 = oauth_service::start_oauth_flow(
        &state,
        AuthProvider::Google,
        OAuthMode::Login,
        None,
        "http://localhost:3000",
    )
    .await
    .unwrap();
    let state4 = start4
        .authorize_url
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    let nonce4 = start4
        .authorize_url
        .split("nonce=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    *current_id_token.write().await =
        sign_id_token(&banned_sub, "banned_oauth@example.com", true, nonce4);
    let err_ban = oauth_service::handle_google_callback(
        &state,
        "mock-code",
        state4,
        Some(&start4.browser_binding_cookie_value),
    )
    .await
    .unwrap_err();
    assert!(matches!(err_ban, AppError::BannedRegistration));

    // 5. Verify /.well-known/apple-developer-domain-association.txt route
    let app = routes::create_router(state.clone());
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/.well-known/apple-developer-domain-association.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&body).unwrap(),
        "apple-domain-verification-token-123"
    );

    // Cleanup
    let _ = sqlx::query("DELETE FROM banned_identity_hashes WHERE identity_hash = $1")
        .bind(&banned_hash)
        .execute(state.db())
        .await;
    let _ = sqlx::query("DELETE FROM users WHERE id = ANY($1)")
        .bind(vec![auth_res.user_id, unverified_uid])
        .execute(state.db())
        .await;
}
