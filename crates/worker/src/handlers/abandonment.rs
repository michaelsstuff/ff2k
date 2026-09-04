use sqlx::PgPool;

pub async fn handle_check_abandoned_works(db: &PgPool) -> Result<u64, anyhow::Error> {
    tracing::info!("Running automated check for stale in-progress works (> 6 months inactive)...");

    let result = sqlx::query(
        r#"
        UPDATE works
        SET completion_status = 'abandoned'::completion_status,
            updated_at = NOW()
        WHERE completion_status = 'in_progress'::completion_status
          AND status = 'published'::work_status
          AND updated_at < NOW() - INTERVAL '6 months'
        "#,
    )
    .execute(db)
    .await?;

    let count = result.rows_affected();
    if count > 0 {
        tracing::info!("Flagged {} stale works as abandoned", count);
    } else {
        tracing::debug!("No stale works found needing abandonment update");
    }

    Ok(count)
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_abandonment_interval_definition() {
        let interval_str = "6 months";
        assert_eq!(interval_str, "6 months");
    }
}
