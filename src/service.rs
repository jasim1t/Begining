use crate::{
    db,
    error::AppError,
    models::{ContactForm, MessagePage, MessageQuery},
    rate_limit::ContactRateLimiter,
    repository::MessageRepository,
};
use std::{net::IpAddr, sync::Arc};

pub trait Clock: Send + Sync {
    fn now(&self) -> Result<i64, AppError>;
}
pub struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> Result<i64, AppError> {
        db::now()
    }
}

#[derive(Clone)]
pub struct MessageService {
    repository: Arc<dyn MessageRepository>,
    clock: Arc<dyn Clock>,
    metrics: Arc<crate::observability::Metrics>,
    contact_limiter: ContactRateLimiter,
    storage_slot: Arc<tokio::sync::Semaphore>,
}
impl MessageService {
    pub fn new(repository: Arc<dyn MessageRepository>) -> Self {
        Self::with_clock(repository, Arc::new(SystemClock))
    }
    pub fn with_clock(repository: Arc<dyn MessageRepository>, clock: Arc<dyn Clock>) -> Self {
        Self {
            repository,
            clock,
            metrics: crate::observability::shared_metrics(),
            contact_limiter: ContactRateLimiter::new(),
            storage_slot: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }
    pub(crate) fn with_metrics(
        repository: Arc<dyn MessageRepository>,
        metrics: Arc<crate::observability::Metrics>,
    ) -> Self {
        let mut service = Self::new(repository);
        service.metrics = metrics;
        service
    }
    pub(crate) fn check_contact_limit(&self, ip: IpAddr) -> Result<(), AppError> {
        self.contact_limiter.check(ip)
    }
    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&dyn MessageRepository) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        // Wait asynchronously before starting a blocking task. Retain the slot until SQLite
        // finishes even when the HTTP timeout drops its future.
        let slot = self
            .storage_slot
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| AppError::Unavailable)?;
        let repository = self.repository.clone();
        // Owned captures satisfy 'static while the blocking task outlives this stack frame.
        let metrics = self.metrics.clone();
        let span = tracing::Span::current();
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let _entered = span.enter();
            let result = operation(repository.as_ref());
            if let Err(AppError::Database(_)) = &result {
                metrics
                    .db_errors
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            result
        })
        .await?
    }
    pub async fn submit(&self, form: ContactForm) -> Result<String, AppError> {
        let message = form.validate()?;
        let reply = format!(
            "Thanks, {}! Your message was received.",
            message.name.as_str()
        );
        let time = self.clock.now()?;
        let metrics = self.metrics.clone();
        self.run(move |repository| {
            repository.insert(message, time)?;
            metrics
                .messages_stored
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        })
        .await?;
        Ok(reply)
    }
    pub async fn list(&self, query: MessageQuery) -> Result<MessagePage, AppError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 200);
        if query.before_id.is_some_and(|id| id <= 0) {
            return Err(AppError::InvalidRequest(
                "before_id must be a positive integer.".into(),
            ));
        }
        self.run(move |repository| repository.list(limit, query.before_id))
            .await
    }
    pub async fn mark_read(&self, id: i64) -> Result<(), AppError> {
        self.run(move |repository| repository.mark_read(id)).await
    }
    pub async fn delete(&self, id: i64) -> Result<(), AppError> {
        self.run(move |repository| repository.delete(id)).await
    }
    pub async fn ready(&self) -> Result<(), AppError> {
        self.run(|repository| repository.ready()).await
    }
    pub async fn retain_days(&self, days: u32) -> Result<usize, AppError> {
        let cutoff = self.clock.now()?.saturating_sub(i64::from(days) * 86_400);
        self.run(move |repository| repository.purge_before(cutoff))
            .await
    }
}
