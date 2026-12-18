use crate::{
    queue::{BackgroundJob, JobDispatcher},
    storage::BlobStorageClient,
    AppError, AppResult,
};
use deadpool_redis::Pool as RedisPool;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportFormat {
    Epub,
    Pdf,
}

impl ExportFormat {
    pub fn parse(s: &str) -> Result<Self, AppError> {
        match s.to_lowercase().as_str() {
            "epub" => Ok(ExportFormat::Epub),
            "pdf" => Ok(ExportFormat::Pdf),
            _ => Err(AppError::ValidationError(
                "Supported export formats are 'epub' and 'pdf'".to_string(),
            )),
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            ExportFormat::Epub => "epub",
            ExportFormat::Pdf => "pdf",
        }
    }

    pub fn content_type(&self) -> &'static str {
        match self {
            ExportFormat::Epub => "application/epub+zip",
            ExportFormat::Pdf => "application/pdf",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExportStatus {
    Ready {
        download_url: String,
        expires_in_seconds: u64,
    },
    Queued,
}

pub type ExportResult = ExportStatus;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkExportStatus {
    pub epub_available: bool,
    pub pdf_available: bool,
}

pub const DAILY_EXPORT_GENERATION_QUOTA: i64 = 10;

pub async fn check_and_increment_export_quota(
    redis_pool: &RedisPool,
    user_id: Uuid,
) -> Result<(), AppError> {
    let today = chrono::Utc::now().format("%Y%m%d").to_string();
    let redis_key = format!("quota:export:{}:{}", user_id, today);

    let mut conn = redis_pool
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(format!("Redis connection error: {}", e)))?;

    let count: i64 = deadpool_redis::redis::cmd("INCR")
        .arg(&redis_key)
        .query_async(&mut conn)
        .await
        .map_err(AppError::RedisError)?;

    if count == 1 {
        let _: () = deadpool_redis::redis::cmd("EXPIRE")
            .arg(&redis_key)
            .arg(86400)
            .query_async(&mut conn)
            .await
            .unwrap_or(());
    }

    if count > DAILY_EXPORT_GENERATION_QUOTA {
        return Err(AppError::RateLimitExceeded);
    }

    Ok(())
}

pub async fn decrement_export_quota(redis_pool: &RedisPool, user_id: Uuid) -> Result<(), AppError> {
    let today = chrono::Utc::now().format("%Y%m%d").to_string();
    let redis_key = format!("quota:export:{}:{}", user_id, today);

    let mut conn = redis_pool
        .get()
        .await
        .map_err(|e| AppError::InternalServerError(format!("Redis connection error: {}", e)))?;

    let count: i64 = deadpool_redis::redis::cmd("DECR")
        .arg(&redis_key)
        .query_async(&mut conn)
        .await
        .unwrap_or(0);

    if count < 0 {
        let _: () = deadpool_redis::redis::cmd("SET")
            .arg(&redis_key)
            .arg(0)
            .query_async(&mut conn)
            .await
            .unwrap_or(());
    }

    Ok(())
}

/// Checks whether exports exist for a work.
pub async fn get_work_export_status(
    pool: &PgPool,
    storage: &BlobStorageClient,
    work_id: Uuid,
) -> AppResult<WorkExportStatus> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM works WHERE id = $1 AND status = 'published')",
    )
    .bind(work_id)
    .fetch_one(pool)
    .await
    .map_err(AppError::DatabaseError)?;

    if !exists {
        return Err(AppError::NotFound(
            "Work not found or not published".to_string(),
        ));
    }

    let epub_key = format!("exports/{}/export.epub", work_id);
    let pdf_key = format!("exports/{}/export.pdf", work_id);

    let epub_available = storage.export_exists(&epub_key).await.unwrap_or(false);
    let pdf_available = storage.export_exists(&pdf_key).await.unwrap_or(false);

    Ok(WorkExportStatus {
        epub_available,
        pdf_available,
    })
}

