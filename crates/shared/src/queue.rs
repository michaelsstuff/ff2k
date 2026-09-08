use crate::AppError;
use deadpool_redis::{redis::AsyncCommands, Pool as RedisPool};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const REDIS_JOB_QUEUE: &str = "ff2k:jobs:queue";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum BackgroundJob {
    FingerprintWork {
        work_id: Uuid,
        chapter_id: Uuid,
    },
    NotifySubscribers {
        work_id: Uuid,
        chapter_title: String,
        chapter_sequence: i32,
    },
    CompileEpub {
        work_id: Uuid,
    },
    CompilePdf {
        work_id: Uuid,
    },
    CheckAbandonedWorks,
    FlushViews,
    CalculateBayesianScores,
}

#[derive(Clone)]
pub struct JobDispatcher {
    redis: RedisPool,
}

impl JobDispatcher {
    pub fn new(redis: RedisPool) -> Self {
        Self { redis }
    }

    pub async fn dispatch(&self, job: BackgroundJob) -> Result<(), AppError> {
        let serialized = serde_json::to_string(&job)
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;

        let mut conn = self
            .redis
            .get()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;

        let _: () = conn
            .rpush(REDIS_JOB_QUEUE, serialized)
            .await
            .map_err(AppError::RedisError)?;

        Ok(())
    }
}
