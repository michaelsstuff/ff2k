use worker::handlers;

use deadpool_redis::{redis::AsyncCommands, Config as RedisConfig, Runtime};
use shared::{config::AppConfig, queue::REDIS_JOB_QUEUE, BackgroundJob, BlobStorageClient};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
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
        "Worker successfully connected to Redis and PostgreSQL. Listening on queue '{}'...",
        REDIS_JOB_QUEUE
    );

    let mut shutdown_signal = tokio::spawn(wait_for_shutdown());
    let mut stale_check_interval = tokio::time::interval(Duration::from_secs(3600));
    let mut views_flush_interval = tokio::time::interval(Duration::from_secs(30));
    let mut constants_calc_interval = tokio::time::interval(Duration::from_secs(12 * 3600));

    loop {
        tokio::select! {
            _ = &mut shutdown_signal => {
                tracing::info!("Received shutdown signal, worker loop terminating...");
                break;
            }
            _ = stale_check_interval.tick() => {
                if let Err(e) = handlers::abandonment::handle_check_abandoned_works(&db).await {
                    tracing::error!("Periodic stale works abandonment check failed: {:?}", e);
                }
            }
            _ = views_flush_interval.tick() => {
                if let Err(e) = handlers::views::handle_flush_views(&db, &redis_pool).await {
                    tracing::error!("Periodic story views batch flush failed: {:?}", e);
                }
            }
            _ = constants_calc_interval.tick() => {
                if let Err(e) = handlers::scoring::handle_calculate_bayesian_scores(&db, &redis_pool).await {
                    tracing::error!("Periodic Bayesian scoring calculation failed: {:?}", e);
                }
            }
            res = poll_and_execute_job(&db, &redis_pool, &storage) => {
                if let Err(e) = res {
                    tracing::error!("Error executing background job: {:?}", e);
                    tokio::time::sleep(Duration::from_millis(1000)).await;
                }
            }
        }
    }

    Ok(())
}

async fn poll_and_execute_job(
    db: &sqlx::PgPool,
    redis_pool: &deadpool_redis::Pool,
    storage: &BlobStorageClient,
) -> Result<(), anyhow::Error> {
    let mut conn = match redis_pool.get().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("Redis connection pool error: {:?}", e);
            tokio::time::sleep(Duration::from_secs(2)).await;
            return Ok(());
        }
    };

    // Pop next job from Redis queue
    let job_payload: Option<String> = conn.lpop(REDIS_JOB_QUEUE, None).await?;

    let job_payload = match job_payload {
        Some(p) => p,
        None => {
            // Queue is empty, sleep for a short duration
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

    tracing::info!("Processing job: {:?}", job);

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
        BackgroundJob::CompileEpub { work_id } => {
            handlers::export::handle_compile_epub(db, storage, work_id).await?;
        }
        BackgroundJob::CompilePdf { work_id } => {
            handlers::export::handle_compile_pdf(db, storage, work_id).await?;
        }
        BackgroundJob::CheckAbandonedWorks => {
            handlers::abandonment::handle_check_abandoned_works(db).await?;
        }
        BackgroundJob::FlushViews => {
            handlers::views::handle_flush_views(db, redis_pool).await?;
        }
        BackgroundJob::CalculateBayesianScores => {
            handlers::scoring::handle_calculate_bayesian_scores(db, redis_pool).await?;
        }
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
