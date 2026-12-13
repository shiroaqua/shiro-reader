//! Cross-workspace immutable local CAS store and lock-free memory registry (`§1.4.5`).

pub mod local_store;

pub use local_store::{ExtractedEpubImportInfo, LocalCasRegistry, LocalCasStore};
