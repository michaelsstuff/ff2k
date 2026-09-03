use crate::config::AppConfig;
use deadpool_redis::{Config as RedisConfig, Pool as RedisPool, Runtime};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::time::Duration;

#[derive(Clone)]
pub struct DatabaseContext {
    pub db: PgPool,
    pub redis: RedisPool,
}

impl DatabaseContext {
    pub async fn new(config: &AppConfig) -> Result<Self, anyhow::Error> {
        let db = PgPoolOptions::new()
            .max_connections(25)
            .acquire_timeout(Duration::from_secs(5))
            .connect(&config.database_url)
            .await?;

        let redis_cfg = RedisConfig::from_url(&config.redis_url);
        let redis = redis_cfg.create_pool(Some(Runtime::Tokio1))?;

        Ok(Self { db, redis })
    }

    pub async fn run_migrations(&self) -> Result<(), sqlx::migrate::MigrateError> {
        sqlx::migrate!("../../migrations").run(&self.db).await
    }
}
