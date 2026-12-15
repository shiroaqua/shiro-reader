//! Strongly-typed entity and system identifier newtypes (`L1: shiro-domain::ids`).
//!
//! All IDs are transparent private-field wrappers around `Uuid`. UUID generation is
//! strictly forbidden inside `shiro-domain` and belongs to outer facade/protocol boundaries.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{DomainError, constants::RESERVED_TEMP_NAME_PREFIX};

macro_rules! define_uuid_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[repr(transparent)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name(Uuid);

        impl $name {
            pub const fn from_uuid(uuid: Uuid) -> Self { Self(uuid) }
            pub fn parse(raw: &str) -> Result<Self, DomainError> {
                Uuid::parse_str(raw)
                    .map(Self)
                    .map_err(|_| DomainError::InvalidId(raw.to_owned()))
            }
            pub const fn as_uuid(self) -> Uuid { self.0 }
        }
    };
}

define_uuid_id!(/// Unique identifier for a `Book` entity.
    BookId);
define_uuid_id!(/// Unique identifier for a `Group` entity.
    GroupId);
define_uuid_id!(/// Unique identifier for a `Tag` entity.
    TagId);
define_uuid_id!(/// Unique identifier for a `Bookmark` annotation.
    BookmarkId);
define_uuid_id!(/// Unique identifier for a `BookSpan` annotation.
    SpanId);
define_uuid_id!(/// Idempotency key for a business command (also server `event_id`).
    CommandId);
define_uuid_id!(/// Persistent anchor identifying a self-hosted server instance.
    ServerId);
define_uuid_id!(/// Unique identifier for a `User` account.
    UserId);
define_uuid_id!(/// 128-bit device identifier (isomorphic to the 128-bit logical-clock node ID via `as_u128`).
    DeviceId);
define_uuid_id!(/// Identifier for an auth session or reading telemetry session.
    SessionId);
define_uuid_id!(/// Idempotency key for a raw telemetry fact record.
    RecordId);

impl BookId {
    pub fn temp_sentinel_name(self) -> String {
        temp_sentinel_name(EntityRef::Book(self))
    }
}

impl GroupId {
    pub fn temp_sentinel_name(self) -> String {
        temp_sentinel_name(EntityRef::Group(self))
    }
}

impl TagId {
    pub fn temp_sentinel_name(self) -> String {
        temp_sentinel_name(EntityRef::Tag(self))
    }
}

impl DeviceId {
    pub const fn as_u128(self) -> u128 { self.0.as_u128() }
    pub const fn from_u128(raw: u128) -> Self { Self(Uuid::from_u128(raw)) }
}

/// Union identifier for book annotations (`Bookmark` or `BookSpan`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum AnnotationId {
    Bookmark(BookmarkId),
    Span(SpanId),
}

/// Strongly-typed reference to any addressable domain entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum EntityRef {
    Book(BookId),
    Group(GroupId),
    Tag(TagId),
    Bookmark(BookmarkId),
    Span(SpanId),
}

/// Four-stage sentinel writeback stage 1 strongly-typed temporary name entry point
/// (fixed as `RESERVED_TEMP_NAME_PREFIX` + entity id).
pub fn temp_sentinel_name(entity: EntityRef) -> String {
    let uuid = match entity {
        EntityRef::Book(id) => id.as_uuid(),
        EntityRef::Group(id) => id.as_uuid(),
        EntityRef::Tag(id) => id.as_uuid(),
        EntityRef::Bookmark(id) => id.as_uuid(),
        EntityRef::Span(id) => id.as_uuid(),
    };
    format!("{RESERVED_TEMP_NAME_PREFIX}{uuid}")
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{
        BookId, BookmarkId, CommandId, DeviceId, EntityRef, GroupId, RecordId, ServerId, SessionId,
        SpanId, TagId, UserId, temp_sentinel_name,
    };
    use crate::{DomainError, constants::RESERVED_TEMP_NAME_PREFIX};

    #[test]
    fn ids_parse_and_sentinel_names() -> Result<(), DomainError> {
        let sample = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0042);
        let raw = sample.to_string();
        for id in [
            BookId::parse(&raw)?.as_uuid(), GroupId::parse(&raw)?.as_uuid(),
            TagId::parse(&raw)?.as_uuid(), BookmarkId::parse(&raw)?.as_uuid(),
            SpanId::parse(&raw)?.as_uuid(), CommandId::parse(&raw)?.as_uuid(),
            ServerId::parse(&raw)?.as_uuid(), UserId::parse(&raw)?.as_uuid(),
            DeviceId::parse(&raw)?.as_uuid(), SessionId::parse(&raw)?.as_uuid(),
            RecordId::parse(&raw)?.as_uuid(),
        ] {
            assert_eq!(id, sample);
        }
        assert_eq!(BookId::parse("bad"), Err(DomainError::InvalidId("bad".to_owned())));
        let bid = BookId::from_uuid(sample);
        assert_eq!(bid.temp_sentinel_name(), temp_sentinel_name(EntityRef::Book(bid)));
        assert!(bid.temp_sentinel_name().starts_with(RESERVED_TEMP_NAME_PREFIX));
        Ok(())
    }
}
