use worker::handlers;

use deadpool_redis::{redis::AsyncCommands, Config as RedisConfig, Runtime};
use shared::{config::AppConfig, queue::REDIS_JOB_QUEUE, BackgroundJob, BlobStorageClient};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 {
        let mode = &args[1];
        if mode == "--compile-pdf" || mode == "--compile-epub" {
            let work_id: uuid::Uuid = args[2].parse()?;
            let config = AppConfig::load_from_env()?;
            let db = PgPoolOptions::new()
                .max_connections(2)
                .acquire_timeout(Duration::from_secs(5))
                .connect(&config.database_url)
                .await?;
            let storage = BlobStorageClient::new(&config).await;

            if mode == "--compile-pdf" {
                handlers::export::handle_compile_pdf(&db, &storage, work_id).await?;
            } else {
                handlers::export::handle_compile_epub(&db, &storage, work_id).await?;
            }
            return Ok(());
        }
    }

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,worker=debug".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let config = AppConfig::load_from_env()?;
    tracing::info!(
        "Starting Background Worker Node (Redis: {}, DB: {})",
        config.redis_url,
        config.database_url
    );

    let db = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&config.database_url)
        .await?;

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis_pool = redis_cfg.create_pool(Some(Runtime::Tokio1))?;
    let storage = BlobStorageClient::new(&config).await;

    tracing::info!(
        "Worker successfully connected to Redis and PostgreSQL. Listening on queues '{}' and '{}'...",
        REDIS_JOB_QUEUE,
        shared::queue::REDIS_EXPORT_JOB_QUEUE
    );

    let mut shutdown_signal = tokio::spawn(wait_for_shutdown());
    let mut stale_check_interval = tokio::time::interval(Duration::from_secs(3600));
    let mut views_flush_interval = tokio::time::interval(Duration::from_secs(30));
    let mut likes_flush_interval = tokio::time::interval(Duration::from_secs(30));
    let mut constants_calc_interval = tokio::time::interval(Duration::from_secs(12 * 3600));
    let mut pmi_calc_interval = tokio::time::interval(Duration::from_secs(6 * 3600));

    loop {
        tokio::select! {
            _ = &mut shutdown_signal => {
                tracing::info!("Received shutdown signal, worker loop terminating...");
                break;
            }
            _ = stale_check_interval.tick() => {
                if try_acquire_lock(&redis_pool, "ff2k:lock:check_abandoned_works", 1800).await {
                    if let Err(e) = handlers::abandonment::handle_check_abandoned_works(&db).await {
                        tracing::error!("Periodic stale works abandonment check failed: {:?}", e);
                    }
                    if let Err(e) = handlers::email::handle_prune_expired_auth_tokens(&db).await {
                        tracing::error!("Periodic auth token cleanup failed: {:?}", e);
                    }
                } else {
                    tracing::debug!("Stale works abandonment check skipped; locked by another worker");
                }
            }
            _ = views_flush_interval.tick() => {
                if let Err(e) = handlers::views::handle_flush_views(&db, &redis_pool).await {
                    tracing::error!("Periodic story views batch flush failed: {:?}", e);
                }
            }
            _ = likes_flush_interval.tick() => {
                if let Err(e) = handlers::likes::handle_flush_likes(&db, &redis_pool).await {
                    tracing::error!("Periodic story likes batch flush failed: {:?}", e);
                }
            }
            _ = constants_calc_interval.tick() => {
                if try_acquire_lock(&redis_pool, "ff2k:lock:calculate_bayesian_scores", 1800).await {
                    if let Err(e) = handlers::scoring::handle_calculate_bayesian_scores(&db, &redis_pool).await {
                        tracing::error!("Periodic Bayesian scoring calculation failed: {:?}", e);
                    }
                } else {
                    tracing::debug!("Bayesian scoring calculation skipped; locked by another worker");
                }
            }
            _ = pmi_calc_interval.tick() => {
                if try_acquire_lock(&redis_pool, "ff2k:lock:compute_recommendation_pmi", 1800).await {
                    if let Err(e) = handlers::recommendations::handle_compute_recommendation_pmi(&db).await {
                        tracing::error!("Periodic recommendation PMI calculation failed: {:?}", e);
                    }
                } else {
                    tracing::debug!("Recommendation PMI calculation skipped; locked by another worker");
                }
            }
            res = poll_and_execute_job(&db, &redis_pool, &storage, &config) => {
                if let Err(e) = res {
                    tracing::error!("Error executing background job: {:?}", e);
                    tokio::time::sleep(Duration::from_millis(1000)).await;
                }
            }
        }
    }

    Ok(())
}

async fn try_acquire_lock(
    redis_pool: &deadpool_redis::Pool,
    lock_key: &str,
    ttl_seconds: usize,
) -> bool {
    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(_) => return false,
    };

    let result: Option<String> = deadpool_redis::redis::cmd("SET")
        .arg(lock_key)
        .arg("1")
        .arg("NX")
        .arg("EX")
        .arg(ttl_seconds)
        .query_async(&mut conn)
        .await
        .unwrap_or(None);

    result.is_some()
}

