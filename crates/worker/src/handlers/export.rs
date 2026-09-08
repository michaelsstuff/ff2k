use shared::export::{build_epub_buffer, build_pdf_buffer, ChapterExportData, WorkExportData};
use shared::BlobStorageClient;
use sqlx::{PgPool, Row};
use uuid::Uuid;

async fn load_work_export_data(
    db: &PgPool,
    storage: &BlobStorageClient,
    work_id: Uuid,
) -> Result<Option<WorkExportData>, anyhow::Error> {
    let work_row = sqlx::query(
        r#"
        SELECT id, title, summary, rating::text AS rating, language
        FROM works
        WHERE id = $1 AND status = 'published'
        "#,
    )
    .bind(work_id)
    .fetch_optional(db)
    .await?;

    let work_row = match work_row {
        Some(r) => r,
        None => return Ok(None),
    };

    let title: String = work_row.try_get("title")?;
    let summary: String = work_row.try_get("summary")?;
    let rating: String = work_row.try_get("rating")?;
    let language: String = work_row.try_get("language")?;

    let author_rows = sqlx::query(
        r#"
        SELECT u.username
        FROM work_authors wa
        JOIN users u ON wa.user_id = u.id
        WHERE wa.work_id = $1
        ORDER BY wa.is_owner DESC, u.username ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let authors: Vec<String> = author_rows
        .into_iter()
        .filter_map(|r| r.try_get("username").ok())
        .collect();

    let fandom_rows = sqlx::query(
        r#"
        SELECT f.name
        FROM work_fandoms wf
        JOIN fandoms f ON wf.fandom_id = f.id
        WHERE wf.work_id = $1
        ORDER BY f.name ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let fandoms: Vec<String> = fandom_rows
        .into_iter()
        .filter_map(|r| r.try_get("name").ok())
        .collect();

    let chapter_rows = sqlx::query(
        r#"
        SELECT id, sequence_number, title, s3_blob_path, authors_note_before, authors_note_after
        FROM chapters
        WHERE work_id = $1 AND published_at IS NOT NULL
        ORDER BY sequence_number ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let mut chapters = Vec::new();
    for row in chapter_rows {
        let seq: i32 = row.try_get("sequence_number")?;
        let ch_title: String = row.try_get("title")?;
        let s3_path: Option<String> = row.try_get("s3_blob_path")?;
        let note_before: Option<String> = row.try_get("authors_note_before")?;
        let note_after: Option<String> = row.try_get("authors_note_after")?;

        let content_html = if let Some(path) = s3_path {
            storage.fetch_chapter_html(&path).await.unwrap_or_default()
        } else {
            String::new()
        };

        chapters.push(ChapterExportData {
            sequence_number: seq,
            title: ch_title,
            authors_note_before: note_before,
            authors_note_after: note_after,
            content_html,
        });
    }

    Ok(Some(WorkExportData {
        id: work_id,
        title,
        summary,
        rating,
        language,
        authors: if authors.is_empty() {
            vec!["Anonymous".to_string()]
        } else {
            authors
        },
        fandoms,
        chapters,
    }))
}

pub async fn handle_compile_epub(
    db: &PgPool,
    storage: &BlobStorageClient,
    work_id: Uuid,
) -> Result<(), anyhow::Error> {
    tracing::info!("Compiling EPUB export container for work {}", work_id);

    let data = match load_work_export_data(db, storage, work_id).await? {
        Some(d) => d,
        None => {
            tracing::warn!("Work {} not found or not published, skipping EPUB", work_id);
            return Ok(());
        }
    };

    let title = data.title.clone();
    let epub_bytes = build_epub_buffer(&data)?;
    let key = format!("exports/{}/export.epub", work_id);

    storage
        .upload_export(&key, "application/epub+zip", epub_bytes)
        .await?;

    tracing::info!("EPUB compilation succeeded for '{}' ({})", title, work_id);
    Ok(())
}

pub async fn handle_compile_pdf(
    db: &PgPool,
    storage: &BlobStorageClient,
    work_id: Uuid,
) -> Result<(), anyhow::Error> {
    tracing::info!("Compiling PDF export container for work {}", work_id);

    let data = match load_work_export_data(db, storage, work_id).await? {
        Some(d) => d,
        None => {
            tracing::warn!("Work {} not found or not published, skipping PDF", work_id);
            return Ok(());
        }
    };

    let title = data.title.clone();
    let pdf_bytes = build_pdf_buffer(&data)?;
    let key = format!("exports/{}/export.pdf", work_id);

    storage
        .upload_export(&key, "application/pdf", pdf_bytes)
        .await?;

    tracing::info!("PDF compilation succeeded for '{}' ({})", title, work_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use shared::models::ContentRating;

    #[test]
    fn test_content_rating_display_name() {
        assert_eq!(ContentRating::General.display_name(), "General Audiences");
        assert_eq!(ContentRating::Teen.display_name(), "Teen And Up");
        assert_eq!(ContentRating::Mature.display_name(), "Mature");
        assert_eq!(ContentRating::Explicit.display_name(), "Explicit (18+)");
    }
}
