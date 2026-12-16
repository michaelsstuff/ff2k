use crate::state::AppState;
use deadpool_redis::redis::AsyncCommands;
use shared::{crypto::hibp_k_anonymity_split, AppError, AppResult};

const HIBP_CACHE_TTL_SECONDS: u64 = 86_400; // 24 hours

/// Parses the HaveIBeenPwned k-anonymity range API response body and looks for the 35-character suffix.
/// Returns the breach count, or 0 if not present or if marked as a padded dummy entry (`count == 0`).
pub fn find_pwned_suffix_count(range_body: &str, suffix: &str) -> u64 {
    for line in range_body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some((line_suffix, count_str)) = trimmed.split_once(':') {
            if line_suffix.eq_ignore_ascii_case(suffix) {
                return count_str.trim().parse::<u64>().unwrap_or(0);
            }
        }
    }

    0
}

/// Checks whether a given password has been compromised according to HaveIBeenPwned.
/// Uses the k-Anonymity model: only the first 5 characters of the SHA-1 hash are sent.
/// Results are cached in Redis for 24 hours. Fails open on network/service errors.
pub async fn check_password_pwned(state: &AppState, password: &str) -> AppResult<()> {
    if !state.config().hibp_enabled {
        return Ok(());
    }

    let (prefix, suffix) = hibp_k_anonymity_split(password);
    let cache_key = format!("hibp:range:{}", prefix);

    // 1. Check Redis cache first (connection is immediately returned to the pool)
    let cached_body: Option<String> = match state.redis().get().await {
        Ok(mut conn) => conn.get(&cache_key).await.unwrap_or(None),
        Err(e) => {
            tracing::warn!(
                "Failed to obtain Redis connection for HIBP cache check: {:?}",
                e
            );
            None
        }
    };

    let body = match cached_body {
        Some(b) => b,
        None => {
            let url = format!("{}/range/{}", state.config().hibp_api_base_url, prefix);
            let resp = match state
                .http_client()
                .get(&url)
                .header("Add-Padding", "true")
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!("HIBP range API request failed (failing open): {:?}", e);
                    return Ok(());
                }
            };

            if resp.status() != reqwest::StatusCode::OK {
                tracing::warn!(
                    "HIBP range API returned non-200 status {} (failing open)",
                    resp.status()
                );
                return Ok(());
            }

            let text = match resp.text().await {
                Ok(t) => t,
                Err(e) => {
                    tracing::warn!("Failed to read HIBP response body (failing open): {:?}", e);
                    return Ok(());
                }
            };

            // Only cache valid non-empty range responses that contain ':' lines
            if text.contains(':') {
                if let Ok(mut conn) = state.redis().get().await {
                    let _: Result<(), _> =
                        conn.set_ex(&cache_key, &text, HIBP_CACHE_TTL_SECONDS).await;
                }
            }

            text
        }
    };

    let count = find_pwned_suffix_count(&body, &suffix);
    if count >= 1 {
        return Err(AppError::ValidationError(
            "This password has appeared in a known data breach and cannot be used. Please choose a different password.".to_string(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_pwned_suffix_count_matching() {
        let sample_response = "\
0018A45C4D1DEF81644B54AB7F969B88D65:1\r\n\
1E4C9B93F3F0682250B6CF8331B7EE68FD8:3303003\r\n\
0038827A3A6B4E54CE15EF5A34493390B99:0\r\n\
";
        // Matching suffix with positive count
        assert_eq!(
            find_pwned_suffix_count(sample_response, "1E4C9B93F3F0682250B6CF8331B7EE68FD8"),
            3303003
        );

        // Case-insensitive matching
        assert_eq!(
            find_pwned_suffix_count(sample_response, "1e4c9b93f3f0682250b6cf8331b7ee68fd8"),
            3303003
        );

        // Matching suffix but padded dummy entry (count == 0)
        assert_eq!(
            find_pwned_suffix_count(sample_response, "0038827A3A6B4E54CE15EF5A34493390B99"),
            0
        );

        // Non-existent suffix
        assert_eq!(
            find_pwned_suffix_count(sample_response, "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF"),
            0
        );
    }

    #[test]
    fn test_find_pwned_suffix_count_empty_and_malformed() {
        assert_eq!(
            find_pwned_suffix_count("", "1E4C9B93F3F0682250B6CF8331B7EE68FD8"),
            0
        );
        let malformed = "INVALID_LINE\r\nANOTHER_LINE_WITHOUT_COLON\r\nSUFFIX:NaN\r\n";
        assert_eq!(find_pwned_suffix_count(malformed, "SUFFIX"), 0);
    }

    #[tokio::test]
    async fn test_check_password_pwned_mock_server() {
        use axum::{routing::get, Router};
        use deadpool_redis::{Config as RedisConfig, Runtime};
        use shared::{config::AppConfig, BlobStorageClient};

        let mock_app = Router::new().route(
            "/range/:prefix",
            get(|axum::extract::Path(prefix): axum::extract::Path<String>| async move {
                if prefix == "5BAA6" {
                    // "password" -> 1E4C9B93F3F0682250B6CF8331B7EE68FD8 with count 3303003
                    (
                        axum::http::StatusCode::OK,
                        "0018A45C4D1DEF81644B54AB7F969B88D65:1\r\n1E4C9B93F3F0682250B6CF8331B7EE68FD8:3303003\r\n",
                    )
                } else if prefix == "00000" {
                    // Only padded dummy entries
                    (
                        axum::http::StatusCode::OK,
                        "11111111111111111111111111111111111:0\r\n",
                    )
                } else if prefix == "FA110" {
                    // Simulated 500 error for fail-open test
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        "Internal Server Error",
                    )
                } else {
                    (axum::http::StatusCode::OK, "")
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });

        let config = AppConfig {
            database_url: "postgres://postgres:postgres@localhost:5432/dummy".to_string(),
            redis_url: "redis://127.0.0.1:6379".to_string(),
            server_host: "127.0.0.1".to_string(),
            server_port: 3000,
            base_url: "http://localhost:3000".to_string(),
            pepper_secret: "pepper".to_string(),
            session_secret: "session".to_string(),
            edge_hmac_secret: "edge".to_string(),
            s3_endpoint: None,
            s3_external_endpoint: None,
            s3_bucket: "dummy".to_string(),
            s3_region: "us-east-1".to_string(),
            s3_access_key: "dummy".to_string(),
            s3_secret_key: "dummy".to_string(),
            hibp_enabled: true,
            hibp_api_base_url: format!("http://{}", addr),
            hibp_timeout_ms: 1000,
            helpdesk_api_url: None,
            helpdesk_api_token: None,
            turnstile_site_key: None,
            turnstile_secret_key: None,
            turnstile_verify_url: "https://challenges.cloudflare.com/turnstile/v0/siteverify"
                .to_string(),
            embedding_service_url: None,
            embedding_model: "intfloat/multilingual-e5-small".to_string(),
            embedding_timeout_ms: 15000,
        };

        let db = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://postgres:postgres@localhost:5432/dummy")
            .unwrap();
        let redis = RedisConfig::from_url(&config.redis_url)
            .create_pool(Some(Runtime::Tokio1))
            .unwrap();
        let storage = BlobStorageClient::new(&config).await;
        let state = AppState::new(db, redis, config.clone(), storage);

        // 1. Breached password should be rejected
        let res = check_password_pwned(&state, "password").await;
        assert!(res.is_err());
        match res.unwrap_err() {
            AppError::ValidationError(msg) => {
                assert!(msg.contains("known data breach"));
            }
            other => panic!("Expected ValidationError, got {:?}", other),
        }

        // 2. Clean password not in range should pass
        let res_clean = check_password_pwned(&state, "UltraUniquePasswordXYZ987654321").await;
        assert!(res_clean.is_ok());

        // 3. When HIBP is disabled, even breached passwords return Ok
        let mut disabled_config = config.clone();
        disabled_config.hibp_enabled = false;
        let disabled_state = AppState::new(
            state.db().clone(),
            state.redis().clone(),
            disabled_config,
            state.storage().clone(),
        );
        assert!(check_password_pwned(&disabled_state, "password")
            .await
            .is_ok());

        // 4. Server error (500 / 404) fails open (use distinct password to bypass 5BAA6 cache)
        let mut server_err_config = config.clone();
        server_err_config.hibp_api_base_url = format!("http://{}/range_error", addr);
        let server_err_state = AppState::new(
            state.db().clone(),
            state.redis().clone(),
            server_err_config,
            state.storage().clone(),
        );
        assert!(
            check_password_pwned(&server_err_state, "server_error_test_pwd")
                .await
                .is_ok()
        );

        // 5. Unreachable server (invalid port) fails open
        let mut unreachable_config = config.clone();
        unreachable_config.hibp_api_base_url = "http://127.0.0.1:1".to_string();
        unreachable_config.hibp_timeout_ms = 50;
        let unreachable_state = AppState::new(
            state.db().clone(),
            state.redis().clone(),
            unreachable_config,
            state.storage().clone(),
        );
        assert!(
            check_password_pwned(&unreachable_state, "unreachable_test_pwd")
                .await
                .is_ok()
        );
    }
}
