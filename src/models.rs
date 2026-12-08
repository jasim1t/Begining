use serde::{Deserialize, Serialize};

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ContactForm {
    pub name: String,
    pub email: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema, PartialEq, Eq)]
pub struct StoredMessage {
    pub id: i64,
    pub time: i64,
    pub name: String,
    pub email: String,
    pub message: String,
    pub is_read: bool,
}

#[derive(Deserialize)]
pub struct OldMessage {
    pub time: i64,
    pub name: String,
    pub email: String,
    pub message: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ApiResponse {
    pub ok: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct MessagePage {
    pub items: Vec<StoredMessage>,
    pub next_cursor: Option<i64>,
}

#[derive(Deserialize)]
pub struct MessageQuery {
    pub limit: Option<usize>,
    pub before_id: Option<i64>,
}

impl ContactForm {
    pub fn validate(self) -> Result<crate::domain::NewMessage, crate::error::AppError> {
        Ok(crate::domain::NewMessage {
            name: self.name.try_into()?,
            email: self.email.try_into()?,
            message: self.message.try_into()?,
        })
    }
}

pub fn parse_contact_json(
    bytes: &[u8],
) -> Result<crate::domain::NewMessage, crate::error::AppError> {
    axum::Json::<ContactForm>::from_bytes(bytes)
        .map_err(|error| crate::error::AppError::InvalidRequest(error.body_text()))?
        .0
        .validate()
}
