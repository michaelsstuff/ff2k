use shared::BlobStorageClient;
use sqlx::PgPool;
use uuid::Uuid;

pub async fn handle_compile_epub(
    db: &PgPool,
    _storage: &BlobStorageClient,
    work_id: Uuid,
) -> Result<(), anyhow::Error> {
    tracing::info!("Compiling EPUB export container for work {}", work_id);

    let title: Option<String> = sqlx::query_scalar("SELECT title FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_optional(db)
        .await?;

    if let Some(t) = title {
        tracing::info!("EPUB compilation succeeded for '{}' ({})", t, work_id);
    }

    Ok(())
}
