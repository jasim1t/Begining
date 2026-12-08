use tracing::Instrument;

use tracing_subscriber::EnvFilter;

use hello_rust::{
    db,
    error::AppError,
    state::{AppConfig, AppState},
};

fn main() -> Result<(), AppError> {
    let mut args = std::env::args_os().skip(1);
    if let Some(command) = args.next() {
        if command == "backup" {
            let destination = args
                .next()
                .filter(|_| args.next().is_none())
                .ok_or_else(|| AppError::Config("usage: hello_rust backup DESTINATION".into()))?;
            let database =
                std::env::var_os("DATABASE_PATH").unwrap_or_else(|| "messages.db".into());
            return hello_rust::backup::snapshot(
                std::path::Path::new(&database),
                std::path::Path::new(&destination),
            );
        }
        if command != "hash-admin-token" || args.next().is_some() {
            return Err(AppError::Config(
                "expected hash-admin-token, backup DESTINATION, or no arguments".into(),
            ));
        }
        use std::io::{BufRead, Read};
        let mut token = String::new();
        std::io::stdin()
            .lock()
            .take(1027)
            .read_line(&mut token)
            .map_err(|source| AppError::Io {
                path: "standard input".into(),
                source,
            })?;
        println!(
            "{}",
            hello_rust::hash_admin_token(token.trim_end_matches(['\r', '\n']))?
        );
        return Ok(());
    }
    let config = AppConfig::from_env()?;
    hello_rust::observability::init_logging(
        config.log_format,
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
    );
    let deadline = config.shutdown_timeout;
    let runtime = tokio::runtime::Runtime::new().map_err(|source| AppError::Io {
        path: "Tokio runtime".into(),
        source,
    })?;
    let result=runtime.block_on(async move {
        let db=db::initialize(config.database_path())?;
        let listener=tokio::net::TcpListener::bind(config.bind_addr()).await.map_err(|source|AppError::Io {path:"BIND_ADDR".into(),source})?;
        tracing::info!(address=%listener.local_addr().map_err(|source|AppError::Io {path:"listener".into(),source})?,"server listening");
        hello_rust::server::serve(listener,AppState::new(db,config),shutdown_signal()).await
    }.instrument(tracing::info_span!("service",request_id="system")));
    // Blocking database tasks cannot be cancelled. Bound runtime shutdown as well as HTTP draining.
    runtime.shutdown_timeout(deadline);
    result
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "failed to listen for Ctrl+C");
        }
    };
    let terminate = async {
        match signal(SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutdown signal received");
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!(%error, "failed to listen for Ctrl+C");
    }
    tracing::info!("shutdown signal received");
}
