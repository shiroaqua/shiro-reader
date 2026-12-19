//! Internal declarative macros for `crates/domain` (not part of the public API).

macro_rules! define_uuid_id {
    ($name:ident) => {
        #[repr(transparent)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, ::serde::Serialize, ::serde::Deserialize)]
        pub struct $name(::uuid::Uuid);

        impl $name {
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self { Self(::uuid::Uuid::now_v7()) }
            pub fn parse(raw: &str) -> Result<Self, $crate::DomainError> {
                ::uuid::Uuid::parse_str(raw)
                    .map(Self)
                    .map_err(|_| $crate::DomainError::InvalidId(raw.to_owned()))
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

macro_rules! impl_string_value_object {
    ($ty:ty) => {
        impl $ty {
            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }

            pub fn into_inner(self) -> String {
                self.0
            }
        }

        impl TryFrom<String> for $ty {
            type Error = $crate::DomainError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::parse(value)
            }
        }

        impl From<$ty> for String {
            fn from(value: $ty) -> Self {
                value.into_inner()
            }
        }

        impl AsRef<str> for $ty {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl ::std::fmt::Display for $ty {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

pub(crate) use define_uuid_id;
pub(crate) use impl_string_value_object;
