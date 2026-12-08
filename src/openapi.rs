use crate::{
    models::{ApiResponse, ContactForm, MessagePage, StoredMessage},
    routes,
};
use axum::Json;
use utoipa::{
    Modify, OpenApi,
    openapi::{
        self,
        security::{ApiKey, ApiKeyValue, SecurityScheme},
    },
};
#[derive(OpenApi)]
#[openapi(paths(routes::health, routes::ready, routes::contact, routes::list_messages, routes::mark_read, routes::delete_message, routes::metrics, specification),
    components(schemas(ApiResponse, ContactForm, MessagePage, StoredMessage)), modifiers(&HttpContract))]
struct Documentation;

struct HttpContract;
impl Modify for HttpContract {
    fn modify(&self, document: &mut openapi::OpenApi) {
        if let Some(components) = &mut document.components {
            components.add_security_scheme(
                "admin_token",
                SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::new("x-admin-token"))),
            );
        }
        if let Some(mut health) = document.paths.paths.get("/healthz").cloned() {
            if let Some(operation) = &mut health.get {
                operation.operation_id = Some("legacy_health".into());
            }
            document.paths.paths.insert("/api/health".into(), health);
        }
    }
}

#[utoipa::path(get, path = "/api/docs.json", responses((status = 200, description = "OpenAPI specification")))]
pub(crate) async fn specification() -> Json<openapi::OpenApi> {
    Json(Documentation::openapi())
}
