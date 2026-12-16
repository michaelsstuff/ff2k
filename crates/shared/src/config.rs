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
}

impl AppConfig {
    pub fn load_from_env() -> Result<Self, anyhow::Error> {
        let _ = dotenvy::dotenv();

        Ok(Self {
            database_url: env::var("DATABASE_URL").unwrap_or_else(|_| {
                "postgres://postgres:postgres@localhost:5432/ff2k_dev".to_string()
            }),
            redis_url: env::var("REDIS_URL")
                .unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string()),
            server_host: env::var("SERVER_HOST").unwrap_or_else(|_| "0.0.0.0".to_string()),
            server_port: env::var("SERVER_PORT")
                .unwrap_or_else(|_| "3000".to_string())
                .parse()
                .unwrap_or(3000),
            base_url: env::var("BASE_URL")
                .unwrap_or_else(|_| "http://localhost:3000".to_string())
                .trim_end_matches('/')
                .to_string(),
            pepper_secret: env::var("PEPPER_SECRET").unwrap_or_else(|_| {
                "default_secret_pepper_please_change_in_production_ff2k".to_string()
            }),
            session_secret: env::var("SESSION_SECRET").unwrap_or_else(|_| {
                "default_session_secret_please_change_in_production_ff2k".to_string()
            }),
            edge_hmac_secret: env::var("EDGE_HMAC_SECRET").unwrap_or_else(|_| {
                "default_edge_secret_please_change_in_production_ff2k".to_string()
            }),
            s3_endpoint: env::var("S3_ENDPOINT").ok(),
            s3_external_endpoint: env::var("S3_EXTERNAL_ENDPOINT").ok(),
            s3_bucket: env::var("S3_BUCKET").unwrap_or_else(|_| "ff2k-chapters".to_string()),
            s3_region: env::var("S3_REGION").unwrap_or_else(|_| "us-east-1".to_string()),
            s3_access_key: env::var("AWS_ACCESS_KEY_ID")
                .unwrap_or_else(|_| "minioadmin".to_string()),
            s3_secret_key: env::var("AWS_SECRET_ACCESS_KEY")
                .unwrap_or_else(|_| "minioadmin".to_string()),
            hibp_enabled: env::var("HIBP_ENABLED")
                .map(|v| v.to_lowercase() != "false" && v != "0")
                .unwrap_or(true),
            hibp_api_base_url: env::var("HIBP_API_BASE_URL")
                .unwrap_or_else(|_| "https://api.pwnedpasswords.com".to_string())
                .trim_end_matches('/')
                .to_string(),
            hibp_timeout_ms: env::var("HIBP_TIMEOUT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(3000),
            helpdesk_api_url: env::var("HELPDESK_API_URL")
                .ok()
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty()),
            helpdesk_api_token: env::var("HELPDESK_API_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            turnstile_site_key: env::var("TURNSTILE_SITE_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            turnstile_secret_key: env::var("TURNSTILE_SECRET_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            turnstile_verify_url: env::var("TURNSTILE_VERIFY_URL")
                .unwrap_or_else(|_| {
                    "https://challenges.cloudflare.com/turnstile/v0/siteverify".to_string()
                })
                .trim_end_matches('/')
                .to_string(),
            embedding_service_url: env::var("EMBEDDING_SERVICE_URL")
                .ok()
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty()),
            embedding_model: env::var("EMBEDDING_MODEL")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "intfloat/multilingual-e5-small".to_string()),
            embedding_timeout_ms: env::var("EMBEDDING_TIMEOUT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(15000),
        })
    }
}
