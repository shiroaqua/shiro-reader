//! Single-field `#[derive(toasty::Embed)]` UUID identity scalars.

use shiro_domain::{
    BookId, BookmarkId, CommandId, DeviceId, GroupId, ServerId, SessionId, SpanId, TagId, UserId,
};
use uuid::Uuid;

macro_rules! define_db_uuid_scalar {
    ($db_ty:ident <=> $domain_ty:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, toasty::Embed)]
        pub struct $db_ty(Uuid);

        impl $db_ty {
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            pub const fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl From<$domain_ty> for $db_ty {
            fn from(id: $domain_ty) -> Self {
                Self(id.as_uuid())
            }
        }

        impl From<$db_ty> for $domain_ty {
            fn from(raw: $db_ty) -> Self {
                Self::from_uuid(raw.0)
            }
        }
    };
}

define_db_uuid_scalar!(DbBookId <=> BookId);
define_db_uuid_scalar!(DbGroupId <=> GroupId);
define_db_uuid_scalar!(DbTagId <=> TagId);
define_db_uuid_scalar!(DbBookmarkId <=> BookmarkId);
define_db_uuid_scalar!(DbSpanId <=> SpanId);
define_db_uuid_scalar!(DbCommandId <=> CommandId);
define_db_uuid_scalar!(DbServerId <=> ServerId);
define_db_uuid_scalar!(DbUserId <=> UserId);
define_db_uuid_scalar!(DbDeviceId <=> DeviceId);
define_db_uuid_scalar!(DbSessionId <=> SessionId);

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! assert_uuid_scalar_roundtrip {
        ($db_ty:ident <=> $domain_ty:ident, $val:expr) => {{
            let raw = Uuid::from_u128($val);
            let domain = $domain_ty::from_uuid(raw);
            let db: $db_ty = domain.into();
            assert_eq!(db.as_uuid(), raw);
            assert_eq!($db_ty::from_uuid(raw), db);
            let back: $domain_ty = db.into();
            assert_eq!(back, domain);
        }};
    }

    #[test]
    fn all_ten_uuid_scalars_roundtrip_isomorphically() {
        assert_uuid_scalar_roundtrip!(DbBookId <=> BookId, 1);
        assert_uuid_scalar_roundtrip!(DbGroupId <=> GroupId, 2);
        assert_uuid_scalar_roundtrip!(DbTagId <=> TagId, 3);
        assert_uuid_scalar_roundtrip!(DbBookmarkId <=> BookmarkId, 4);
        assert_uuid_scalar_roundtrip!(DbSpanId <=> SpanId, 5);
        assert_uuid_scalar_roundtrip!(DbCommandId <=> CommandId, 6);
        assert_uuid_scalar_roundtrip!(DbServerId <=> ServerId, 7);
        assert_uuid_scalar_roundtrip!(DbUserId <=> UserId, 8);
        assert_uuid_scalar_roundtrip!(DbDeviceId <=> DeviceId, 9);
        assert_uuid_scalar_roundtrip!(DbSessionId <=> SessionId, 10);
    }
}
