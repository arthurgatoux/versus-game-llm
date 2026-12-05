use std::net::SocketAddr;

use anyhow::Context;
use sqlx::postgres::PgPoolOptions;
use web::{AppState, Config};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();
    dotenvy::dotenv().ok();
    let env = |name: &str| std::env::var(name).with_context(|| format!("{name} manquante"));
    let config = Config {
        master_key: web::crypto::parse_master_key(&env("MASTER_KEY")?)?,
        openrouter_url: env("OPENROUTER_BASE_URL")
            .unwrap_or_else(|_| llm::openrouter::DEFAULT_BASE_URL.into()),
    };
    let db = PgPoolOptions::new()
        .max_connections(10)
        .connect(&env("DATABASE_URL")?)
        .await
        .context("connexion à PostgreSQL impossible (docker compose up -d ?)")?;
    let state = AppState::new(db, config).await?;
    let bind = env("BIND").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("écoute sur http://{bind}");
    axum::serve(
        listener,
        web::app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
