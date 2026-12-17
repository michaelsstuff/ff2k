use shared::{
    config::AppConfig,
    mailer::{send_transactional_email, TransactionalEmailKind},
    queue::REDIS_DELAYED_JOB_QUEUE,
    BackgroundJob,
};

const MAX_EMAIL_RETRIES: u32 = 3;

pub async fn handle_send_transactional_email(
    redis_pool: &deadpool_redis::Pool,
    config: &AppConfig,
    to_email: String,
    kind: TransactionalEmailKind,
    retry_count: u32,
) -> anyhow::Result<()> {
    match send_transactional_email(config, &to_email, &kind).await {
        Ok(()) => Ok(()),
        Err(err) => {
            let next_retry = retry_count + 1;
            let domain = to_email
                .rsplit_once('@')
                .map(|(_, d)| d.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            if next_retry >= MAX_EMAIL_RETRIES {
                tracing::error!(
                    email_type = kind.label(),
                    recipient_domain = domain,
                    attempt = next_retry,
                    error = %err,
                    "Transactional email permanently failed after max retries"
                );
                return Ok(());
            }

            let delay_secs = if next_retry == 1 { 30 } else { 120 };
            let retry_at = chrono::Utc::now().timestamp() + delay_secs;
            let next_job = BackgroundJob::SendTransactionalEmail {
                to_email,
                kind: kind.clone(),
                retry_count: next_retry,
            };
            let serialized = serde_json::to_string(&next_job)?;
            let mut conn = redis_pool.get().await?;
            let _: () = deadpool_redis::redis::cmd("ZADD")
                .arg(REDIS_DELAYED_JOB_QUEUE)
                .arg(retry_at)
                .arg(serialized)
                .query_async(&mut conn)
                .await?;

            tracing::warn!(
                email_type = kind.label(),
                recipient_domain = domain,
                attempt = next_retry,
                retry_in_secs = delay_secs,
                error = %err,
                "Rescheduled transactional email delivery in delayed queue"
            );
            Ok(())
        }
    }
}

pub async fn handle_prune_expired_auth_tokens(db: &sqlx::PgPool) -> anyhow::Result<()> {
    let deleted = sqlx::query(
        r#"
        DELETE FROM auth_action_tokens
        WHERE (expires_at < NOW() - INTERVAL '7 days')
           OR (consumed_at IS NOT NULL AND consumed_at < NOW() - INTERVAL '7 days')
        "#,
    )
    .execute(db)
    .await?
    .rows_affected();

    if deleted > 0 {
        tracing::info!(
            deleted_tokens = deleted,
            "Pruned expired/consumed auth_action_tokens"
        );
    }
    Ok(())
}
