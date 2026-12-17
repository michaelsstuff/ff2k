use crate::{services::auth_service, state::AppState};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::Utc;
use deadpool_redis::redis::AsyncCommands;
use jsonwebtoken::{
    decode, decode_header, encode, jwk::JwkSet, Algorithm, DecodingKey, EncodingKey, Header,
    Validation,
};
use rand::RngCore;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use shared::{
    config::AppConfig,
    crypto::{generate_secure_token, hash_identity_peppered},
    models::{AuthProvider, AuthResponse, OAuthCompleteRequest, User, UserStatus},
    AppError, AppResult,
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::RwLock;
use uuid::Uuid;
use validator::Validate;

const OAUTH_STATE_TTL_SECONDS: u64 = 600; // 10 minutes
const OAUTH_PENDING_TTL_SECONDS: u64 = 900; // 15 minutes
const JWKS_CACHE_TTL: Duration = Duration::from_secs(3600);

#[derive(Clone, Default)]
pub struct OidcJwksCache {
    client: reqwest::Client,
    entries: Arc<RwLock<HashMap<String, (JwkSet, Instant)>>>,
}

impl OidcJwksCache {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("FF2K-OIDC/0.1")
            .build()
            .unwrap_or_default();
        Self {
            client,
            entries: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn get_decoding_key(&self, jwks_url: &str, kid: &str) -> AppResult<DecodingKey> {
        // Fast path
        {
            let read = self.entries.read().await;
            if let Some((jwks, ts)) = read.get(jwks_url) {
                if ts.elapsed() < JWKS_CACHE_TTL {
                    if let Some(jwk) = jwks.find(kid) {
                        return DecodingKey::from_jwk(jwk).map_err(|e| {
                            AppError::Unauthorized(format!("Invalid provider JWK: {}", e))
                        });
                    }
                }
            }
        }

        // Slow path: refresh JWKS from provider
        let mut write = self.entries.write().await;
        if let Some((jwks, ts)) = write.get(jwks_url) {
            if ts.elapsed() < JWKS_CACHE_TTL {
                if let Some(jwk) = jwks.find(kid) {
                    return DecodingKey::from_jwk(jwk).map_err(|e| {
                        AppError::Unauthorized(format!("Invalid provider JWK: {}", e))
                    });
                }
            }
        }

        let resp = self.client.get(jwks_url).send().await.map_err(|e| {
            AppError::InternalServerError(format!("Failed to fetch OIDC JWKS: {}", e))
        })?;

        if !resp.status().is_success() {
            return Err(AppError::InternalServerError(format!(
                "OIDC JWKS endpoint returned HTTP {}",
                resp.status()
            )));
        }

        let jwks: JwkSet = resp.json().await.map_err(|e| {
            AppError::InternalServerError(format!("Failed to parse OIDC JWKS JSON: {}", e))
        })?;

        let key = jwks
            .find(kid)
            .ok_or_else(|| {
                AppError::Unauthorized(format!("Signing key '{}' not found in provider JWKS", kid))
            })
            .and_then(|jwk| {
                DecodingKey::from_jwk(jwk)
                    .map_err(|e| AppError::Unauthorized(format!("Invalid provider JWK: {}", e)))
            })?;

        write.insert(jwks_url.to_string(), (jwks, Instant::now()));
        Ok(key)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", content = "user_id")]
pub enum OAuthMode {
    Login,
    Link(Uuid),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OAuthStatePayload {
    provider: AuthProvider,
    mode: OAuthMode,
    pkce_verifier: String,
    nonce: String,
    browser_binding_hash: String,
    next: Option<String>,
    redirect_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingOAuthRegistration {
    pub provider: AuthProvider,
    pub provider_sub_id: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub suggested_username: String,
    pub next: Option<String>,
}

#[derive(Debug)]
pub struct OAuthStartResult {
    pub authorize_url: String,
    pub browser_binding_cookie_value: String,
}

#[derive(Debug)]
pub enum OAuthCallbackOutcome {
    LoggedIn {
        auth: AuthResponse,
        redirect_to: String,
        notice: Option<String>,
    },
    Linked {
        provider: AuthProvider,
    },
    NeedsCompletion {
        pending_token: String,
    },
}

#[derive(Debug, Deserialize)]
struct TokenExchangeResponse {
    id_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OidcIdTokenClaims {
    sub: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default, deserialize_with = "deserialize_bool_or_string")]
    email_verified: bool,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Serialize)]
struct AppleClientSecretClaims<'a> {
    iss: &'a str,
    iat: i64,
    exp: i64,
    aud: &'a str,
    sub: &'a str,
}

#[derive(Debug, Deserialize)]
struct AppleUserPayload {
    name: Option<AppleUserName>,
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AppleUserName {
    #[serde(rename = "firstName")]
    first_name: Option<String>,
    #[serde(rename = "lastName")]
    last_name: Option<String>,
}

fn deserialize_bool_or_string<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum BoolOrStr {
        Bool(bool),
        Str(String),
    }

    match Option::<BoolOrStr>::deserialize(deserializer)? {
        Some(BoolOrStr::Bool(b)) => Ok(b),
        Some(BoolOrStr::Str(s)) => Ok(s.eq_ignore_ascii_case("true")),
        None => Ok(false),
    }
}

pub fn generate_pkce_pair() -> (String, String) {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

fn sha256_hex(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

pub fn build_apple_client_secret(config: &AppConfig) -> AppResult<String> {
    let client_id = config
        .apple_oauth_client_id
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("Apple Sign-In is not configured.".to_string()))?;
    let team_id = config
        .apple_oauth_team_id
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("Apple Team ID is not configured.".to_string()))?;
    let key_id = config
        .apple_oauth_key_id
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("Apple Key ID is not configured.".to_string()))?;
    let pem = config
        .apple_oauth_private_key_pem
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("Apple private key is not configured.".to_string()))?;

    let now = Utc::now().timestamp();
    let claims = AppleClientSecretClaims {
        iss: team_id,
        iat: now,
        exp: now + 300,
        aud: &config.apple_oauth_issuer,
        sub: client_id,
    };

    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some(key_id.to_string());

    let encoding_key = EncodingKey::from_ec_pem(pem.as_bytes()).map_err(|e| {
        AppError::InternalServerError(format!("Invalid Apple ES256 private key PEM: {}", e))
    })?;

    encode(&header, &claims, &encoding_key).map_err(|e| {
        AppError::InternalServerError(format!("Failed to sign Apple client_secret JWT: {}", e))
    })
}

pub fn suggest_username(name: Option<&str>, email: Option<&str>) -> String {
    let raw_seed = name
        .filter(|s| !s.trim().is_empty())
        .or_else(|| email.and_then(|e| e.split('@').next()))
        .unwrap_or("reader");

    let cleaned: String = raw_seed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();

    let collapsed = cleaned.trim_matches('_').to_string();
    let truncated: String = collapsed.chars().take(24).collect();
    if truncated.len() >= 3 {
        truncated
    } else {
        format!("reader_{}", &Uuid::new_v4().simple().to_string()[..6])
    }
}

pub async fn start_oauth_flow(
    state: &AppState,
    provider: AuthProvider,
    mode: OAuthMode,
    next: Option<String>,
    base_url: &str,
) -> AppResult<OAuthStartResult> {
    let config = state.config();
    let clean_base = base_url.trim_end_matches('/');

    let (client_id, redirect_uri) = match provider {
        AuthProvider::Google => {
            if !config.google_oauth_enabled() {
                return Err(AppError::BadRequest(
                    "Google Sign-In is not currently enabled.".to_string(),
                ));
            }
            (
                config.google_oauth_client_id.clone().unwrap(),
                format!("{}/auth/google/callback", clean_base),
            )
        }
        AuthProvider::Apple => {
            if !config.apple_oauth_enabled() {
                return Err(AppError::BadRequest(
                    "Apple Sign-In is not currently enabled.".to_string(),
                ));
            }
            (
                config.apple_oauth_client_id.clone().unwrap(),
                format!("{}/auth/apple/callback", clean_base),
            )
        }
        AuthProvider::Email => {
            return Err(AppError::BadRequest(
                "Unsupported OAuth provider".to_string(),
            ));
        }
    };

    let state_token = generate_secure_token(32);
    let nonce = generate_secure_token(32);
    let browser_binding = generate_secure_token(32);
    let (pkce_verifier, pkce_challenge) = generate_pkce_pair();

    let payload = OAuthStatePayload {
        provider,
        mode,
        pkce_verifier,
        nonce: nonce.clone(),
        browser_binding_hash: sha256_hex(&browser_binding),
        next,
        redirect_uri: redirect_uri.clone(),
    };

    let serialized = serde_json::to_string(&payload)
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let redis_key = format!("oauth:state:{}", state_token);
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let _: () = redis_conn
        .set_ex(&redis_key, serialized, OAUTH_STATE_TTL_SECONDS)
        .await
        .map_err(AppError::RedisError)?;

    let authorize_url = match provider {
        AuthProvider::Google => format!(
            "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256",
            config.google_oauth_auth_url,
            urlencoding::encode(&client_id),
            urlencoding::encode(&redirect_uri),
            urlencoding::encode("openid email profile"),
            urlencoding::encode(&state_token),
            urlencoding::encode(&nonce),
            urlencoding::encode(&pkce_challenge),
        ),
        AuthProvider::Apple => format!(
            "{}?response_type=code&response_mode=form_post&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}",
            config.apple_oauth_auth_url,
            urlencoding::encode(&client_id),
            urlencoding::encode(&redirect_uri),
            urlencoding::encode("name email"),
            urlencoding::encode(&state_token),
            urlencoding::encode(&nonce),
        ),
        AuthProvider::Email => unreachable!(),
    };

    Ok(OAuthStartResult {
        authorize_url,
        browser_binding_cookie_value: browser_binding,
    })
}

async fn consume_oauth_state(
    state: &AppState,
    expected_provider: AuthProvider,
    state_token: &str,
    browser_binding_cookie: Option<&str>,
) -> AppResult<OAuthStatePayload> {
    if state_token.trim().is_empty() {
        return Err(AppError::BadRequest(
            "Missing OAuth state parameter.".to_string(),
        ));
    }

    let redis_key = format!("oauth:state:{}", state_token.trim());
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let raw: Option<String> = deadpool_redis::redis::cmd("GETDEL")
        .arg(&redis_key)
        .query_async(&mut redis_conn)
        .await
        .map_err(AppError::RedisError)?;

    let raw = raw.ok_or_else(|| {
        AppError::Unauthorized("OAuth session expired or invalid. Please try again.".to_string())
    })?;

    let payload: OAuthStatePayload = serde_json::from_str(&raw)
        .map_err(|e| AppError::InternalServerError(format!("Corrupt OAuth state: {}", e)))?;

    if payload.provider != expected_provider {
        return Err(AppError::Unauthorized(
            "OAuth provider mismatch.".to_string(),
        ));
    }

    let cookie_val = browser_binding_cookie.ok_or_else(|| {
        AppError::Unauthorized(
            "Missing OAuth verification cookie. Please ensure cookies are enabled and try again."
                .to_string(),
        )
    })?;

    let provided_hash = sha256_hex(cookie_val);
    let matches: bool = provided_hash
        .as_bytes()
        .ct_eq(payload.browser_binding_hash.as_bytes())
        .into();
    if !matches {
        return Err(AppError::Unauthorized(
            "OAuth CSRF verification failed. Please try signing in again.".to_string(),
        ));
    }

    Ok(payload)
}

async fn verify_oidc_id_token(
    state: &AppState,
    id_token: &str,
    jwks_url: &str,
    allowed_issuers: &[&str],
    expected_audience: &str,
    expected_nonce: &str,
) -> AppResult<OidcIdTokenClaims> {
    let header = decode_header(id_token)
        .map_err(|e| AppError::Unauthorized(format!("Malformed OIDC ID token: {}", e)))?;

    let kid = header.kid.ok_or_else(|| {
        AppError::Unauthorized("OIDC ID token header missing key ID (kid)".to_string())
    })?;

    let decoding_key = state.oidc_jwks().get_decoding_key(jwks_url, &kid).await?;

    let mut validation = Validation::new(header.alg);
    if !matches!(
        header.alg,
        Algorithm::RS256 | Algorithm::RS384 | Algorithm::RS512 | Algorithm::ES256
    ) {
        return Err(AppError::Unauthorized(
            "Unsupported OIDC ID token signing algorithm".to_string(),
        ));
    }
    validation.set_audience(&[expected_audience]);
    validation.set_issuer(allowed_issuers);
    validation.validate_exp = true;
    validation.leeway = 60;

    let token_data = decode::<OidcIdTokenClaims>(id_token, &decoding_key, &validation)
        .map_err(|e| AppError::Unauthorized(format!("OIDC ID token verification failed: {}", e)))?;

    let claims = token_data.claims;
    match claims.nonce.as_deref() {
        Some(n) if bool::from(n.as_bytes().ct_eq(expected_nonce.as_bytes())) => {}
        _ => {
            return Err(AppError::Unauthorized(
                "OIDC nonce mismatch; please try again.".to_string(),
            ));
        }
    }

    if claims.sub.trim().is_empty() {
        return Err(AppError::Unauthorized(
            "OIDC ID token missing subject identifier".to_string(),
        ));
    }

    Ok(claims)
}

pub async fn handle_google_callback(
    state: &AppState,
    code: &str,
    state_token: &str,
    browser_binding_cookie: Option<&str>,
) -> AppResult<OAuthCallbackOutcome> {
    let config = state.config();
    if !config.google_oauth_enabled() {
        return Err(AppError::BadRequest(
            "Google Sign-In is not currently enabled.".to_string(),
        ));
    }

    let oauth_state = consume_oauth_state(
        state,
        AuthProvider::Google,
        state_token,
        browser_binding_cookie,
    )
    .await?;

    let client_id = config.google_oauth_client_id.as_deref().unwrap();
    let client_secret = config.google_oauth_client_secret.as_deref().unwrap();

    let resp = state
        .http_client()
        .post(&config.google_oauth_token_url)
        .timeout(Duration::from_secs(10))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("redirect_uri", oauth_state.redirect_uri.as_str()),
            ("code_verifier", oauth_state.pkce_verifier.as_str()),
        ])
        .send()
        .await
        .map_err(|e| {
            AppError::InternalServerError(format!("Google token exchange failed: {}", e))
        })?;

    if !resp.status().is_success() {
        tracing::warn!("Google token endpoint returned status {}", resp.status());
        return Err(AppError::Unauthorized(
            "Failed to authenticate with Google. Please try again.".to_string(),
        ));
    }

    let token_res: TokenExchangeResponse = resp.json().await.map_err(|e| {
        AppError::InternalServerError(format!("Failed to parse Google token response: {}", e))
    })?;

    let id_token = token_res.id_token.ok_or_else(|| {
        AppError::Unauthorized("Google response did not include an ID token.".to_string())
    })?;

    let primary_iss = config.google_oauth_issuer.as_str();
    let allowed_issuers: Vec<&str> = if primary_iss == "https://accounts.google.com" {
        vec!["https://accounts.google.com", "accounts.google.com"]
    } else {
        vec![primary_iss]
    };

    let claims = verify_oidc_id_token(
        state,
        &id_token,
        &config.google_oauth_jwks_url,
        &allowed_issuers,
        client_id,
        &oauth_state.nonce,
    )
    .await?;

    resolve_oauth_identity(
        state,
        AuthProvider::Google,
        oauth_state.mode,
        claims.sub,
        claims.email,
        claims.email_verified,
        claims.name,
        oauth_state.next,
    )
    .await
}

