use std::net::SocketAddr;
use std::sync::Arc;

use chat_push_relay::config::Config;
use chat_push_relay::{router, Relay};
use tracing_subscriber::EnvFilter;

async fn shutdown_signal() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {},
        () = terminate => {},
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .json()
        .init();

    let config = Config::from_env()?;
    let relay = Relay::new(&config)?;

    if std::env::args().nth(1).as_deref() == Some("issue-key") {
        println!("{}", relay.keys.issue());
        return Ok(());
    }

    tracing::info!(
        apns = config.apns.is_some(),
        fcm = config.fcm.is_some(),
        per_minute = config.per_minute,
        "relay starting"
    );
    let listener =
        tokio::net::TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], config.port))).await?;
    axum::serve(listener, router(Arc::new(relay)))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}
