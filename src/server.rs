use crate::{error::AppError, service::MessageService, state::AppState};
use std::{future::Future, net::SocketAddr, time::Duration};
use tokio::sync::{oneshot, watch};
use tracing::Instrument;

pub async fn retention_job(
    service: MessageService,
    days: u32,
    period: Duration,
    mut stop: watch::Receiver<bool>,
) {
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _=stop.changed()=>break,
            _=ticks.tick()=>match service.retain_days(days).await {
                Ok(count)=>tracing::info!(count,"retention completed"),
                Err(error)=>tracing::error!(%error,"retention failed"),
            }
        }
    }
}

/// Accept a bound listener so tests can use port zero without racing a free-port lookup.
pub async fn serve(
    listener: tokio::net::TcpListener,
    state: AppState,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), AppError> {
    let deadline = state.config.shutdown_timeout;
    let (stopping, stop) = watch::channel(false);
    let retention = state.config.retention_days.map(|days| {
        tokio::spawn(
            retention_job(
                state.service.clone(),
                days.get(),
                Duration::from_secs(3600),
                stop,
            )
            .instrument(tracing::info_span!("retention", request_id = "background")),
        )
    });
    let (trigger, started) = oneshot::channel();
    let server = axum::serve(
        listener,
        crate::routes::router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown.await;
        let _ = trigger.send(());
    });
    let timer = async {
        let _ = started.await;
        tokio::time::sleep(deadline).await;
    };
    let result = tokio::select! {
        result=server=>result.map_err(|source|AppError::Io {path:"HTTP server".into(),source}),
        _=timer=>Err(AppError::ShutdownTimeout),
    };
    let _ = stopping.send(true);
    if let Some(retention) = retention {
        retention.abort();
        let _ = retention.await;
    }
    result
}
