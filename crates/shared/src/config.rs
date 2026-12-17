use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde::Deserialize;
use std::env;

#[derive(Clone, Debug, Deserialize)]
pub struct AppConfig {
    pub database_url: String,
    pub redis_url: String,
    pub server_host: String,
    pub server_port: u16,
    pub base_url: String,
    pub pepper_secret: String,
    pub session_secret: String,
    pub edge_hmac_secret: String,
    pub s3_endpoint: Option<String>,
    pub s3_external_endpoint: Option<String>,
    pub s3_bucket: String,
    pub s3_region: String,
    pub s3_access_key: String,
    pub s3_secret_key: String,
    pub hibp_enabled: bool,
    pub hibp_api_base_url: String,
    pub hibp_timeout_ms: u64,
    #[serde(default)]
    pub helpdesk_api_url: Option<String>,
    #[serde(default)]
    pub helpdesk_api_token: Option<String>,
    #[serde(default)]
    pub turnstile_site_key: Option<String>,
    #[serde(default)]
    pub turnstile_secret_key: Option<String>,
    #[serde(default)]
    pub turnstile_verify_url: String,
    #[serde(default)]
    pub embedding_service_url: Option<String>,
    #[serde(default)]
    pub embedding_model: String,
    #[serde(default)]
    pub embedding_timeout_ms: u64,
    // Outbound SMTP mail relay (fully variable-driven; empty smtp_host runs in log-only dev fallback)
    #[serde(default)]
    pub smtp_host: Option<String>,
    #[serde(default)]
    pub smtp_port: u16,
    #[serde(default)]
    pub smtp_tls_mode: String,
    #[serde(default)]
    pub smtp_username: Option<String>,
    #[serde(default)]
    pub smtp_password: Option<String>,
    #[serde(default)]
    pub smtp_from_email: String,
    #[serde(default)]
    pub smtp_from_name: String,
    #[serde(default)]
    pub smtp_reply_to: Option<String>,
    #[serde(default)]
    pub smtp_timeout_ms: u64,
    #[serde(default)]
    pub require_email_verification: bool,
    // Google OIDC Sign-In
    #[serde(default)]
    pub google_oauth_client_id: Option<String>,
    #[serde(default)]
    pub google_oauth_client_secret: Option<String>,
    #[serde(default)]
    pub google_oauth_auth_url: String,
    #[serde(default)]
    pub google_oauth_token_url: String,
    #[serde(default)]
    pub google_oauth_jwks_url: String,
    #[serde(default)]
    pub google_oauth_issuer: String,
    // Apple OIDC Sign-In
    #[serde(default)]
    pub apple_oauth_client_id: Option<String>,
    #[serde(default)]
    pub apple_oauth_team_id: Option<String>,
    #[serde(default)]
    pub apple_oauth_key_id: Option<String>,
    #[serde(default)]
    pub apple_oauth_private_key_pem: Option<String>,
    #[serde(default)]
    pub apple_oauth_auth_url: String,
    #[serde(default)]
    pub apple_oauth_token_url: String,
    #[serde(default)]
    pub apple_oauth_jwks_url: String,
    #[serde(default)]
    pub apple_oauth_issuer: String,
    #[serde(default)]
    pub apple_domain_association_txt: Option<String>,
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn non_empty_url_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
}

