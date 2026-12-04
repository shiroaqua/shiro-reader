use crate::domain::library::group::errors::GroupDomainError;

#[derive(Debug, thiserror::Error)]
pub enum GroupApplicationError {
    #[error(transparent)]
    Domain(#[from] GroupDomainError),

    #[error("parent group not found")]
    ParentNotFound,

    #[error("a sibling group with this name already exists")]
    SiblingNameConflict,

    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}
