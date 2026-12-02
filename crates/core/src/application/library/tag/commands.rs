use uuid::Uuid;

use crate::domain::library::tag::value_objects::TagUndefineStrategy;

#[derive(Debug)]
pub struct DefineTagCommand {
    pub(crate) id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub color: String,
    pub allows_value: bool,
    pub value_regex: Option<String>,
}

impl DefineTagCommand {
    pub fn new(
        name: String,
        parent_id: Option<String>,
        color: String,
        allows_value: bool,
        value_regex: Option<String>,
    ) -> Self {
        Self::new_with_id(
            Uuid::now_v7().to_string(),
            name,
            parent_id,
            color,
            allows_value,
            value_regex,
        )
    }

    pub fn new_with_id(
        id: String,
        name: String,
        parent_id: Option<String>,
        color: String,
        allows_value: bool,
        value_regex: Option<String>,
    ) -> Self {
        Self {
            id,
            name,
            parent_id,
            color,
            allows_value,
            value_regex,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Debug)]
pub struct RenameTagCommand {
    pub id: String,
    pub name: String,
}

#[derive(Debug)]
pub struct RecolorTagCommand {
    pub id: String,
    pub color: String,
}

#[derive(Debug)]
pub struct MoveTagCommand {
    pub id: String,
    pub parent_id: Option<String>,
}

#[derive(Debug)]
pub struct BindBookTagCommand {
    pub book_id: String,
    pub tag_id: String,
    pub value: Option<String>,
}

#[derive(Debug)]
pub struct UnbindBookTagCommand {
    pub book_id: String,
    pub tag_id: String,
}

#[derive(Debug)]
pub struct UndefineTagCommand {
    pub id: String,
    pub strategy: TagUndefineStrategy,
}
