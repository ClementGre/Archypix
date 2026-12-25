use crate::infra::settings;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use tracing::info;

pub async fn connect(settings: &Arc<Settings>) -> anyhow::Result<PgPool> {
    info!(
        "Connecting to database: {}",
        settings::database_url_masked(&settings)
    );
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&settings::database_url(&settings))
        .await?;
    let version: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::int")
        .fetch_one(&pool)
        .await?;
    anyhow::ensure!(
        version >= 180_000,
        "PostgreSQL 18 or later is required (this server is {}).",
        version / 10_000
    );
    info!("Connected to database");
    Ok(pool)
}

pub async fn run_migrations(pool: &PgPool) -> anyhow::Result<()> {
    info!("Running database migrations...");
    sqlx::migrate!("./migrations").run(pool).await?;
    info!("Migrations complete");
    Ok(())
}
