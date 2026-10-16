use crate::{auth::cloudflare::JwksCache, config::AdminConfig};
use deadpool_redis::Pool as RedisPool;
use sqlx::PgPool;
use std::sync::Arc;

#[derive(Clone)]
pub struct AdminState {
    pub inner: Arc<AdminStateInner>,
}

pub struct AdminStateInner {
    pub db: PgPool,
    pub redis: RedisPool,
    pub config: AdminConfig,
    pub jwks_cache: JwksCache,
}

impl AdminState {
    pub fn new(db: PgPool, redis: RedisPool, config: AdminConfig) -> Self {
        let jwks_cache = JwksCache::new(&config.cf_team_domain);
        Self {
            inner: Arc::new(AdminStateInner {
                db,
                redis,
                config,
                jwks_cache,
            }),
        }
    }

    pub fn db(&self) -> &PgPool {
        &self.inner.db
    }

    pub fn redis(&self) -> &RedisPool {
        &self.inner.redis
    }

    pub fn config(&self) -> &AdminConfig {
        &self.inner.config
    }

    pub fn jwks_cache(&self) -> &JwksCache {
        &self.inner.jwks_cache
    }
}