pub async fn handle_apple_callback(
    state: &AppState,
    code: &str,
    state_token: &str,
    user_json: Option<&str>,
    browser_binding_cookie: Option<&str>,
) -> AppResult<OAuthCallbackOutcome> {
    let config = state.config();
    if !config.apple_oauth_enabled() {
        return Err(AppError::BadRequest(
            "Apple Sign-In is not currently enabled.".to_string(),
        ));
    }

    let oauth_state = consume_oauth_state(
        state,
        AuthProvider::Apple,
        state_token,
        browser_binding_cookie,
    )
    .await?;

    let client_id = config.apple_oauth_client_id.as_deref().unwrap();
    let client_secret = build_apple_client_secret(config)?;

    let resp = state
        .http_client()
        .post(&config.apple_oauth_token_url)
        .timeout(Duration::from_secs(10))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", client_id),
            ("client_secret", client_secret.as_str()),
            ("redirect_uri", oauth_state.redirect_uri.as_str()),
        ])
        .send()
        .await
        .map_err(|e| {
            AppError::InternalServerError(format!("Apple token exchange failed: {}", e))
        })?;

    if !resp.status().is_success() {
        tracing::warn!("Apple token endpoint returned status {}", resp.status());
        return Err(AppError::Unauthorized(
            "Failed to authenticate with Apple. Please try again.".to_string(),
        ));
    }

    let token_res: TokenExchangeResponse = resp.json().await.map_err(|e| {
        AppError::InternalServerError(format!("Failed to parse Apple token response: {}", e))
    })?;

    let id_token = token_res.id_token.ok_or_else(|| {
        AppError::Unauthorized("Apple response did not include an ID token.".to_string())
    })?;

    let claims = verify_oidc_id_token(
        state,
        &id_token,
        &config.apple_oauth_jwks_url,
        &[config.apple_oauth_issuer.as_str()],
        client_id,
        &oauth_state.nonce,
    )
    .await?;

    let parsed_user = user_json
        .filter(|s| !s.trim().is_empty())
        .and_then(|raw| serde_json::from_str::<AppleUserPayload>(raw).ok());

    let display_name = parsed_user.as_ref().and_then(|u| {
        u.name.as_ref().map(|n| {
            format!(
                "{}{}",
                n.first_name.as_deref().unwrap_or(""),
                n.last_name.as_deref().unwrap_or("")
            )
        })
    });
    let email = claims.email.or_else(|| parsed_user.and_then(|u| u.email));

    resolve_oauth_identity(
        state,
        AuthProvider::Apple,
        oauth_state.mode,
        claims.sub,
        email,
        claims.email_verified,
        display_name,
        oauth_state.next,
    )
    .await
}

