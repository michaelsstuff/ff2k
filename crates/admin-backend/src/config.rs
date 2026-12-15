use serde::Deserialize;
use std::env;

#[derive(Clone, Debug, Deserialize)]
pub struct AdminConfig {
    pub database_url: String,
    pub redis_url: String,
    pub host: String,
    pub port: u16,
    pub cf_team_domain: String,
    pub cf_policy_aud: String,
    pub super_admin_emails: Vec<String>,
    pub pepper_secret: String,
    pub webhook_hmac_secret: String,
    pub dev_mode: bool,
}

impl AdminConfig {
    pub fn load_from_env() -> Result<Self, anyhow::Error> {
        let _ = dotenvy::dotenv();

        let database_url = env::var("DATABASE_URL").unwrap_or_else(|_| {
            "postgres://postgres:postgrespassword@localhost:5432/ff2k_dev".to_string()
        });

        let redis_url =
            env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());

        let host = env::var("ADMIN_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());

        let port = env::var("ADMIN_PORT")
            .or_else(|_| env::var("PORT"))
            .unwrap_or_else(|_| "8081".to_string())
            .parse()
            .unwrap_or(8081);

        let cf_team_domain = env::var("CF_TEAM_DOMAIN")
            .unwrap_or_else(|_| "https://ff2k.cloudflareaccess.com".to_string());

        let cf_policy_aud = env::var("CF_POLICY_AUD").unwrap_or_default();

        let super_admin_emails_raw = env::var("SUPER_ADMIN_EMAILS")
            .unwrap_or_else(|_| "admin@ff2k.local,admin1@example.com".to_string());

        let super_admin_emails: Vec<String> = super_admin_emails_raw
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let pepper_secret = env::var("PEPPER_SECRET")
            .unwrap_or_else(|_| "ff2k_development_pepper_secret_never_use_in_prod".to_string());

        let webhook_hmac_secret = env::var("HELPDESK_WEBHOOK_SECRET").unwrap_or_else(|_| {
            "ff2k_development_helpdesk_webhook_secret_never_use_in_prod".to_string()
        });

        let dev_mode_str = env::var("DEV_MODE").unwrap_or_else(|_| "false".to_string());
        let dev_mode = dev_mode_str.eq_ignore_ascii_case("true") || dev_mode_str == "1";

        Ok(Self {
            database_url,
            redis_url,
            host,
            port,
            cf_team_domain,
            cf_policy_aud,
            super_admin_emails,
            pepper_secret,
            webhook_hmac_secret,
            dev_mode,
        })
    }
}