fn load_apple_private_key_pem() -> Option<String> {
    if let Some(b64) = non_empty_env("APPLE_OAUTH_PRIVATE_KEY_B64") {
        let compact: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        if let Ok(bytes) = BASE64_STANDARD.decode(compact) {
            if let Ok(pem) = String::from_utf8(bytes) {
                let trimmed = pem.trim().to_string();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
    }
    non_empty_env("APPLE_OAUTH_PRIVATE_KEY_PEM").map(|s| s.replace("\\n", "\n"))
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            database_url: "postgres://postgres:postgres@localhost:5432/ff2k_dev".to_string(),
            redis_url: "redis://127.0.0.1:6379".to_string(),
            server_host: "0.0.0.0".to_string(),
            server_port: 3000,
            base_url: "http://localhost:3000".to_string(),
            pepper_secret: "default_secret_pepper_please_change_in_production_ff2k".to_string(),
            session_secret: "default_session_secret_please_change_in_production_ff2k".to_string(),
            edge_hmac_secret: "default_edge_secret_please_change_in_production_ff2k".to_string(),
            s3_endpoint: None,
            s3_external_endpoint: None,
            s3_bucket: "ff2k-chapters".to_string(),
            s3_region: "us-east-1".to_string(),
            s3_access_key: "minioadmin".to_string(),
            s3_secret_key: "minioadmin".to_string(),
            hibp_enabled: true,
            hibp_api_base_url: "https://api.pwnedpasswords.com".to_string(),
            hibp_timeout_ms: 3000,
            helpdesk_api_url: None,
            helpdesk_api_token: None,
            turnstile_site_key: None,
            turnstile_secret_key: None,
            turnstile_verify_url: "https://challenges.cloudflare.com/turnstile/v0/siteverify"
                .to_string(),
            embedding_service_url: None,
            embedding_model: "intfloat/multilingual-e5-small".to_string(),
            embedding_timeout_ms: 15000,
            smtp_host: None,
            smtp_port: 587,
            smtp_tls_mode: "starttls".to_string(),
            smtp_username: None,
            smtp_password: None,
            smtp_from_email: "noreply@ff2k.net".to_string(),
            smtp_from_name: "FF2K".to_string(),
            smtp_reply_to: None,
            smtp_timeout_ms: 10000,
            require_email_verification: true,
            google_oauth_client_id: None,
            google_oauth_client_secret: None,
            google_oauth_auth_url: "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
            google_oauth_token_url: "https://oauth2.googleapis.com/token".to_string(),
            google_oauth_jwks_url: "https://www.googleapis.com/oauth2/v3/certs".to_string(),
            google_oauth_issuer: "https://accounts.google.com".to_string(),
            apple_oauth_client_id: None,
            apple_oauth_team_id: None,
            apple_oauth_key_id: None,
            apple_oauth_private_key_pem: None,
            apple_oauth_auth_url: "https://appleid.apple.com/auth/authorize".to_string(),
            apple_oauth_token_url: "https://appleid.apple.com/auth/token".to_string(),
            apple_oauth_jwks_url: "https://appleid.apple.com/auth/keys".to_string(),
            apple_oauth_issuer: "https://appleid.apple.com".to_string(),
            apple_domain_association_txt: None,
        }
    }
}

