#[derive(Debug, thiserror::Error)]
pub enum BookFileApplicationError {
    #[error("invalid hash format")]
    InvalidHashFormat,

    #[error("bookfile hash mismatch")]
    HashMismatch,

    #[error("bookfile not found")]
    NotFound,

    #[error("bookfile has not been downloaded to this device")]
    NotDownloaded,

    #[error("bookfile already exists")]
    AlreadyExists,

    #[error("bookfile upload conflict")]
    UploadConflict,

    #[error("bookfile upload timed out")]
    UploadTimeout,

    #[error("bookfile size mismatch")]
    SizeMismatch,

    #[error("bookfile byte range not satisfiable for file size {file_size}")]
    RangeNotSatisfiable { file_size: u64 },

    #[error("book type unsupported")]
    Unsupported,

    #[error(transparent)]
    Storage(#[from] anyhow::Error),
}
