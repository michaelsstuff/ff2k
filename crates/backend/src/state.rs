use crate::services::oauth_service::OidcJwksCache;
use deadpool_redis::Pool as RedisPool;
use shared::{AppConfig, BlobStorageClient, JobDispatcher};
use sqlx::PgPool;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub inner: Arc<AppStateInner>,
}

pub struct AppStateInner {
    pub db: PgPool,
    pub redis: RedisPool,
    pub config: AppConfig,
    pub storage: BlobStorageClient,
    pub dispatcher: JobDispatcher,
    pub http_client: reqwest::Client,
    pub oidc_jwks: OidcJwksCache,
}

impl AppState {
    pub fn new(
        db: PgPool,
        redis: RedisPool,
        config: AppConfig,
        storage: BlobStorageClient,
    ) -> Self {
        let dispatcher = JobDispatcher::new(redis.clone());
        let http_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(config.hibp_timeout_ms))
            .user_agent("FF2K-Security-Check/0.1")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let oidc_jwks = OidcJwksCache::new();

        Self {
            inner: Arc::new(AppStateInner {
                db,
                redis,
                config,
                storage,
                dispatcher,
                http_client,
                oidc_jwks,
            }),
        }
    }

    pub fn db(&self) -> &PgPool {
        &self.inner.db
    }

    pub fn redis(&self) -> &RedisPool {
        &self.inner.redis
    }

    pub fn config(&self) -> &AppConfig {
        &self.inner.config
    }

    pub fn storage(&self) -> &BlobStorageClient {
        &self.inner.storage
    }

    pub fn dispatcher(&self) -> &JobDispatcher {
        &self.inner.dispatcher
    }

    pub fn http_client(&self) -> &reqwest::Client {
        &self.inner.http_client
    }

    pub fn oidc_jwks(&self) -> &OidcJwksCache {
        &self.inner.oidc_jwks
    }
}
