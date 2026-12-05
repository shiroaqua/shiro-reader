#[derive(Debug, Clone)]
pub enum GroupCommand {
    Create { id: String, name: String, parent_id: Option<String> },
    Rename { id: String, name: String },
    Move { id: String, parent_id: Option<String> },
    Dissolve { id: String },
    Archive { id: String },
    Restore { id: String },
    PurgeArchived { ids: Vec<String> },
}
