//! Global Tier P-2 namespace reservation constant (single source of truth).

/// Tier P-2 (`附录 C.2`): Non-empty reserved temporary sentinel prefix.
/// Legal `BookTitle`, `GroupName`, and `TagName` MUST NOT start with this prefix.
pub const RESERVED_TEMP_NAME_PREFIX: &str = "__shiro_tmp_";
