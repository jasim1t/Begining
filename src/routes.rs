use crate::{
    auth::require_admin,
    error::AppError,
    models::{ApiResponse, ContactForm, MessagePage, MessageQuery},
    rate_limit::limit_contact,
    state::AppState,
};
use axum::{
    Json, Router,
    error_handling::HandleErrorLayer,
    extract::{
        DefaultBodyLimit, MatchedPath, Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use tower_http::{
    compression::CompressionLayer, services::ServeDir, set_header::SetResponseHeaderLayer,
    trace::TraceLayer,
};

// Only the exact pre-paint theme initializer in both HTML pages may run inline.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self' 'sha256-b+R9QQWJ1Mx+V9/zjl1oHxWhQaXoPRTegTODRmnt6bU='; style-src 'self'; img-src 'self'; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";

pub fn router(state: AppState) -> Router {
    let shared = state.clone();
    let contact_routes = Router::new()
        .route("/api/contact", post(contact))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .route_layer(middleware::from_fn_with_state(state.clone(), limit_contact));
    let admin_routes = Router::new()
        .route("/api/messages", get(list_messages))
        .route("/metrics", get(metrics))
        .route(
            "/api/messages/{id}",
            patch(mark_read).delete(delete_message),
        )
        .route_layer(middleware::from_fn_with_state(state.clone(), require_admin));
    // Unversioned assets must revalidate so HTML, JS and the API contract stay in sync.
    let files = Router::new()
        .fallback_service(ServeDir::new(&state.config.public_dir))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=0, must-revalidate"),
        ));
    Router::new()
        .merge(contact_routes)
        .merge(admin_routes)
        .route("/api/health", get(health))
        .route("/api/docs.json", get(crate::openapi::specification))
        .route("/healthz",get(health))
        .route("/readyz",get(ready))
        .with_state(state)
        .fallback_service(files)
        .layer(CompressionLayer::new())
        .layer(tower::ServiceBuilder::new()
            .layer(HandleErrorLayer::new(|_:axum::BoxError|async { crate::error::AppError::Unavailable.into_response() }))
            .layer(tower::load_shed::LoadShedLayer::new())
            .layer(tower::limit::GlobalConcurrencyLimitLayer::new(shared.config.max_in_flight.get())))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(StatusCode::GATEWAY_TIMEOUT,shared.config.request_timeout))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_SECURITY_POLICY),
        ))
        .layer(SetResponseHeaderLayer::overriding(header::HeaderName::from_static("permissions-policy"),HeaderValue::from_static("camera=(), microphone=(), geolocation=()")))
        .layer(SetResponseHeaderLayer::overriding(header::HeaderName::from_static("cross-origin-opener-policy"),HeaderValue::from_static("same-origin")))
        .layer(SetResponseHeaderLayer::overriding(header::HeaderName::from_static("cross-origin-resource-policy"),HeaderValue::from_static("same-origin")))
        .layer(SetResponseHeaderLayer::overriding(header::HeaderName::from_static("cross-origin-embedder-policy"),HeaderValue::from_static("require-corp")))
        .layer(TraceLayer::new_for_http().make_span_with(|request:&axum::http::Request<_>| {
            let route=request.extensions().get::<MatchedPath>().map(MatchedPath::as_str).unwrap_or("static");
            let id=request.headers().get(crate::observability::REQUEST_ID).and_then(|v|v.to_str().ok()).unwrap_or("missing");
            tracing::info_span!("request",request_id=%id,method=%request.method(),route,status=tracing::field::Empty,latency_ms=tracing::field::Empty)
        }).on_response(|response:&axum::http::Response<_>,latency:std::time::Duration,span:&tracing::Span| {
            span.record("status",response.status().as_u16());span.record("latency_ms",latency.as_secs_f64()*1000.0);
            tracing::info!(parent:span,"request completed");
        }))
        .layer(middleware::from_fn_with_state(shared,crate::observability::correlate))
}

