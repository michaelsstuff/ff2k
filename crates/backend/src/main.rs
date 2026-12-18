use backend::{routes, services, state::AppState};
use deadpool_redis::{Config as RedisConfig, Runtime};
use shared::config::AppConfig;
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use tower_http::{
    compression::CompressionLayer,
    cors::{Any, CorsLayer},
    trace::TraceLayer,
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,backend=debug,tower_http=info".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let config = AppConfig::load_from_env()?;
    tracing::info!("Initializing Database & Redis connections...");

    let db = PgPoolOptions::new()
        .max_connections(25)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&config.database_url)
        .await?;

    tracing::info!("Running database migrations...");
    sqlx::migrate!("../../migrations").run(&db).await?;

    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = redis_cfg.create_pool(Some(Runtime::Tokio1))?;

    let storage = shared::BlobStorageClient::new(&config).await;
    let state = AppState::new(db, redis, config.clone(), storage);

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = routes::create_router(state.clone())
        .layer(TraceLayer::new_for_http())
        .layer(CompressionLayer::new())
        .layer(cors);

    // Spawn background task for bulk-flushing dirty reading progress from Redis to PostgreSQL
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let flush_state = state.clone();
    let flusher_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    if let Err(e) =
                        services::reading_progress_service::flush_dirty_progress_batch(&flush_state, 500)
                            .await
                    {
                        tracing::warn!("Periodic progress flush error: {:?}", e);
                    }
                }
                _ = shutdown_rx.changed() => {
                    tracing::info!("Background progress flusher stopping for graceful shutdown...");
                    break;
                }
            }
        }
    });

    let bind_addr = format!("{}:{}", config.server_host, config.server_port);
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    tracing::info!("FF2K Axum Monolith listening on http://{}", bind_addr);

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    // Signal background flusher to exit cleanly so no in-flight batch is aborted mid-write
    let _ = shutdown_tx.send(true);
    if let Err(e) = flusher_handle.await {
        tracing::warn!("Background progress flusher join error: {:?}", e);
    }

    // Drain remaining dirty progress in bounded batches
    let mut total_flushed = 0usize;
    for _ in 0..50 {
        match services::reading_progress_service::flush_dirty_progress_batch(&state, 1000).await {
            Ok(0) => break,
            Ok(n) => total_flushed += n,
            Err(e) => {
                tracing::warn!("Final reading progress flush error: {:?}", e);
                break;
            }
        }
    }
    tracing::info!(total_flushed, "Final reading progress flush completed.");

    Ok(())
}

async fn shutdown_signal() {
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
        _ = ctrl_c => {
            tracing::info!("Received Ctrl+C, initiating graceful shutdown...");
        },
        _ = terminate => {
            tracing::info!("Received SIGTERM, initiating graceful shutdown...");
        },
    }
}
