use axum::{
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use hello_rust::{
    domain::NewMessage,
    error::AppError,
    models::MessagePage,
    repository::{MemoryRepository, MessageRepository},
    routes,
    state::{AppConfig, AppState},
};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};
use tower::ServiceExt;
fn request(path: &str, token: bool) -> Request<Body> {
    let mut builder = Request::builder()
        .uri(path)
        .header("x-request-id", "operations-test");
    if token {
        builder = builder.header("x-admin-token", "test-admin-token");
    }
    let mut request = builder.body(Body::empty()).unwrap();
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:12345".parse::<std::net::SocketAddr>().unwrap(),
    ));
    request
}
fn app(repository: Arc<dyn MessageRepository>) -> axum::Router {
    routes::router(AppState::with_repository(
        repository,
        AppConfig::new("test-admin-token", "unused.db").unwrap(),
    ))
}
#[tokio::test]
async fn ids_cover_success_extractor_errors_and_fallback_errors() {
    let router = app(Arc::new(MemoryRepository::default()));
    for uri in [
        "/healthz",
        "/api/messages?limit=bad",
        "/missing",
        "/api/messages/nope",
    ] {
        let response = router.clone().oneshot(request(uri, true)).await.unwrap();
        assert_eq!(response.headers()["x-request-id"], "operations-test");
        let status = response.status();
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 10000).await.unwrap()).unwrap();
        if status.is_client_error() {
            assert_eq!(body["request_id"], "operations-test");
        }
    }
    let mut req = request("/healthz", false);
    req.headers_mut()
        .insert("x-request-id", "bad value".parse().unwrap());
    let response = router.oneshot(req).await.unwrap();
    assert_ne!(response.headers()["x-request-id"], "bad value");
}
#[tokio::test]
async fn metrics_require_auth_and_record_normalized_paths_and_stored_messages() {
    let router = app(Arc::new(MemoryRepository::default()));
    assert_eq!(
        router
            .clone()
            .oneshot(request("/metrics", false))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    for id in [1, 22, 333] {
        router
            .clone()
            .oneshot(request(&format!("/api/messages/{id}"), true))
            .await
            .unwrap();
    }
    let response = router.oneshot(request("/metrics", true)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let text = String::from_utf8(
        to_bytes(response.into_body(), 50000)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(
        text.contains("http_requests_total{route=\"/api/messages/{id}\",status=\"405\"} 3"),
        "{text}"
    );
    assert!(text.contains("http_request_duration_seconds_bucket"));
    assert!(text.contains("messages_stored_total 0"));
    assert!(!text.contains("/api/messages/333"));
}
struct BlockedRepository {
    memory: MemoryRepository,
    entered: tokio::sync::Notify,
    gate: (Mutex<bool>, Condvar),
}
impl BlockedRepository {
    fn new() -> Self {
        Self {
            memory: MemoryRepository::default(),
            entered: tokio::sync::Notify::new(),
            gate: (Mutex::new(false), Condvar::new()),
        }
    }
    fn release(&self) {
        *self.gate.0.lock().unwrap() = true;
        self.gate.1.notify_all();
    }
}
impl MessageRepository for BlockedRepository {
    fn insert(&self, message: NewMessage, time: i64) -> Result<(), AppError> {
        self.memory.insert(message, time)
    }
    fn list(&self, limit: usize, before: Option<i64>) -> Result<MessagePage, AppError> {
        self.memory.list(limit, before)
    }
    fn mark_read(&self, id: i64) -> Result<(), AppError> {
        self.memory.mark_read(id)
    }
    fn delete(&self, id: i64) -> Result<(), AppError> {
        self.memory.delete(id)
    }
    fn purge_before(&self, cutoff: i64) -> Result<usize, AppError> {
        self.memory.purge_before(cutoff)
    }
    fn ready(&self) -> Result<(), AppError> {
        self.entered.notify_one();
        let mut ready = self.gate.0.lock().unwrap();
        while !*ready {
            ready = self.gate.1.wait(ready).unwrap();
        }
        Ok(())
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn global_concurrency_sheds_excess_work_and_preserves_headers() {
    let repository = Arc::new(BlockedRepository::new());
    let mut config = AppConfig::new("test-admin-token", "unused.db").unwrap();
    config.max_in_flight = std::num::NonZeroUsize::new(1).unwrap();
    let router = routes::router(AppState::with_repository(repository.clone(), config));
    let first = tokio::spawn(router.clone().oneshot(request("/readyz", false)));
    repository.entered.notified().await;
    let response = router.oneshot(request("/healthz", false)).await.unwrap();
    repository.release();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(first.await.unwrap().unwrap().status(), StatusCode::OK);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_returns_a_correlated_json_error_and_retains_security_headers() {
    let repository = Arc::new(BlockedRepository::new());
    let mut config = AppConfig::new("test-admin-token", "unused.db").unwrap();
    config.request_timeout = Duration::from_millis(20);
    let response = routes::router(AppState::with_repository(repository.clone(), config))
        .oneshot(request("/readyz", false))
        .await
        .unwrap();
    repository.release();
    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 10000).await.unwrap()).unwrap();
    assert_eq!(body["request_id"], "operations-test");
}
