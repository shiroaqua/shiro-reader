use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct CreateGroupCommand {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
}

impl CreateGroupCommand {
    pub fn new(name: String, parent_id: Option<String>) -> Self {
        Self::with_id(Uuid::now_v7().to_string(), name, parent_id)
    }

    pub fn with_id(id: String, name: String, parent_id: Option<String>) -> Self {
        Self {
            id,
            name,
            parent_id,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Debug, Clone)]
pub struct RenameGroupCommand {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct MoveGroupCommand {
    pub id: String,
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DissolveGroupCommand {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct ArchiveGroupCommand {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct RestoreGroupCommand {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct PurgeArchivedGroupsCommand {
    pub ids: Vec<String>,
}
