//! Internal declarative macros for `crates/protocol` (not part of the public API).

macro_rules! define_uuid_id {
    ($name:ident) => {
        #[repr(transparent)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, ::serde::Serialize, ::serde::Deserialize)]
        pub struct $name(::uuid::Uuid);

        impl $name {
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self { Self(::uuid::Uuid::now_v7()) }
            pub fn parse(raw: &str) -> Result<Self, ::domain::DomainError> {
                ::uuid::Uuid::parse_str(raw)
                    .map(Self)
                    .map_err(|_| ::domain::DomainError::InvalidId(raw.to_owned()))
            }
            pub const fn into_inner(self) -> ::uuid::Uuid { self.0 }
        }

        impl From<::uuid::Uuid> for $name {
            fn from(uuid: ::uuid::Uuid) -> Self { Self(uuid) }
        }

        impl From<$name> for ::uuid::Uuid {
            fn from(value: $name) -> Self { value.into_inner() }
        }
    };
}

pub(crate) use define_uuid_id;
