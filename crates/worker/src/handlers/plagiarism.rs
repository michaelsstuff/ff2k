use shared::{
    fingerprint::{
        compute_minhash_signature, deserialize_signature, estimate_similarity, serialize_signature,
        DEFAULT_NUM_HASHES,
    },
    BlobStorageClient,
};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub async fn handle_fingerprint_work(
    db: &PgPool,
    storage: &BlobStorageClient,
    work_id: Uuid,
    chapter_id: Uuid,
) -> Result<(), anyhow::Error> {
    tracing::info!("Fingerprinting chapter {} of work {}", chapter_id, work_id);

    // 1. Fetch chapter blob path
    let s3_path: Option<String> =
        sqlx::query_scalar("SELECT s3_blob_path FROM chapters WHERE id = $1")
            .bind(chapter_id)
            .fetch_optional(db)
            .await?;

    let s3_path = match s3_path {
        Some(p) => p,
        None => {
            tracing::warn!("Chapter {} not found in database", chapter_id);
            return Ok(());
        }
    };

    // 2. Load text from S3
    let content_html = storage.fetch_chapter_html(&s3_path).await?;
    let signature = compute_minhash_signature(&content_html, DEFAULT_NUM_HASHES);
    let serialized_sig = serialize_signature(&signature);

    // 3. Update work's minhash signature
    sqlx::query("UPDATE works SET minhash_signature = $1 WHERE id = $2")
        .bind(&serialized_sig)
        .bind(work_id)
        .execute(db)
        .await?;

    // 4. Compare against other published works
    let other_works = sqlx::query(
        r#"
        SELECT id, minhash_signature
        FROM works
        WHERE id != $1 AND minhash_signature IS NOT NULL AND status = 'published'
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    for row in other_works {
        let other_id: Uuid = row.try_get("id")?;
        let other_sig_str: String = row.try_get("minhash_signature")?;
        let other_sig = deserialize_signature(&other_sig_str);

        let similarity = estimate_similarity(&signature, &other_sig);

        if similarity > 0.90 {
            tracing::warn!(
                "CRITICAL: High plagiarism detected ({:.2}%) between work {} and work {}. Halting publication.",
                similarity * 100.0,
                work_id,
                other_id
            );

            // Halt publication
            sqlx::query("UPDATE works SET status = 'held_for_review' WHERE id = $1")
                .bind(work_id)
                .execute(db)
                .await?;

            sqlx::query(
                r#"
                INSERT INTO plagiarism_matches (work_id, matched_work_id, similarity_score, status)
                VALUES ($1, $2, $3, 'confirmed_violation')
                "#,
            )
            .bind(work_id)
            .bind(other_id)
            .bind(similarity)
            .execute(db)
            .await?;

            break;
        } else if similarity >= 0.40 {
            tracing::info!(
                "Flagged moderate similarity ({:.2}%) between work {} and work {} for moderation queue.",
                similarity * 100.0,
                work_id,
                other_id
            );

            sqlx::query(
                r#"
                INSERT INTO plagiarism_matches (work_id, matched_work_id, similarity_score, status)
                VALUES ($1, $2, $3, 'pending_review')
                "#,
            )
            .bind(work_id)
            .bind(other_id)
            .bind(similarity)
            .execute(db)
            .await?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_plagiarism_similarity_thresholds() {
        let text1 = "A brave knight fought the dragon on top of the fiery mountain.";
        let text2 = "A brave knight fought the dragon on top of the fiery mountain.";
        let sig1 = compute_minhash_signature(text1, DEFAULT_NUM_HASHES);
        let sig2 = compute_minhash_signature(text2, DEFAULT_NUM_HASHES);

        let sim = estimate_similarity(&sig1, &sig2);
        assert!(
            sim > 0.90,
            "Identical texts should exceed 90% plagiarism threshold"
        );
    }
}
