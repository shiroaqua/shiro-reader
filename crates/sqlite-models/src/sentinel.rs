//! Four-stage sentinel writeback temporary name generator (`Tier P-2`).

use domain::RESERVED_TEMP_NAME_PREFIX;
use sync_kernel::EntityRef;

/// Four-stage sentinel writeback stage 1 strongly-typed temporary name entry point
/// (fixed as `RESERVED_TEMP_NAME_PREFIX` + entity id).
pub fn temp_sentinel_name(entity: EntityRef) -> String {
    let uuid = match entity {
        EntityRef::Book(id) => id.into_inner(),
        EntityRef::Group(id) => id.into_inner(),
        EntityRef::Tag(id) => id.into_inner(),
        EntityRef::Bookmark(id) => id.into_inner(),
        EntityRef::Span(id) => id.into_inner(),
    };
    format!("{RESERVED_TEMP_NAME_PREFIX}{uuid}")
}
