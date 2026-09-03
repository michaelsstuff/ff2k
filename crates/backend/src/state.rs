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
}

impl AppState {
    pub fn new(
        db: PgPool,
        redis: RedisPool,
        config: AppConfig,
        storage: BlobStorageClient,
    ) -> Self {
        let dispatcher = JobDispatcher::new(redis.clone());
        Self {
            inner: Arc::new(AppStateInner {
                db,
                redis,
                config,
                storage,
                dispatcher,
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
}

