#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BookSpanDomainError {
    #[error("invalid book span id")]
    InvalidId,

    #[error("invalid span quote")]
    InvalidQuote,

    #[error("invalid highlight color format")]
    InvalidColorFormat,

    #[error("highlight color opacity must be at least 10%")]
    ColorTooTransparent,

    #[error("invalid highlight style")]
    InvalidStyle,

    #[error("highlight style requires a color")]
    MissingColorForStyle,

    #[error("unchanged highlight appearance")]
    AppearanceUnchanged,
}
