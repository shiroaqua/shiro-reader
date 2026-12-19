//! Constrained user, device, server, and session identity types (`Parse, Don't Validate`).

use domain::DomainError;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::macros::define_uuid_id;

define_uuid_id!(ServerId);
define_uuid_id!(UserId);
define_uuid_id!(DeviceId);
define_uuid_id!(SessionId);

impl DeviceId {
    pub const fn as_u128(self) -> u128 { self.0.as_u128() }
    pub const fn from_u128(raw: u128) -> Self { Self(Uuid::from_u128(raw)) }
}

const MAX_IDENTITY_CHARS: usize = 128;

fn validate_identity_text(raw: &str, kind: &'static str) -> Result<(), DomainError> {
    if raw.is_empty()
        || raw.trim() != raw
        || raw.chars().any(char::is_control)
        || raw.chars().count() > MAX_IDENTITY_CHARS
    {
        return Err(DomainError::InvalidIdentity { kind });
    }
    Ok(())
}

/// Constrained account user name: non-empty, trimmed, no control characters, bounded length.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct UserName(String);

impl UserName {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        validate_identity_text(&raw, "user_name")?;
        Ok(Self(raw))
    }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for UserName {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<UserName> for String {
    fn from(value: UserName) -> Self { value.0 }
}

/// Constrained device model identifier: non-empty, trimmed, no control characters, bounded length.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DeviceModel(String);

impl DeviceModel {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        validate_identity_text(&raw, "device_model")?;
        Ok(Self(raw))
    }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for DeviceModel {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<DeviceModel> for String {
    fn from(value: DeviceModel) -> Self { value.0 }
}

/// Constrained user-facing device alias: non-empty, trimmed, no control characters, bounded length.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DeviceAlias(String);

impl DeviceAlias {
    pub fn parse(raw: String) -> Result<Self, DomainError> {
        validate_identity_text(&raw, "device_alias")?;
        Ok(Self(raw))
    }
    pub fn as_str(&self) -> &str { &self.0 }
    pub fn into_inner(self) -> String { self.0 }
}
impl TryFrom<String> for DeviceAlias {
    type Error = DomainError;
    fn try_from(value: String) -> Result<Self, Self::Error> { Self::parse(value) }
}
impl From<DeviceAlias> for String {
    fn from(value: DeviceAlias) -> Self { value.0 }
}

#[cfg(test)]
mod tests {
    use domain::DomainError;
    use uuid::Uuid;

    use super::{DeviceId, ServerId, SessionId, UserId};
    use crate::{CommandId, RecordId};

    #[test]
    fn protocol_and_identity_ids_parse_and_reject_invalid() -> Result<(), DomainError> {
        let sample = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0042);
        let raw = sample.to_string();
        for id in [
            CommandId::parse(&raw)?.into_inner(),
            ServerId::parse(&raw)?.into_inner(),
            UserId::parse(&raw)?.into_inner(),
            DeviceId::parse(&raw)?.into_inner(),
            SessionId::parse(&raw)?.into_inner(),
            RecordId::parse(&raw)?.into_inner(),
        ] {
            assert_eq!(id, sample);
        }
        assert_eq!(Uuid::from(CommandId::from(sample)), sample);
        assert_eq!(CommandId::new().into_inner().get_version_num(), 7);
        assert_eq!(CommandId::parse("bad"), Err(DomainError::InvalidId("bad".to_owned())));
        assert_eq!(ServerId::parse("bad"), Err(DomainError::InvalidId("bad".to_owned())));
        assert_eq!(UserId::parse("bad"), Err(DomainError::InvalidId("bad".to_owned())));
        assert_eq!(DeviceId::parse("bad"), Err(DomainError::InvalidId("bad".to_owned())));
        assert_eq!(SessionId::parse("bad"), Err(DomainError::InvalidId("bad".to_owned())));
        assert_eq!(RecordId::parse("bad"), Err(DomainError::InvalidId("bad".to_owned())));
        assert_eq!(DeviceId::from_u128(sample.as_u128()).as_u128(), sample.as_u128());
        Ok(())
    }
}
