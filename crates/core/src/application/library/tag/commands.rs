use crate::domain::library::tag::value_objects::TagUndefineStrategy;

#[derive(Debug, Clone)]
pub enum TagCommand {
    Define { id: String, name: String, parent_id: Option<String>, color: String, allows_value: bool, value_regex: Option<String> },
    Undefine { id: String, strategy: TagUndefineStrategy },
    Rename { id: String, name: String },
    Recolor { id: String, color: String },
    Move { id: String, parent_id: Option<String> },
    BindBook { book_id: String, tag_id: String, value: Option<String> },
    UnbindBook { book_id: String, tag_id: String },
}