#[utoipa::path(get, path = "/healthz", responses((status = 200, description = "Process is live", body = ApiResponse)))]
async fn health() -> Json<ApiResponse> {
    Json(ApiResponse {
        ok: true,
        message: "Healthy".into(),
        request_id: None,
    })
}

#[utoipa::path(post, path = "/api/contact", request_body = ContactForm, responses(
    (status = 200, description = "Message stored", body = ApiResponse),
    (status = 400, description = "Invalid fields or JSON", body = ApiResponse),
    (status = 413, description = "Request exceeds 16 KiB", body = ApiResponse),
    (status = 429, description = "Rate limited", body = ApiResponse)))]
async fn contact(
    State(state): State<AppState>,
    form: Result<Json<ContactForm>, JsonRejection>,
) -> Result<Json<ApiResponse>, AppError> {
    let Json(form) = form.map_err(|rejection| {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            AppError::PayloadTooLarge
        } else {
            AppError::InvalidRequest(format!("Invalid contact JSON: {}", rejection.body_text()))
        }
    })?;
    let reply = state.service.submit(form).await?;
    Ok(Json(ApiResponse {
        ok: true,
        message: reply,
        request_id: None,
    }))
}

#[utoipa::path(get, path = "/api/messages", security(("admin_token" = [])), params(
    ("limit" = Option<usize>, Query, description = "Page size, default 50, clamped to 1–200"),
    ("before_id" = Option<i64>, Query, description = "Exclusive ID cursor from the preceding page")),
    responses((status = 200, description = "A page in descending ID order", body = MessagePage),
    (status = 400, description = "Invalid query", body = ApiResponse),
    (status = 401, description = "Missing or invalid token", body = ApiResponse),
    (status = 429, description = "Admin cooldown", body = ApiResponse)))]
async fn list_messages(
    State(state): State<AppState>,
    query: Result<Query<MessageQuery>, QueryRejection>,
) -> Result<Json<MessagePage>, AppError> {
    let Query(query) = query.map_err(|error| AppError::InvalidRequest(error.body_text()))?;
    Ok(Json(state.service.list(query).await?))
}

#[utoipa::path(patch, path = "/api/messages/{id}", security(("admin_token" = [])),
    params(("id" = i64, Path, description = "Message ID")),
    responses((status = 200, description = "Message marked as read"),
    (status = 404, description = "Message not found", body = ApiResponse),
    (status = 401, description = "Missing or invalid token", body = ApiResponse),
    (status = 429, description = "Admin cooldown", body = ApiResponse)))]
async fn mark_read(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    state.service.mark_read(id).await?;
    Ok(StatusCode::OK)
}
#[utoipa::path(delete, path = "/api/messages/{id}", security(("admin_token" = [])),
    params(("id" = i64, Path, description = "Message ID")),
    responses((status = 200, description = "Message deleted"),
    (status = 404, description = "Message not found", body = ApiResponse),
    (status = 401, description = "Missing or invalid token", body = ApiResponse),
    (status = 429, description = "Admin cooldown", body = ApiResponse)))]
async fn delete_message(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    state.service.delete(id).await?;
    Ok(StatusCode::OK)
}

#[utoipa::path(get, path = "/readyz", responses(
    (status = 200, description = "Database query succeeded", body = ApiResponse),
    (status = 503, description = "Service unavailable", body = ApiResponse)))]
async fn ready(State(state): State<AppState>) -> Result<Json<ApiResponse>, AppError> {
    state
        .service
        .ready()
        .await
        .map_err(|_| AppError::Unavailable)?;
    Ok(Json(ApiResponse {
        ok: true,
        message: "Ready".into(),
        request_id: None,
    }))
}
#[utoipa::path(get, path = "/metrics", security(("admin_token" = [])),
    responses((status = 200, description = "Prometheus exposition", body = String, content_type = "text/plain"),
    (status = 401, description = "Missing or invalid token", body = ApiResponse),
    (status = 429, description = "Admin cooldown", body = ApiResponse)))]
async fn metrics(State(state): State<AppState>) -> Response {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.metrics.render(),
    )
        .into_response()
}