impl AppConfig {
    pub fn load_from_env() -> Result<Self, anyhow::Error> {
        let _ = dotenvy::dotenv();
        let defaults = Self::default();

        Ok(Self {
            database_url: env::var("DATABASE_URL").unwrap_or(defaults.database_url),
            redis_url: env::var("REDIS_URL").unwrap_or(defaults.redis_url),
            server_host: env::var("SERVER_HOST").unwrap_or(defaults.server_host),
            server_port: env::var("SERVER_PORT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(defaults.server_port),
            base_url: env::var("BASE_URL")
                .unwrap_or(defaults.base_url)
                .trim_end_matches('/')
                .to_string(),
            pepper_secret: env::var("PEPPER_SECRET").unwrap_or(defaults.pepper_secret),
            session_secret: env::var("SESSION_SECRET").unwrap_or(defaults.session_secret),
            edge_hmac_secret: env::var("EDGE_HMAC_SECRET").unwrap_or(defaults.edge_hmac_secret),
            s3_endpoint: non_empty_env("S3_ENDPOINT"),
            s3_external_endpoint: non_empty_env("S3_EXTERNAL_ENDPOINT"),
            s3_bucket: env::var("S3_BUCKET").unwrap_or(defaults.s3_bucket),
            s3_region: env::var("S3_REGION").unwrap_or(defaults.s3_region),
            s3_access_key: env::var("AWS_ACCESS_KEY_ID").unwrap_or(defaults.s3_access_key),
            s3_secret_key: env::var("AWS_SECRET_ACCESS_KEY").unwrap_or(defaults.s3_secret_key),
            hibp_enabled: env::var("HIBP_ENABLED")
                .map(|v| v.to_lowercase() != "false" && v != "0")
                .unwrap_or(defaults.hibp_enabled),
            hibp_api_base_url: env::var("HIBP_API_BASE_URL")
                .unwrap_or(defaults.hibp_api_base_url)
                .trim_end_matches('/')
                .to_string(),
            hibp_timeout_ms: env::var("HIBP_TIMEOUT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(defaults.hibp_timeout_ms),
            helpdesk_api_url: non_empty_url_env("HELPDESK_API_URL"),
            helpdesk_api_token: non_empty_env("HELPDESK_API_TOKEN"),
            turnstile_site_key: non_empty_env("TURNSTILE_SITE_KEY"),
            turnstile_secret_key: non_empty_env("TURNSTILE_SECRET_KEY"),
            turnstile_verify_url: env::var("TURNSTILE_VERIFY_URL")
                .unwrap_or(defaults.turnstile_verify_url)
                .trim_end_matches('/')
                .to_string(),
            embedding_service_url: non_empty_url_env("EMBEDDING_SERVICE_URL"),
            embedding_model: non_empty_env("EMBEDDING_MODEL").unwrap_or(defaults.embedding_model),
            embedding_timeout_ms: env::var("EMBEDDING_TIMEOUT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(defaults.embedding_timeout_ms),
            smtp_host: non_empty_env("SMTP_HOST"),
            smtp_port: env::var("SMTP_PORT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(defaults.smtp_port),
            smtp_tls_mode: non_empty_env("SMTP_TLS_MODE")
                .map(|s| s.to_lowercase())
                .unwrap_or(defaults.smtp_tls_mode),
            smtp_username: non_empty_env("SMTP_USERNAME"),
            smtp_password: non_empty_env("SMTP_PASSWORD"),
            smtp_from_email: non_empty_env("SMTP_FROM_EMAIL").unwrap_or(defaults.smtp_from_email),
            smtp_from_name: non_empty_env("SMTP_FROM_NAME").unwrap_or(defaults.smtp_from_name),
            smtp_reply_to: non_empty_env("SMTP_REPLY_TO"),
            smtp_timeout_ms: env::var("SMTP_TIMEOUT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(defaults.smtp_timeout_ms),
            require_email_verification: env::var("REQUIRE_EMAIL_VERIFICATION")
                .map(|v| v.to_lowercase() != "false" && v != "0")
                .unwrap_or(defaults.require_email_verification),
            google_oauth_client_id: non_empty_env("GOOGLE_OAUTH_CLIENT_ID"),
            google_oauth_client_secret: non_empty_env("GOOGLE_OAUTH_CLIENT_SECRET"),
            google_oauth_auth_url: non_empty_env("GOOGLE_OAUTH_AUTH_URL")
                .unwrap_or(defaults.google_oauth_auth_url),
            google_oauth_token_url: non_empty_env("GOOGLE_OAUTH_TOKEN_URL")
                .unwrap_or(defaults.google_oauth_token_url),
            google_oauth_jwks_url: non_empty_env("GOOGLE_OAUTH_JWKS_URL")
                .unwrap_or(defaults.google_oauth_jwks_url),
            google_oauth_issuer: non_empty_env("GOOGLE_OAUTH_ISSUER")
                .unwrap_or(defaults.google_oauth_issuer),
            apple_oauth_client_id: non_empty_env("APPLE_OAUTH_CLIENT_ID"),
            apple_oauth_team_id: non_empty_env("APPLE_OAUTH_TEAM_ID"),
            apple_oauth_key_id: non_empty_env("APPLE_OAUTH_KEY_ID"),
            apple_oauth_private_key_pem: load_apple_private_key_pem(),
            apple_oauth_auth_url: non_empty_env("APPLE_OAUTH_AUTH_URL")
                .unwrap_or(defaults.apple_oauth_auth_url),
            apple_oauth_token_url: non_empty_env("APPLE_OAUTH_TOKEN_URL")
                .unwrap_or(defaults.apple_oauth_token_url),
            apple_oauth_jwks_url: non_empty_env("APPLE_OAUTH_JWKS_URL")
                .unwrap_or(defaults.apple_oauth_jwks_url),
            apple_oauth_issuer: non_empty_env("APPLE_OAUTH_ISSUER")
                .unwrap_or(defaults.apple_oauth_issuer),
            apple_domain_association_txt: non_empty_env("APPLE_DOMAIN_ASSOCIATION_TXT"),
        })
    }

    pub fn google_oauth_enabled(&self) -> bool {
        self.google_oauth_client_id.is_some() && self.google_oauth_client_secret.is_some()
    }

    pub fn apple_oauth_enabled(&self) -> bool {
        self.apple_oauth_client_id.is_some()
            && self.apple_oauth_team_id.is_some()
            && self.apple_oauth_key_id.is_some()
            && self.apple_oauth_private_key_pem.is_some()
    }

    pub fn is_https(&self) -> bool {
        self.base_url.starts_with("https://")
    }
}