async fn is_identity_banned(state: &AppState, sub: &str, email: Option<&str>) -> AppResult<bool> {
    let pepper = &state.config().pepper_secret;
    let sub_hash = hash_identity_peppered(sub, pepper);

    let mut hashes = vec![sub_hash];
    if let Some(e) = email {
        hashes.push(hash_identity_peppered(e, pepper));
    }

    let banned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM banned_identity_hashes WHERE identity_hash = ANY($1))",
    )
    .bind(&hashes)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(banned)
}

#[allow(clippy::too_many_arguments)]
async fn resolve_oauth_identity(
    state: &AppState,
    provider: AuthProvider,
    mode: OAuthMode,
    provider_sub_id: String,
    provider_email: Option<String>,
    provider_email_verified: bool,
    display_name: Option<String>,
    next: Option<String>,
) -> AppResult<OAuthCallbackOutcome> {
    let clean_email = provider_email
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty());

    // 1. Check peppered ban list for both provider sub and email
    if is_identity_banned(state, &provider_sub_id, clean_email.as_deref()).await? {
        return Err(AppError::BannedRegistration);
    }

    // 2. Check if this (provider, provider_sub_id) is already linked to a user
    let existing_by_identity: Option<User> = sqlx::query_as::<_, User>(
        r#"
        SELECT u.id, u.username, u.email, u.email_verified_at, u.role, u.date_of_birth,
               u.is_age_verified, u.adult_content_enabled, u.country_code, u.status, u.bio,
               u.avatar_url, u.likes_list_public, u.reading_history_enabled,
               u.reading_list_public, u.reading_speed_wpm, u.theme_preference,
               u.created_at, u.updated_at
        FROM users u
        JOIN user_identities ui ON ui.user_id = u.id
        WHERE ui.provider = $1 AND ui.provider_sub_id = $2
        "#,
    )
    .bind(provider)
    .bind(&provider_sub_id)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    match mode {
        OAuthMode::Link(target_user_id) => {
            if let Some(existing_owner) = existing_by_identity {
                if existing_owner.id != target_user_id {
                    return Err(AppError::BadRequest(format!(
                        "This {} account is already linked to another FF2K user.",
                        provider.display_name()
                    )));
                }
                return Ok(OAuthCallbackOutcome::Linked { provider });
            }

            sqlx::query(
                r#"
                INSERT INTO user_identities (user_id, provider, provider_sub_id, provider_email)
                VALUES ($1, $2, $3, $4)
                ON CONFLICT (user_id, provider)
                DO UPDATE SET provider_sub_id = EXCLUDED.provider_sub_id,
                              provider_email = EXCLUDED.provider_email,
                              updated_at = NOW()
                "#,
            )
            .bind(target_user_id)
            .bind(provider)
            .bind(&provider_sub_id)
            .bind(&clean_email)
            .execute(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

            return Ok(OAuthCallbackOutcome::Linked { provider });
        }
        OAuthMode::Login => {}
    }

    // 3. Returning OAuth user
    if let Some(user) = existing_by_identity {
        if user.status != UserStatus::Active {
            return Err(AppError::Forbidden(
                "Account is suspended, banned, or closed.".to_string(),
            ));
        }

        // Keep provider_email up to date if newly provided
        if let Some(ref email) = clean_email {
            let _ = sqlx::query(
                "UPDATE user_identities SET provider_email = $1, updated_at = NOW() WHERE user_id = $2 AND provider = $3",
            )
            .bind(email)
            .bind(user.id)
            .bind(provider)
            .execute(state.db())
            .await;
        }

        let auth = auth_service::build_auth_response_for_user(state, &user).await?;
        return Ok(OAuthCallbackOutcome::LoggedIn {
            auth,
            redirect_to: next.unwrap_or_else(|| "/".to_string()),
            notice: None,
        });
    }

    // 4. First time seeing this (provider, sub) — check email match against existing accounts
    if let Some(ref email) = clean_email {
        let existing_by_email: Option<User> = sqlx::query_as::<_, User>(
            r#"
            SELECT id, username, email, email_verified_at, role, date_of_birth, is_age_verified,
                   adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public,
                   reading_history_enabled, reading_list_public, reading_speed_wpm,
                   theme_preference, created_at, updated_at
            FROM users
            WHERE LOWER(email) = LOWER($1)
            "#,
        )
        .bind(email)
        .fetch_optional(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

        if let Some(existing_user) = existing_by_email {
            if existing_user.status != UserStatus::Active {
                return Err(AppError::Forbidden(
                    "Account is suspended, banned, or closed.".to_string(),
                ));
            }

            // OWASP-safe verified-only auto-linking: BOTH provider email and existing FF2K email must be verified
            if provider_email_verified && existing_user.is_email_verified() {
                sqlx::query(
                    r#"
                    INSERT INTO user_identities (user_id, provider, provider_sub_id, provider_email)
                    VALUES ($1, $2, $3, $4)
                    ON CONFLICT (user_id, provider) DO NOTHING
                    "#,
                )
                .bind(existing_user.id)
                .bind(provider)
                .bind(&provider_sub_id)
                .bind(email)
                .execute(state.db())
                .await
                .map_err(AppError::DatabaseError)?;

                let auth =
                    auth_service::build_auth_response_for_user(state, &existing_user).await?;
                return Ok(OAuthCallbackOutcome::LoggedIn {
                    auth,
                    redirect_to: next.unwrap_or_else(|| "/".to_string()),
                    notice: Some(format!(
                        "Connected {} to your existing verified account.",
                        provider.display_name()
                    )),
                });
            }

            return Err(AppError::Forbidden(format!(
                "An FF2K account with this email already exists, but its email is not verified yet. Please verify and sign in with your email and password first, then connect {} in Settings.",
                provider.display_name()
            )));
        }
    }

    // 5. Brand-new user — store pending registration in Redis for 1-step profile completion
    let pending = PendingOAuthRegistration {
        provider,
        provider_sub_id,
        email: clean_email.clone(),
        email_verified: provider_email_verified,
        suggested_username: suggest_username(display_name.as_deref(), clean_email.as_deref()),
        next,
    };

    let pending_token = generate_secure_token(32);
    let redis_key = format!("oauth:pending:{}", pending_token);
    let serialized = serde_json::to_string(&pending)
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let _: () = redis_conn
        .set_ex(&redis_key, serialized, OAUTH_PENDING_TTL_SECONDS)
        .await
        .map_err(AppError::RedisError)?;

    Ok(OAuthCallbackOutcome::NeedsCompletion { pending_token })
}

pub async fn get_pending_oauth_registration(
    state: &AppState,
    pending_token: &str,
) -> AppResult<PendingOAuthRegistration> {
    let redis_key = format!("oauth:pending:{}", pending_token.trim());
    let mut redis_conn = state
        .redis()
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;

    let raw: Option<String> = redis_conn
        .get(&redis_key)
        .await
        .map_err(AppError::RedisError)?;

    let raw = raw.ok_or_else(|| {
        AppError::Unauthorized("Your sign-up session expired. Please start again.".to_string())
    })?;

    serde_json::from_str(&raw)
        .map_err(|e| AppError::InternalServerError(format!("Corrupt pending OAuth state: {}", e)))
}

pub async fn complete_oauth_registration(
    state: &AppState,
    pending_token: &str,
    req: OAuthCompleteRequest,
    default_country: Option<String>,
) -> AppResult<(AuthResponse, Option<String>)> {
    req.validate().map_err(|e| {
        let msg = e
            .field_errors()
            .into_iter()
            .next()
            .and_then(|(_field, errors)| errors.first())
            .and_then(|err| err.message.as_ref())
            .map(|m| m.to_string())
            .unwrap_or_else(|| e.to_string());
        AppError::ValidationError(msg)
    })?;

    let pending = get_pending_oauth_registration(state, pending_token).await?;

    let clean_username = req.username.trim().to_string();
    let today = Utc::now().date_naive();
    let age = auth_service::calculate_age(req.date_of_birth, today);
    if age < 13 {
        return Err(AppError::ValidationError(
            "Users must be at least 13 years old to register.".to_string(),
        ));
    }
    let is_age_verified = age >= 18;

    if is_identity_banned(state, &pending.provider_sub_id, pending.email.as_deref()).await? {
        return Err(AppError::BannedRegistration);
    }

    let username_taken: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(username) = LOWER($1))")
            .bind(&clean_username)
            .fetch_one(state.db())
            .await
            .map_err(AppError::DatabaseError)?;
    if username_taken {
        return Err(AppError::BadRequest(
            "That username is already taken. Please choose another.".to_string(),
        ));
    }

    if let Some(ref email) = pending.email {
        let email_taken: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(email) = LOWER($1))")
                .bind(email)
                .fetch_one(state.db())
                .await
                .map_err(AppError::DatabaseError)?;
        if email_taken {
            return Err(AppError::BadRequest(
                "That email address is already registered. Please sign in instead.".to_string(),
            ));
        }
    }

    let user_id = Uuid::new_v4();
    let country = req
        .country_code
        .or(default_country)
        .unwrap_or_else(|| "US".to_string());
    let email_verified_at = if pending.email.is_some() && pending.email_verified {
        Some(Utc::now())
    } else {
        None
    };

    let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

    let user = sqlx::query_as::<_, User>(
        r#"
        INSERT INTO users (id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status)
        VALUES ($1, $2, $3, $4, 'reader', $5, $6, FALSE, $7, 'active')
        RETURNING id, username, email, email_verified_at, role, date_of_birth, is_age_verified,
                  adult_content_enabled, country_code, status, bio, avatar_url, likes_list_public,
                  reading_history_enabled, reading_list_public, reading_speed_wpm, theme_preference,
                  created_at, updated_at
        "#,
    )
    .bind(user_id)
    .bind(&clean_username)
    .bind(&pending.email)
    .bind(email_verified_at)
    .bind(req.date_of_birth)
    .bind(is_age_verified)
    .bind(&country)
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    sqlx::query(
        r#"
        INSERT INTO user_identities (user_id, provider, provider_sub_id, provider_email, password_hash)
        VALUES ($1, $2, $3, $4, NULL)
        "#,
    )
    .bind(user_id)
    .bind(pending.provider)
    .bind(&pending.provider_sub_id)
    .bind(&pending.email)
    .execute(&mut *tx)
    .await
    .map_err(AppError::DatabaseError)?;

    tx.commit().await.map_err(AppError::DatabaseError)?;

    // Consume pending Redis record
    let redis_key = format!("oauth:pending:{}", pending_token.trim());
    if let Ok(mut conn) = state.redis().get().await {
        let _: Result<(), _> = conn.del(&redis_key).await;
    }

    let auth = auth_service::build_auth_response_for_user(state, &user).await?;
    Ok((auth, pending.next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pkce_pair_generation() {
        let (verifier, challenge) = generate_pkce_pair();
        assert!(verifier.len() >= 43);
        assert_eq!(challenge.len(), 43); // SHA-256 (32 bytes) base64url no-pad = 43 chars
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, expected);
    }

    #[test]
    fn test_suggest_username_sanitization() {
        assert_eq!(
            suggest_username(Some("Jane Doe!"), Some("jane@example.com")),
            "jane_doe"
        );
        assert_eq!(
            suggest_username(None, Some("Starlight.Writer@gmail.com")),
            "starlight_writer"
        );
        let fallback = suggest_username(Some("!!"), None);
        assert!(fallback.starts_with("reader_"));
    }

    #[test]
    fn test_deserialize_apple_string_and_google_bool_email_verified() {
        let google_json = r#"{"sub":"123","email":"a@b.com","email_verified":true}"#;
        let apple_json =
            r#"{"sub":"456","email":"c@privaterelay.appleid.com","email_verified":"true"}"#;
        let false_json = r#"{"sub":"789","email":"d@b.com","email_verified":"false"}"#;

        let g: OidcIdTokenClaims = serde_json::from_str(google_json).unwrap();
        let a: OidcIdTokenClaims = serde_json::from_str(apple_json).unwrap();
        let f: OidcIdTokenClaims = serde_json::from_str(false_json).unwrap();

        assert!(g.email_verified);
        assert!(a.email_verified);
        assert!(!f.email_verified);
    }

    #[test]
    fn test_apple_client_secret_es256_pkcs8_signing() {
        let out = match std::process::Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "EC",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
            ])
            .output()
        {
            Ok(o) if o.status.success() => o,
            _ => return,
        };
        let pem = String::from_utf8(out.stdout).unwrap();
        let config = AppConfig {
            apple_oauth_client_id: Some("net.ff2k.web".to_string()),
            apple_oauth_team_id: Some("TEAM123456".to_string()),
            apple_oauth_key_id: Some("KEY1234567".to_string()),
            apple_oauth_private_key_pem: Some(pem),
            ..AppConfig::default()
        };
        let jwt = build_apple_client_secret(&config).expect("ES256 PKCS#8 signing should succeed");
        let hdr = decode_header(&jwt).unwrap();
        assert_eq!(hdr.alg, Algorithm::ES256);
        assert_eq!(hdr.kid.as_deref(), Some("KEY1234567"));
    }
}