async fn poll_and_execute_job(
    db: &sqlx::PgPool,
    redis_pool: &deadpool_redis::Pool,
    storage: &BlobStorageClient,
    config: &AppConfig,
) -> Result<(), anyhow::Error> {
    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("Redis connection pool error: {:?}", e);
            tokio::time::sleep(Duration::from_secs(2)).await;
            return Ok(());
        }
    };

    // 1. Atomically pop from delayed queue for retry jobs whose scheduled time has passed
    let now_ts = chrono::Utc::now().timestamp();
    let pop_delayed_script = r#"
        local key = KEYS[1]
        local max_score = ARGV[1]
        local items = redis.call('ZRANGEBYSCORE', key, '-inf', max_score, 'LIMIT', 0, 1)
        if #items > 0 then
            redis.call('ZREM', key, items[1])
            return items[1]
        end
        return nil
    "#;

    let delayed_payload: Option<String> = deadpool_redis::redis::cmd("EVAL")
        .arg(pop_delayed_script)
        .arg(1)
        .arg(shared::queue::REDIS_DELAYED_JOB_QUEUE)
        .arg(now_ts)
        .query_async(&mut conn)
        .await
        .unwrap_or(None);

    let job_payload = if let Some(p) = delayed_payload {
        Some(p)
    } else {
        // 2. Check main job queue
        let main_payload: Option<String> = conn.lpop(REDIS_JOB_QUEUE, None).await?;
        if main_payload.is_some() {
            main_payload
        } else {
            // 3. Check dedicated export job queue
            conn.lpop(shared::queue::REDIS_EXPORT_JOB_QUEUE, None)
                .await?
        }
    };

    let job_payload = match job_payload {
        Some(p) => p,
        None => {
            // All queues are empty, sleep briefly
            tokio::time::sleep(Duration::from_millis(500)).await;
            return Ok(());
        }
    };

    let job: BackgroundJob = match serde_json::from_str(&job_payload) {
        Ok(j) => j,
        Err(e) => {
            tracing::error!(
                "Failed to deserialize job payload '{}': {:?}",
                job_payload,
                e
            );
            return Ok(());
        }
    };

    match &job {
        BackgroundJob::SendTransactionalEmail {
            kind, retry_count, ..
        } => {
            tracing::info!(
                email_type = kind.label(),
                retry_count = retry_count,
                "Processing transactional email job"
            );
        }
        other => tracing::info!("Processing job: {:?}", other),
    }

    match job {
        BackgroundJob::FingerprintWork {
            work_id,
            chapter_id,
        } => {
            handlers::plagiarism::handle_fingerprint_work(db, storage, work_id, chapter_id).await?;
        }
        BackgroundJob::NotifySubscribers {
            work_id,
            chapter_title,
            chapter_sequence,
        } => {
            handlers::notifications::handle_notify_subscribers(
                db,
                work_id,
                chapter_title,
                chapter_sequence,
            )
            .await?;
        }
        BackgroundJob::CompileEpub {
            work_id,
            retry_count,
            requesting_user_id,
        } => {
            execute_isolated_export(
                db,
                redis_pool,
                "--compile-epub",
                work_id,
                retry_count,
                requesting_user_id,
                BackgroundJob::CompileEpub {
                    work_id,
                    retry_count,
                    requesting_user_id,
                },
            )
            .await?;
        }
        BackgroundJob::CompilePdf {
            work_id,
            retry_count,
            requesting_user_id,
        } => {
            execute_isolated_export(
                db,
                redis_pool,
                "--compile-pdf",
                work_id,
                retry_count,
                requesting_user_id,
                BackgroundJob::CompilePdf {
                    work_id,
                    retry_count,
                    requesting_user_id,
                },
            )
            .await?;
        }
        BackgroundJob::CreateHelpdeskTicket { report_id } => {
            let _ = handlers::helpdesk::handle_create_helpdesk_ticket(
                db,
                Some(storage),
                config,
                report_id,
            )
            .await?;
        }
        BackgroundJob::CheckAbandonedWorks => {
            handlers::abandonment::handle_check_abandoned_works(db).await?;
        }
        BackgroundJob::FlushViews => {
            handlers::views::handle_flush_views(db, redis_pool).await?;
        }
        BackgroundJob::FlushLikes => {
            handlers::likes::handle_flush_likes(db, redis_pool).await?;
        }
        BackgroundJob::CalculateBayesianScores => {
            handlers::scoring::handle_calculate_bayesian_scores(db, redis_pool).await?;
        }
        BackgroundJob::AnalyzeWorkTaste { work_id } => {
            handlers::recommendations::handle_analyze_work_taste(db, storage, config, work_id)
                .await?;
        }
        BackgroundJob::ComputeRecommendationPmi => {
            handlers::recommendations::handle_compute_recommendation_pmi(db).await?;
        }
        BackgroundJob::SendTransactionalEmail {
            to_email,
            kind,
            retry_count,
        } => {
            handlers::email::handle_send_transactional_email(
                redis_pool,
                config,
                to_email,
                kind,
                retry_count,
            )
            .await?;
        }
    }

    Ok(())
}

