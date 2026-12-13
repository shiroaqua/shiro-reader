//! Structured domain validation and parsing errors mapped to `shiro-error-catalog`.

use shiro_error_catalog::{CatalogMappedError, ErrorCode};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("name cannot start with reserved prefix")]
    ReservedNamePrefix,
    #[error("invalid identifier format: {0}")]
    InvalidId(String),
    #[error("invalid content or chain hash format")]
    InvalidHashFormat,
    #[error("file size exceeds SQLite signed 64-bit integer limit: {0}")]
    FileSizeOutOfRange(u64),
    #[error("unsupported book type byte: {0:#04x}")]
    UnsupportedBookTypeByte(u8),
    #[error("unsupported book type label: {0}")]
    UnsupportedBookTypeLabel(String),
    #[error("invalid book title")]
    InvalidBookTitle,
    #[error("invalid group name")]
    InvalidGroupName,
    #[error("invalid tag name")]
    InvalidTagName,
    #[error("invalid tag color")]
    InvalidTagColor,
    #[error("invalid tag value regex: {0}")]
    InvalidTagRegex(String),
    #[error("tag value violates immutable tag value rule")]
    TagRuleViolation,
    #[error("invalid tag value")]
    InvalidTagValue,
    #[error("invalid book metadata field {field}")]
    InvalidBookMetadata { field: &'static str },
    #[error("invalid locator: {kind}")]
    InvalidLocator { kind: &'static str },
    #[error("invalid annotation field: {kind}")]
    InvalidAnnotation { kind: &'static str },
    #[error("invalid identity value: {kind}")]
    InvalidIdentity { kind: &'static str },
    #[error("collection must not be empty")]
    EmptyCollection,
}

impl CatalogMappedError for DomainError {
    fn error_code(&self) -> ErrorCode {
        let _ = self;
        todo!()
    }
}
