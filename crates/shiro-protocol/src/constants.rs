//! Cross-crate Tier P-2 protocol and namespace reserved constant re-exports.
//!
//! Single-source literals live in `shiro_domain::constants` and
//! `shiro_crypto::timeline`; this module only re-exports them (`VETO-3.3`).

pub use shiro_crypto::timeline::TIMELINE_CHAIN_DOMAIN_TAG;
pub use shiro_domain::constants::RESERVED_TEMP_NAME_PREFIX;