async fn execute_isolated_export(
    db: &sqlx::PgPool,
    redis_pool: &deadpool_redis::Pool,
    mode_flag: &str,
    work_id: uuid::Uuid,
    retry_count: u32,
    requesting_user_id: Option<uuid::Uuid>,
    job: BackgroundJob,
) -> Result<(), anyhow::Error> {
    let current_exe = std::env::current_exe()?;
    let mut child = tokio::process::Command::new(current_exe)
        .arg(mode_flag)
        .arg(work_id.to_string())
        .kill_on_drop(true)
        .spawn()?;

    let timeout_duration = Duration::from_secs(30);
    match tokio::time::timeout(timeout_duration, child.wait()).await {
        Ok(Ok(status)) if status.success() => {
            tracing::info!("Isolated export succeeded for work {}", work_id);
            let _ = sqlx::query(
                "UPDATE works SET export_status = 'ready', export_failure_reason = NULL WHERE id = $1",
            )
            .bind(work_id)
            .execute(db)
            .await;
        }
        Ok(Ok(status)) => {
            let reason = format!(
                "Export process exited with non-zero status {:?}",
                status.code()
            );
            tracing::warn!("{} for work {}", reason, work_id);
            handle_compilation_failure(
                db,
                redis_pool,
                work_id,
                &reason,
                retry_count,
                requesting_user_id,
                job,
            )
            .await?;
        }
        Ok(Err(e)) => {
            let reason = format!("Export process execution error: {}", e);
            tracing::error!("{} for work {}", reason, work_id);
            handle_compilation_failure(
                db,
                redis_pool,
                work_id,
                &reason,
                retry_count,
                requesting_user_id,
                job,
            )
            .await?;
        }
        Err(_) => {
            let reason = "Export compilation exceeded 30 seconds (TimeoutExceeded)".to_string();
            tracing::warn!("{} for work {}, killing child process", reason, work_id);
            let _ = child.kill().await;
            handle_compilation_failure(
                db,
                redis_pool,
                work_id,
                &reason,
                retry_count,
                requesting_user_id,
                job,
            )
            .await?;
        }
    }

    Ok(())
}

async fn handle_compilation_failure(
    db: &sqlx::PgPool,
    redis_pool: &deadpool_redis::Pool,
    work_id: uuid::Uuid,
    reason: &str,
    retry_count: u32,
    requesting_user_id: Option<uuid::Uuid>,
    job: BackgroundJob,
) -> Result<(), anyhow::Error> {
    let next_retry = retry_count + 1;
    if next_retry >= 3 {
        tracing::error!(
            "Export compilation permanently failed for work {} after {} attempts: {}",
            work_id,
            next_retry,
            reason
        );
        let _ = sqlx::query(
            "UPDATE works SET export_status = 'failed', export_failure_reason = $1 WHERE id = $2",
        )
        .bind(reason)
        .bind(work_id)
        .execute(db)
        .await;

        if let Some(user_id) = requesting_user_id {
            let _ =
                shared::services::export_service::decrement_export_quota(redis_pool, user_id).await;
            tracing::info!(
                "Refunded export quota to user {} due to failed work {}",
                user_id,
                work_id
            );
        }
    } else {
        let next_job = match job {
            BackgroundJob::CompilePdf {
                work_id,
                requesting_user_id,
                ..
            } => BackgroundJob::CompilePdf {
                work_id,
                retry_count: next_retry,
                requesting_user_id,
            },
            BackgroundJob::CompileEpub {
                work_id,
                requesting_user_id,
                ..
            } => BackgroundJob::CompileEpub {
                work_id,
                retry_count: next_retry,
                requesting_user_id,
            },
            other => other,
        };

        let serialized = serde_json::to_string(&next_job)?;
        let retry_at = chrono::Utc::now().timestamp() + 120; // 2-minute delay

        let mut conn = redis_pool.get().await?;
        let _: () = deadpool_redis::redis::cmd("ZADD")
            .arg(shared::queue::REDIS_DELAYED_JOB_QUEUE)
            .arg(retry_at)
            .arg(serialized)
            .query_async(&mut conn)
            .await?;

        tracing::info!(
            "Rescheduled export job for work {} in delayed queue (attempt {}/3, retry in 120s)",
            work_id,
            next_retry
        );
    }

    Ok(())
}

async fn wait_for_shutdown() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("Failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
