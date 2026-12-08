use crate::{error::AppError, state::AppState};
use axum::{
    extract::{MatchedPath, Request, State},
    http::{HeaderName, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
tokio::task_local! { static CURRENT_REQUEST_ID: String; }
pub fn request_id() -> Option<String> {
    CURRENT_REQUEST_ID.try_with(Clone::clone).ok()
}

#[derive(Default)]
struct Observation {
    count: u64,
    total_seconds: f64,
    buckets: [u64; 7],
}
const BOUNDS: [f64; 7] = [0.005, 0.01, 0.025, 0.1, 0.5, 1.0, 5.0];
#[derive(Default)]
pub struct Metrics {
    requests: Mutex<BTreeMap<(String, u16), Observation>>,
    pub rate_rejections: AtomicU64,
    pub db_errors: AtomicU64,
    pub messages_stored: AtomicU64,
}
impl Metrics {
    fn observe(&self, route: String, status: u16, seconds: f64) {
        let mut map = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry((route, status)).or_default();
        entry.count += 1;
        entry.total_seconds += seconds;
        for (index, bound) in BOUNDS.iter().enumerate() {
            if seconds <= *bound {
                entry.buckets[index] += 1;
            }
        }
    }
    pub fn render(&self) -> String {
        use std::fmt::Write;
        let mut output = String::from(
            "# TYPE http_requests_total counter\n# TYPE http_request_duration_seconds histogram\n",
        );
        for ((route, status), value) in self
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            let labels = format!("route=\"{route}\",status=\"{status}\"");
            let _ = writeln!(output, "http_requests_total{{{labels}}} {}", value.count);
            for (index, bound) in BOUNDS.iter().enumerate() {
                let _ = writeln!(
                    output,
                    "http_request_duration_seconds_bucket{{{labels},le=\"{bound}\"}} {}",
                    value.buckets[index]
                );
            }
            let _ = writeln!(
                output,
                "http_request_duration_seconds_bucket{{{labels},le=\"+Inf\"}} {}",
                value.count
            );
            let _ = writeln!(
                output,
                "http_request_duration_seconds_sum{{{labels}}} {}",
                value.total_seconds
            );
            let _ = writeln!(
                output,
                "http_request_duration_seconds_count{{{labels}}} {}",
                value.count
            );
        }
        for (name, counter) in [
            ("rate_limit_rejections_total", &self.rate_rejections),
            ("database_errors_total", &self.db_errors),
            ("messages_stored_total", &self.messages_stored),
        ] {
            let _ = writeln!(
                output,
                "# TYPE {name} counter\n{name} {}",
                counter.load(Ordering::Relaxed)
            );
        }
        output
    }
}
fn make_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    // IDs are correlation identifiers, not authentication secrets.
    format!(
        "{nanos:x}-{:x}-{:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
pub(crate) async fn correlate(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let id = request
        .headers()
        .get(&REQUEST_ID)
        .and_then(|v| v.to_str().ok())
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 64
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        })
        .map(str::to_owned)
        .unwrap_or_else(make_id);
    // Normalize before TraceLayer sees it, so logs, response headers and errors agree.
    request.headers_mut().insert(
        REQUEST_ID,
        HeaderValue::from_str(&id).expect("validated request id"),
    );
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "static".into());
    let start = Instant::now();
    CURRENT_REQUEST_ID
        .scope(id.clone(), async move {
            let mut response = next.run(request).await;
            if response.status() == StatusCode::GATEWAY_TIMEOUT {
                let headers = response.headers().clone();
                response = AppError::RequestTimeout.into_response();
                response.headers_mut().extend(headers);
            }
            if response.status().is_client_error() || response.status().is_server_error() {
                if !response
                    .headers()
                    .get(axum::http::header::CONTENT_TYPE)
                    .is_some_and(|v| v.as_bytes().starts_with(b"application/json"))
                {
                    let body = crate::models::ApiResponse {
                        ok: false,
                        message: response
                            .status()
                            .canonical_reason()
                            .unwrap_or("Request failed")
                            .into(),
                        request_id: Some(id.clone()),
                    };
                    *response.body_mut() = axum::body::Body::from(
                        serde_json::to_vec(&body).expect("string response serializes"),
                    );
                    response
                        .headers_mut()
                        .remove(axum::http::header::CONTENT_LENGTH);
                    response
                        .headers_mut()
                        .remove(axum::http::header::CONTENT_ENCODING);
                    response.headers_mut().insert(
                        axum::http::header::CONTENT_TYPE,
                        HeaderValue::from_static("application/json"),
                    );
                }
                response.headers_mut().insert(
                    axum::http::header::CACHE_CONTROL,
                    HeaderValue::from_static("no-store"),
                );
            }
            if response.status() == StatusCode::TOO_MANY_REQUESTS {
                state
                    .metrics
                    .rate_rejections
                    .fetch_add(1, Ordering::Relaxed);
            }
            state.metrics.observe(
                route,
                response.status().as_u16(),
                start.elapsed().as_secs_f64(),
            );
            response.headers_mut().insert(
                REQUEST_ID,
                HeaderValue::from_str(&id).expect("validated request id"),
            );
            response
        })
        .await
}

pub fn init_logging(format: crate::state::LogFormat, filter: tracing_subscriber::EnvFilter) {
    let subscriber = tracing_subscriber::fmt().with_env_filter(filter);
    if format == crate::state::LogFormat::Json {
        subscriber
            .json()
            .with_current_span(true)
            .with_span_list(true)
            .init();
    } else {
        subscriber.init();
    }
}

pub(crate) fn shared_metrics() -> Arc<Metrics> {
    Arc::new(Metrics::default())
}
