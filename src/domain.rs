//! Validated values cannot be constructed with unchecked strings outside this module.
use crate::error::AppError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayName(String);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmailAddress(String);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageBody(String);

#[derive(Clone, Debug)]
pub struct NewMessage {
    pub name: DisplayName,
    pub email: EmailAddress,
    pub message: MessageBody,
}

macro_rules! string_access {
    ($kind:ty) => {
        impl $kind {
            pub fn as_str(&self) -> &str {
                &self.0
            }
            pub fn into_string(self) -> String {
                self.0
            }
        }
    };
}
string_access!(DisplayName);
string_access!(EmailAddress);
string_access!(MessageBody);

impl TryFrom<String> for DisplayName {
    type Error = AppError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = value.trim();
        if value.is_empty() || value.chars().count() > 100 {
            return Err(AppError::InvalidContact(
                "Name must contain 1–100 characters.",
            ));
        }
        Ok(Self(value.to_owned()))
    }
}
impl TryFrom<String> for MessageBody {
    type Error = AppError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = value.trim();
        if value.is_empty() || value.chars().count() > 2000 {
            return Err(AppError::InvalidContact(
                "Message must contain 1–2000 characters.",
            ));
        }
        Ok(Self(value.to_owned()))
    }
}
impl TryFrom<String> for EmailAddress {
    type Error = AppError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = value.trim();
        let plausible = value.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && local.is_ascii()
                && !local.starts_with('.')
                && !local.ends_with('.')
                && !local.contains("..")
                && local
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ".!#$%&'*+-/=?^_`{|}~".contains(ch))
                && domain.contains('.')
                && domain.split('.').all(|label| {
                    !label.is_empty()
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
                })
        });
        if value.chars().count() > 254 || !plausible {
            return Err(AppError::InvalidContact(
                "Enter a valid email address of at most 254 characters.",
            ));
        }
        Ok(Self(value.to_owned()))
    }
}
