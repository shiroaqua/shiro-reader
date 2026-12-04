#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GroupDomainError {
    #[error("invalid group id")]
    InvalidId,

    #[error("missing group name")]
    MissingName,

    #[error("invalid group name format")]
    InvalidNameFormat,

    #[error("unchanged group name")]
    NameUnchanged,

    #[error("group not found")]
    NotFound,

    #[error("parent group not found")]
    ParentNotFound,

    #[error("group cannot be moved under itself or one of its descendants")]
    InvalidMove,

    #[error("group tree contains duplicate ids, missing parents or a cycle")]
    InvalidTree,

    #[error("group is already archived")]
    AlreadyArchived,

    #[error("group is not archived")]
    NotArchived,

    #[error("group was archived as part of a parent group")]
    ArchivedWithParent,
}
