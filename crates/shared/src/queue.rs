use crate::{mailer::TransactionalEmailKind, AppError};
use deadpool_redis::{redis::AsyncCommands, Pool as RedisPool};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const REDIS_JOB_QUEUE: &str = "ff2k:jobs:queue";
pub const REDIS_EXPORT_JOB_QUEUE: &str = "ff2k:jobs:export_queue";
pub const REDIS_DELAYED_JOB_QUEUE: &str = "ff2k:jobs:delayed_zset";

#[inline]
fn is_zero(v: &u32) -> bool {
    *v == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
        #[serde(default, skip_serializing_if = "is_zero")]
        retry_count: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requesting_user_id: Option<Uuid>,
    },
    CompilePdf {
        work_id: Uuid,
        #[serde(default, skip_serializing_if = "is_zero")]
        retry_count: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requesting_user_id: Option<Uuid>,
    },
    CreateHelpdeskTicket {
        report_id: Uuid,
    },
    CheckAbandonedWorks,
    FlushViews,
    FlushLikes,
    CalculateBayesianScores,
    AnalyzeWorkTaste {
        work_id: Uuid,
    },
    ComputeRecommendationPmi,
    SendTransactionalEmail {
        to_email: String,
        kind: TransactionalEmailKind,
        #[serde(default, skip_serializing_if = "is_zero")]
        retry_count: u32,
    },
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
        let queue_name = match &job {
            BackgroundJob::CompileEpub { .. } | BackgroundJob::CompilePdf { .. } => {
                REDIS_EXPORT_JOB_QUEUE
            }
            _ => REDIS_JOB_QUEUE,
        };

        let serialized = serde_json::to_string(&job)
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;

        let mut conn = self
            .redis
            .get()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;

        let _: () = conn
            .rpush(queue_name, serialized)
            .await
            .map_err(AppError::RedisError)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_background_job_serialization_roundtrip() {
        let work_id = Uuid::new_v4();
        let chapter_id = Uuid::new_v4();

        let jobs = vec![
            BackgroundJob::FingerprintWork {
                work_id,
                chapter_id,
            },
            BackgroundJob::NotifySubscribers {
                work_id,
                chapter_title: "Chapter 1: The Beginning".to_string(),
                chapter_sequence: 1,
            },
            BackgroundJob::CompileEpub {
                work_id,
                retry_count: 0,
                requesting_user_id: None,
            },
            BackgroundJob::CompilePdf {
                work_id,
                retry_count: 0,
                requesting_user_id: None,
            },
            BackgroundJob::CreateHelpdeskTicket { report_id: work_id },
            BackgroundJob::CheckAbandonedWorks,
            BackgroundJob::FlushViews,
            BackgroundJob::FlushLikes,
            BackgroundJob::CalculateBayesianScores,
            BackgroundJob::AnalyzeWorkTaste { work_id },
            BackgroundJob::ComputeRecommendationPmi,
            BackgroundJob::SendTransactionalEmail {
                to_email: "reader@example.com".to_string(),
                kind: TransactionalEmailKind::VerifyEmail {
                    username: "reader".to_string(),
                    verify_url: "https://test.ff2k.net/verify-email?token=abc".to_string(),
                },
                retry_count: 0,
            },
        ];

        for job in jobs {
            let json = serde_json::to_string(&job).expect("Serialization failed");
            let deserialized: BackgroundJob =
                serde_json::from_str(&json).expect("Deserialization failed");
            assert_eq!(job, deserialized);
        }
    }

    #[test]
    fn test_background_job_json_structure() {
        let job = BackgroundJob::CheckAbandonedWorks;
        let json = serde_json::to_string(&job).unwrap();
        assert_eq!(json, r#"{"type":"CheckAbandonedWorks"}"#);

        let work_id = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
        let job = BackgroundJob::CompilePdf {
            work_id,
            retry_count: 0,
            requesting_user_id: None,
        };
        let json = serde_json::to_string(&job).unwrap();
        assert_eq!(
            json,
            r#"{"type":"CompilePdf","payload":{"work_id":"00000000-0000-0000-0000-000000000001"}}"#
        );
    }
}
