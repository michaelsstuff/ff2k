use sqlx::PgPool;

pub const ABANDONMENT_THRESHOLD_DAYS: i64 = 180;

/// Returns true if a work has had no activity for at least `ABANDONMENT_THRESHOLD_DAYS` (6 months).
#[allow(dead_code)]
pub fn is_work_stale(
    last_updated: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    (now - last_updated).num_days() >= ABANDONMENT_THRESHOLD_DAYS
}

pub async fn handle_check_abandoned_works(db: &PgPool) -> Result<u64, anyhow::Error> {
    tracing::info!("Running automated check for stale in-progress works (> 6 months inactive)...");

    let query_str = format!(
        r#"
        UPDATE works
        SET completion_status = 'abandoned'::completion_status,
            updated_at = NOW()
        WHERE completion_status = 'in_progress'::completion_status
          AND status = 'published'::work_status
          AND updated_at < NOW() - INTERVAL '{} days'
        "#,
        ABANDONMENT_THRESHOLD_DAYS
    );

    let result = sqlx::query(&query_str).execute(db).await?;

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
    use super::*;
    use chrono::{Duration, Utc};

    #[test]
    fn test_is_work_stale_abandonment() {
        let now = Utc::now();

        // 181 days ago -> stale
        let updated_181_days_ago = now - Duration::days(181);
        assert!(is_work_stale(updated_181_days_ago, now));

        // Exact threshold: 180 days ago -> stale
        let updated_180_days_ago = now - Duration::days(180);
        assert!(is_work_stale(updated_180_days_ago, now));

        // 179 days ago -> not stale yet
        let updated_179_days_ago = now - Duration::days(179);
        assert!(!is_work_stale(updated_179_days_ago, now));

        // Recent update (1 day ago) -> not stale
        let updated_yesterday = now - Duration::days(1);
        assert!(!is_work_stale(updated_yesterday, now));
    }
}
