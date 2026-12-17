//! Cross-crate Tier P-2 protocol and namespace reserved constant re-exports.
//!
//! Single-source literals live in `domain::constants` and
//! `crypto::timeline`; this module only re-exports them.

pub use crypto::timeline::TIMELINE_CHAIN_DOMAIN_TAG;
pub use domain::constants::RESERVED_TEMP_NAME_PREFIX;
