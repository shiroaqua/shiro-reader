//! Strongly-typed entity and system identifier newtypes (`L1: shiro-domain::ids`).
//!
//! All IDs are transparent private-field wrappers around `Uuid`. UUID generation is
//! strictly forbidden inside `shiro-domain` and belongs to outer facade/protocol boundaries.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::DomainError;

macro_rules! define_uuid_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[repr(transparent)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name(Uuid);

        impl $name {
            pub const fn from_uuid(uuid: Uuid) -> Self { Self(uuid) }
            pub fn parse(raw: &str) -> Result<Self, DomainError> {
                let _ = raw;
                todo!()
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
    let _ = entity;
    todo!()
}