/// Queues compilation of a work export after checking user quota.
pub async fn queue_export(
    redis_pool: &RedisPool,
    dispatcher: &JobDispatcher,
    user_id: Uuid,
    work_id: Uuid,
    format: ExportFormat,
) -> AppResult<()> {
    check_and_increment_export_quota(redis_pool, user_id).await?;

    let job = match format {
        ExportFormat::Epub => BackgroundJob::CompileEpub {
            work_id,
            retry_count: 0,
            requesting_user_id: Some(user_id),
        },
        ExportFormat::Pdf => BackgroundJob::CompilePdf {
            work_id,
            retry_count: 0,
            requesting_user_id: Some(user_id),
        },
    };

    dispatcher.dispatch(job).await?;
    Ok(())
}

/// Requests an export. If already generated in storage, generates a 10-minute presigned URL and returns `Ready`.
/// If not ready, checks work state machine and quota, dispatches a compilation job, and returns `Queued`.
#[allow(clippy::too_many_arguments)]
pub async fn request_export(
    pool: &PgPool,
    storage: &BlobStorageClient,
    redis_pool: &RedisPool,
    dispatcher: &JobDispatcher,
    user_id: Uuid,
    work_id: Uuid,
    slug: &str,
    format: ExportFormat,
) -> AppResult<ExportStatus> {
    // Verify the work exists and is published BEFORE exposing cached presigned URLs or queuing compilation
    let state_row =
        sqlx::query_as::<
            _,
            (
                crate::models::WorkStatus,
                crate::models::WorkExportState,
                Option<String>,
            ),
        >("SELECT status, export_status, export_failure_reason FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_optional(pool)
        .await
        .map_err(AppError::DatabaseError)?;

    let (work_status, export_state, failure_reason) = match state_row {
        Some(row) if row.0 == crate::models::WorkStatus::Published => row,
        _ => {
            return Err(AppError::NotFound(
                "Work not found or not published".to_string(),
            ));
        }
    };
    let _ = work_status;

    let ext = format.extension();
    let key = format!("exports/{}/export.{}", work_id, ext);

    if storage.export_exists(&key).await.unwrap_or(false) {
        let filename = format!("{}.{}", slug, ext);
        let download_url = storage
            .generate_presigned_download_url(&key, &filename, 600)
            .await?;

        let _ = sqlx::query(
            "UPDATE works SET export_status = 'ready', export_failure_reason = NULL WHERE id = $1 AND export_status != 'ready'",
        )
        .bind(work_id)
        .execute(pool)
        .await;

        return Ok(ExportStatus::Ready {
            download_url,
            expires_in_seconds: 600,
        });
    }

    // Work-level state machine: check for failed or processing status
    match export_state {
        crate::models::WorkExportState::Processing => {
            // Thundering herd protection: Already processing, return Queued without duplicate job or quota cost
            return Ok(ExportStatus::Queued);
        }
        crate::models::WorkExportState::Failed => {
            let reason = failure_reason
                .unwrap_or_else(|| "Compilation timed out or layout error".to_string());
            return Err(AppError::ValidationError(format!(
                "Document export is currently unavailable for this work: {}. Please notify the author.",
                reason
            )));
        }
        _ => {}
    }

    // Mark status as processing before queuing
    let _ = sqlx::query(
        "UPDATE works SET export_status = 'processing', export_failure_reason = NULL WHERE id = $1",
    )
    .bind(work_id)
    .execute(pool)
    .await;

    queue_export(redis_pool, dispatcher, user_id, work_id, format).await?;
    Ok(ExportStatus::Queued)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_export_format_parse_and_attributes() {
        assert_eq!(ExportFormat::parse("epub").unwrap(), ExportFormat::Epub);
        assert_eq!(ExportFormat::parse("EPUB").unwrap(), ExportFormat::Epub);
        assert_eq!(ExportFormat::parse("pdf").unwrap(), ExportFormat::Pdf);
        assert_eq!(ExportFormat::parse("PDF").unwrap(), ExportFormat::Pdf);

        assert!(ExportFormat::parse("mobi").is_err());
        assert!(ExportFormat::parse("txt").is_err());
        assert!(ExportFormat::parse("").is_err());

        assert_eq!(ExportFormat::Epub.extension(), "epub");
        assert_eq!(ExportFormat::Epub.content_type(), "application/epub+zip");

        assert_eq!(ExportFormat::Pdf.extension(), "pdf");
        assert_eq!(ExportFormat::Pdf.content_type(), "application/pdf");
    }
}
