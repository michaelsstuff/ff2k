use crate::state::AppState;
use shared::{queue::BackgroundJob, AppError, AppResult};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

pub enum ExportResult {
    Ready {
        bytes: Vec<u8>,
        content_type: &'static str,
        filename: String,
    },
    Queued,
}

pub struct WorkExportStatus {
    pub epub_available: bool,
    pub pdf_available: bool,
}

/// Checks whether exports exist for a work.
pub async fn get_work_export_status(
    state: &AppState,
    work_id: Uuid,
) -> AppResult<WorkExportStatus> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM works WHERE id = $1 AND status = 'published')",
    )
    .bind(work_id)
    .fetch_one(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    if !exists {
        return Err(AppError::NotFound(
            "Work not found or not published".to_string(),
        ));
    }

    let epub_key = format!("exports/{}/export.epub", work_id);
    let pdf_key = format!("exports/{}/export.pdf", work_id);

    let epub_available = state
        .storage()
        .export_exists(&epub_key)
        .await
        .unwrap_or(false);
    let pdf_available = state
        .storage()
        .export_exists(&pdf_key)
        .await
        .unwrap_or(false);

    Ok(WorkExportStatus {
        epub_available,
        pdf_available,
    })
}

/// Queues compilation of a work export after checking user quota.
pub async fn queue_export(
    state: &AppState,
    user_id: Uuid,
    work_id: Uuid,
    format: ExportFormat,
) -> AppResult<()> {
    shared::export::check_and_increment_export_quota(state.redis(), user_id).await?;

    let job = match format {
        ExportFormat::Epub => BackgroundJob::CompileEpub { work_id },
        ExportFormat::Pdf => BackgroundJob::CompilePdf { work_id },
    };

    state.dispatcher().dispatch(job).await?;
    Ok(())
}

/// Requests an export. If already generated in storage, returns `Ready` with bytes.
/// If not ready, checks quota, dispatches a compilation job, and returns `Queued`.
pub async fn request_export(
    state: &AppState,
    user_id: Uuid,
    work_id: Uuid,
    slug: &str,
    format: ExportFormat,
) -> AppResult<ExportResult> {
    let ext = format.extension();
    let key = format!("exports/{}/export.{}", work_id, ext);

    if state.storage().export_exists(&key).await.unwrap_or(false) {
        let bytes = state.storage().fetch_export(&key).await?;
        let filename = format!("{}.{}", slug, ext);
        Ok(ExportResult::Ready {
            bytes,
            content_type: format.content_type(),
            filename,
        })
    } else {
        queue_export(state, user_id, work_id, format).await?;
        Ok(ExportResult::Queued)
    }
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
