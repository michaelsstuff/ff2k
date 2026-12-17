use sqlx::{PgPool, Row};

pub const DEFAULT_CONFIDENCE_C: f64 = 50.0;
pub const DEFAULT_GLOBAL_RATIO_R: f64 = 0.0;

/// Fetches the current site Bayesian scoring constants `(confidence_c, global_ratio_r)`.
/// Propagates database errors instead of silently falling back to defaults;
/// falls back to `(50.0, 0.0)` only when the singleton row does not exist yet.
pub async fn fetch_site_scoring_constants(db: &PgPool) -> Result<(f64, f64), sqlx::Error> {
    let row: Option<(f64, f64)> = sqlx::query_as(
        "SELECT confidence_c, global_ratio_r FROM site_scoring_constants WHERE id = 1",
    )
    .fetch_optional(db)
    .await?;

    Ok(row.unwrap_or((DEFAULT_CONFIDENCE_C, DEFAULT_GLOBAL_RATIO_R)))
}

/// Derives dynamic site constants (Global Ratio R and Confidence Constant C)
/// and re-aligns bayesian_score across all published works in PostgreSQL.
/// Run periodically (every 12–24h) to avoid MVCC churn while ensuring inactive stories re-align.
pub async fn handle_calculate_bayesian_scores(
    db: &PgPool,
    redis_pool: &deadpool_redis::Pool,
) -> Result<(f64, f64, u64), anyhow::Error> {
    tracing::info!(
        "Calculating dynamic Bayesian site constants and re-aligning published works..."
    );

    // 1. Compute dynamic constants:
    // - Global Ratio (R): Total site likes / total site views across published works
    // - Confidence Constant (C): Median view count over published works where views_count > 0, floor at 50.0
    let row = sqlx::query(
        r#"
        SELECT 
            COALESCE(SUM(likes_count)::FLOAT8 / NULLIF(SUM(views_count)::FLOAT8, 0), 0.0) AS global_ratio,
            GREATEST(
                COALESCE(PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY views_count::FLOAT8), 50.0),
                50.0
            ) AS confidence_c
        FROM works
        WHERE status = 'published' AND views_count > 0
        "#,
    )
    .fetch_optional(db)
    .await?;

    let (global_ratio, confidence_c) = match row {
        Some(r) => {
            let gr: f64 = r.try_get("global_ratio").unwrap_or(0.0);
            let cc: f64 = r.try_get("confidence_c").unwrap_or(50.0);
            (gr, cc)
        }
        None => (0.0, 50.0),
    };

    // 2. Persist new site scoring constants in DB
    sqlx::query(
        r#"
        INSERT INTO site_scoring_constants (id, confidence_c, global_ratio_r, updated_at)
        VALUES (1, $1, $2, NOW())
        ON CONFLICT (id) DO UPDATE
        SET confidence_c = EXCLUDED.confidence_c,
            global_ratio_r = EXCLUDED.global_ratio_r,
            updated_at = NOW()
        "#,
    )
    .bind(confidence_c)
    .bind(global_ratio)
    .execute(db)
    .await?;

    // Also cache scoring constants in Redis for low-latency Like operations
    if let Ok(mut conn) = redis_pool.get().await {
        let _: () = deadpool_redis::redis::cmd("HSET")
            .arg("ff2k:scoring:constants")
            .arg("c")
            .arg(confidence_c)
            .arg("r")
            .arg(global_ratio)
            .query_async(&mut conn)
            .await
            .unwrap_or(());
    }

    // 3. Full-table update on published works so dormant/inactive stories re-align with new baseline
    let rows_affected = sqlx::query(
        r#"
        UPDATE works
        SET bayesian_score = COALESCE(
            (likes_count::FLOAT8 + ($1::FLOAT8 * $2::FLOAT8)) /
            NULLIF(GREATEST(views_count::FLOAT8 + $1::FLOAT8, 0.0), 0.0),
            0.0
        )
        WHERE status = 'published'
        "#,
    )
    .bind(confidence_c)
    .bind(global_ratio)
    .execute(db)
    .await?
    .rows_affected();

    tracing::info!(
        "Bayesian scoring updated: C={:.2}, R={:.6}, works re-aligned={}",
        confidence_c,
        global_ratio,
        rows_affected
    );

    Ok((confidence_c, global_ratio, rows_affected))
}

/// Calculates the weighted Bayesian quality score for a work given site constants C and R.
#[allow(dead_code)]
pub fn calculate_bayesian_score(likes: i32, views: i32, c: f64, r: f64) -> f64 {
    let likes_f = likes as f64;
    let views_f = views as f64;
    let denominator = views_f + c;
    if denominator <= 0.0 {
        return 0.0;
    }
    (likes_f + (c * r)) / denominator
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bayesian_scoring_dampening() {
        let c = 50.0;
        let r = 0.10; // 10% global site conversion

        // Work A: 2 likes out of 2 views (100% conversion, tiny sample)
        let score_a = calculate_bayesian_score(2, 2, c, r);

        // Work B: 100 likes out of 500 views (20% conversion, high volume sample)
        let score_b = calculate_bayesian_score(100, 500, c, r);

        // Work C: 1 like out of 200 views (0.5% conversion)
        let score_c = calculate_bayesian_score(1, 200, c, r);

        // Work B with substantial sample size and solid conversion should outrank Work A's 2-view spike
        assert!(
            score_b > score_a,
            "Substantial sample size should outrank tiny 2-view spike"
        );
        assert!(
            score_a > score_c,
            "Tiny 100% conversion should still outrank poor conversion"
        );

        // Zero views / zero likes should match global baseline
        let score_zero = calculate_bayesian_score(0, 0, c, r);
        assert!((score_zero - r).abs() < 1e-6);
    }
}
