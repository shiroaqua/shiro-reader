//! CQRS read-path view DTOs projected directly from persisted SQLite scalars.

use serde::{Deserialize, Serialize};

/// CQRS read-path display view of book authors without re-running write-side domain validation.
///
/// Decouples query view DTOs from ORM persistence wrapper scalars.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookAuthorsView(Vec<String>);

impl BookAuthorsView {
    pub fn from_persisted_strings(authors: Vec<String>) -> Self {
        Self(authors)
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    pub fn into_inner(self) -> Vec<String> {
        self.0
    }
}
