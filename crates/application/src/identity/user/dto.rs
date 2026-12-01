use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetUserOutput {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub updated_at: String,
}
