use axum::{
    Json,
    extract::multipart::MultipartError,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use shiro_error_catalog::ErrorCode;
use shiro_http_contract::{ErrorDetail, ErrorResponse};
use tracing::error;

use crate::{
    api::v1::library::book::file::errors::{BookFileAPIError, NetUploadSizeExceeded},
    application::{
        identity::{
            authentication::errors::AuthenticationApplicationError,
            crypto::errors::CryptoApplicationError, errors::IdentityApplicationError,
            user::errors::UserApplicationError,
        },
        library::{
            book::{
                errors::{
                    BookApplicationError, BookmarkApplicationError, HighlightApplicationError,
                },
                file::errors::BookFileApplicationError,
            },
            errors::LibraryApplicationError,
            tag::errors::TagApplicationError,
        },
    },
    domain::library::{
        book::errors::BookmarkDomainError,
        span::errors::BookSpanDomainError,
        tag::errors::TagDomainError,
    },
};

#[derive(Debug)]
pub enum AppError {
    BadRequest { message: &'static str },
    Unauthorized { message: &'static str },
    NotFound { message: &'static str },
    RequestTimeout { message: &'static str },
    Conflict { message: &'static str },
    RangeNotSatisfiable { total_size: u64 },
    PayloadTooLarge,
    Internal(anyhow::Error),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let AppError::RangeNotSatisfiable { total_size } = self {
            let entry = ErrorCode::BookFileRangeNotSatisfiable.entry();
            let body = ErrorResponse {
                error: ErrorDetail {
                    code: entry.code,
                    message: entry.key.to_owned(),
                },
            };
            let content_range = format!("bytes */{total_size}");
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(axum::http::header::CONTENT_RANGE, content_range)],
                Json(body),
            )
                .into_response();
        }

        let (status, message) = match self {
            AppError::BadRequest { message } => (StatusCode::BAD_REQUEST, message),
            AppError::Unauthorized { message } => (StatusCode::UNAUTHORIZED, message),
            AppError::NotFound { message } => (StatusCode::NOT_FOUND, message),
            AppError::RequestTimeout { message } => (StatusCode::REQUEST_TIMEOUT, message),
            AppError::Conflict { message } => (StatusCode::CONFLICT, message),
            AppError::RangeNotSatisfiable { .. } => unreachable!(),
            AppError::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                ErrorCode::CommonPayloadTooLarge.key(),
            ),
            AppError::Internal(error) => {
                let is_net_size_exceeded = error.chain().any(|e| e.is::<NetUploadSizeExceeded>());
                let is_stream_aborted = error.chain().any(|e| e.is::<axum::Error>());

                let is_multipart_limit = !is_stream_aborted
                    && error
                        .chain()
                        .find_map(|e| e.downcast_ref::<MultipartError>())
                        .is_some_and(|e| e.status() == StatusCode::PAYLOAD_TOO_LARGE);

                if is_net_size_exceeded || is_multipart_limit || is_stream_aborted {
                    (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        ErrorCode::CommonPayloadTooLarge.key(),
                    )
                } else {
                    error!(error = ?error, "internal server error");
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        ErrorCode::CommonInternalServerError.key(),
                    )
                }
            }
        };

        let code = ErrorCode::from_key(message)
            .unwrap_or(ErrorCode::Unknown)
            .code();
        let body = ErrorResponse {
            error: ErrorDetail {
                code,
                message: message.to_owned(),
            },
        };

        (status, Json(body)).into_response()
    }
}

impl From<AuthenticationApplicationError> for AppError {
    fn from(value: AuthenticationApplicationError) -> Self {
        match value {
            AuthenticationApplicationError::InvalidCredentials => AppError::Unauthorized {
                message: "identity.authentication.invalid_credentials",
            },
            AuthenticationApplicationError::MissingBearerToken => AppError::Unauthorized {
                message: "identity.authentication.missing_bearer_token",
            },
            AuthenticationApplicationError::InvalidToken => AppError::Unauthorized {
                message: "identity.authentication.invalid_token",
            },
            AuthenticationApplicationError::Storage(error) => AppError::Internal(error),
            AuthenticationApplicationError::NotFound => AppError::NotFound {
                message: "identity.authentication.user_not_found",
            },
        }
    }
}

impl From<IdentityApplicationError> for AppError {
    fn from(value: IdentityApplicationError) -> Self {
        match value {
            IdentityApplicationError::Authentication(error) => error.into(),
            IdentityApplicationError::User(error) => match error {
                UserApplicationError::InvalidId => AppError::BadRequest {
                    message: "identity.user.invalid_id",
                },
                UserApplicationError::MissingUserName => AppError::BadRequest {
                    message: "identity.user.missing_user_name",
                },
                UserApplicationError::InvalidUserNameFormat => AppError::BadRequest {
                    message: "identity.user.invalid_user_name_format",
                },
                UserApplicationError::InvalidPasswordHash => AppError::BadRequest {
                    message: "identity.user.invalid_password_hash",
                },
                UserApplicationError::NotFound => AppError::NotFound {
                    message: "identity.user.not_found",
                },
                UserApplicationError::NameConflict => AppError::Conflict {
                    message: "identity.user.name_conflict",
                },
                UserApplicationError::NameUnchanged => AppError::BadRequest {
                    message: "identity.user.name_unchanged",
                },
                UserApplicationError::PasswordHashUnchanged => AppError::BadRequest {
                    message: "identity.user.password_hash_unchanged",
                },
                UserApplicationError::Storage(error) => AppError::Internal(error),
            },
            IdentityApplicationError::Crypto(error) => match error {
                CryptoApplicationError::InvalidTokenType => AppError::Unauthorized {
                    message: "identity.authentication.invalid_token_type",
                },
                CryptoApplicationError::InvalidToken => AppError::Unauthorized {
                    message: "identity.authentication.invalid_token",
                },
                error => AppError::Internal(error.into()),
            },
        }
    }
}

impl From<LibraryApplicationError> for AppError {
    fn from(value: LibraryApplicationError) -> Self {
        match value {
            LibraryApplicationError::Tag(error) => error.into(),
            LibraryApplicationError::Book(b) => match b {
                BookApplicationError::InvalidId => AppError::BadRequest {
                    message: "library.book.invalid_id",
                },
                BookApplicationError::MissingTitle => AppError::BadRequest {
                    message: "library.book.missing_title",
                },
                BookApplicationError::InvalidTitleFormat => AppError::BadRequest {
                    message: "library.book.invalid_title_format",
                },
                BookApplicationError::NotFound => AppError::NotFound {
                    message: "library.book.not_found",
                },
                BookApplicationError::TitleConflict => AppError::Conflict {
                    message: "library.book.title_conflict",
                },
                BookApplicationError::TitleUnchanged => AppError::BadRequest {
                    message: "library.book.title_unchanged",
                },
                BookApplicationError::AlreadyDeleted => AppError::Conflict {
                    message: "library.book.already_deleted",
                },
                BookApplicationError::NotDeleted => AppError::Conflict {
                    message: "library.book.not_deleted",
                },
                BookApplicationError::InvalidSubtitle => AppError::BadRequest {
                    message: "library.book.invalid_subtitle",
                },
                BookApplicationError::InvalidAuthor => AppError::BadRequest {
                    message: "library.book.invalid_author",
                },
                BookApplicationError::InvalidPublisher => AppError::BadRequest {
                    message: "library.book.invalid_publisher",
                },
                BookApplicationError::InvalidPublishedDate => AppError::BadRequest {
                    message: "library.book.invalid_published_date",
                },
                BookApplicationError::InvalidLanguage => AppError::BadRequest {
                    message: "library.book.invalid_language",
                },
                BookApplicationError::InvalidDescription => AppError::BadRequest {
                    message: "library.book.invalid_description",
                },
                BookApplicationError::InvalidIdentifier => AppError::BadRequest {
                    message: "library.book.invalid_identifier",
                },
                BookApplicationError::SubtitleUnchanged => AppError::BadRequest {
                    message: "library.book.subtitle_unchanged",
                },
                BookApplicationError::AuthorsUnchanged => AppError::BadRequest {
                    message: "library.book.authors_unchanged",
                },
                BookApplicationError::PublisherUnchanged => AppError::BadRequest {
                    message: "library.book.publisher_unchanged",
                },
                BookApplicationError::PublishedDateUnchanged => AppError::BadRequest {
                    message: "library.book.published_date_unchanged",
                },
                BookApplicationError::LanguageUnchanged => AppError::BadRequest {
                    message: "library.book.language_unchanged",
                },
                BookApplicationError::DescriptionUnchanged => AppError::BadRequest {
                    message: "library.book.description_unchanged",
                },
                BookApplicationError::IdentifierUnchanged => AppError::BadRequest {
                    message: "library.book.identifier_unchanged",
                },
                BookApplicationError::InvalidReadingUnitOffset => AppError::BadRequest {
                    message: ErrorCode::BookInvalidReadingUnitOffset.key(),
                },
                BookApplicationError::InvalidBookProgression => AppError::BadRequest {
                    message: ErrorCode::BookInvalidProgression.key(),
                },
                BookApplicationError::InvalidEpubResourcePath => AppError::BadRequest {
                    message: ErrorCode::BookInvalidEpubResourcePath.key(),
                },
                BookApplicationError::InvalidEpubFragment => AppError::BadRequest {
                    message: ErrorCode::BookInvalidEpubFragment.key(),
                },
                BookApplicationError::InvalidEpubCfi => AppError::BadRequest {
                    message: ErrorCode::BookInvalidEpubCfi.key(),
                },
                BookApplicationError::InvalidPdfDestination => AppError::BadRequest {
                    message: ErrorCode::BookInvalidPdfDestination.key(),
                },
                BookApplicationError::InvalidNormalizedRect => AppError::BadRequest {
                    message: ErrorCode::BookInvalidNormalizedRect.key(),
                },
                BookApplicationError::InvalidPdfSelection => AppError::BadRequest {
                    message: ErrorCode::BookInvalidPdfSelection.key(),
                },
                BookApplicationError::ConflictingSectionFilter => AppError::BadRequest {
                    message: ErrorCode::BookConflictingSectionFilter.key(),
                },
                BookApplicationError::LocatorFormatMismatch => AppError::BadRequest {
                    message: ErrorCode::BookLocatorFormatMismatch.key(),
                },
                BookApplicationError::Storage(error) => AppError::Internal(error),
            },
            LibraryApplicationError::Bookmark(err) => match err {
                BookmarkApplicationError::Domain(domain) => match domain {
                    BookmarkDomainError::InvalidId => AppError::BadRequest {
                        message: ErrorCode::BookmarkInvalidId.key(),
                    },
                    BookmarkDomainError::InvalidLabel => AppError::BadRequest {
                        message: ErrorCode::BookmarkInvalidLabel.key(),
                    },
                    BookmarkDomainError::LabelUnchanged => AppError::BadRequest {
                        message: ErrorCode::BookmarkLabelUnchanged.key(),
                    },
                },
                BookmarkApplicationError::NotFound => AppError::NotFound {
                    message: ErrorCode::BookmarkNotFound.key(),
                },
                BookmarkApplicationError::AlreadyExists => AppError::Conflict {
                    message: ErrorCode::BookmarkAlreadyExists.key(),
                },
                BookmarkApplicationError::Storage(error) => AppError::Internal(error),
            },
            LibraryApplicationError::Highlight(err) => match err {
                HighlightApplicationError::Domain(domain) => match domain {
                    BookSpanDomainError::InvalidId => AppError::BadRequest {
                        message: ErrorCode::HighlightInvalidId.key(),
                    },
                    BookSpanDomainError::InvalidQuote => AppError::BadRequest {
                        message: ErrorCode::HighlightInvalidQuote.key(),
                    },
                    BookSpanDomainError::InvalidColorFormat => AppError::BadRequest {
                        message: ErrorCode::HighlightInvalidColorFormat.key(),
                    },
                    BookSpanDomainError::ColorTooTransparent => AppError::BadRequest {
                        message: ErrorCode::HighlightColorTooTransparent.key(),
                    },
                    BookSpanDomainError::InvalidStyle => AppError::BadRequest {
                        message: ErrorCode::HighlightInvalidStyle.key(),
                    },
                    BookSpanDomainError::MissingColorForStyle => AppError::BadRequest {
                        message: ErrorCode::HighlightMissingColor.key(),
                    },
                    BookSpanDomainError::AppearanceUnchanged => AppError::BadRequest {
                        message: ErrorCode::HighlightAppearanceUnchanged.key(),
                    },
                },
                HighlightApplicationError::NotFound => AppError::NotFound {
                    message: ErrorCode::HighlightNotFound.key(),
                },
                HighlightApplicationError::Storage(error) => AppError::Internal(error),
            },
            LibraryApplicationError::BookFile(f) => match f {
                BookFileApplicationError::UploadConflict => AppError::Conflict {
                    message: "library.book.file.upload.conflict",
                },
                BookFileApplicationError::UploadTimeout => AppError::RequestTimeout {
                    message: "library.book.file.upload.timeout",
                },
                BookFileApplicationError::SizeMismatch => AppError::BadRequest {
                    message: "library.book.file.size_mismatch",
                },
                BookFileApplicationError::RangeNotSatisfiable { file_size } => {
                    AppError::RangeNotSatisfiable {
                        total_size: file_size,
                    }
                }
                BookFileApplicationError::AlreadyExists => AppError::Conflict {
                    message: "library.book.file.already_exists",
                },
                BookFileApplicationError::InvalidHashFormat => AppError::BadRequest {
                    message: "library.book.file.invalid_hash_format",
                },
                BookFileApplicationError::HashMismatch => AppError::BadRequest {
                    message: "library.book.file.hash_mismatch",
                },
                BookFileApplicationError::NotFound => AppError::NotFound {
                    message: "library.book.file.not_found",
                },
                BookFileApplicationError::Unsupported => AppError::BadRequest {
                    message: "library.book.file.unsupported",
                },
                BookFileApplicationError::Storage(error) => AppError::Internal(error),
            },
        }
    }
}

impl From<TagApplicationError> for AppError {
    fn from(value: TagApplicationError) -> Self {
        match value {
            TagApplicationError::Domain(error) => match error {
                TagDomainError::InvalidId => Self::BadRequest {
                    message: "library.tag.invalid_id",
                },
                TagDomainError::MissingName => Self::BadRequest {
                    message: "library.tag.missing_name",
                },
                TagDomainError::InvalidNameFormat => Self::BadRequest {
                    message: "library.tag.invalid_name_format",
                },
                TagDomainError::NameUnchanged => Self::BadRequest {
                    message: "library.tag.name_unchanged",
                },
                TagDomainError::InvalidColor => Self::BadRequest {
                    message: "library.tag.invalid_color",
                },
                TagDomainError::ColorUnchanged => Self::BadRequest {
                    message: "library.tag.color_unchanged",
                },
                TagDomainError::InvalidValueRegex => Self::BadRequest {
                    message: "library.tag.invalid_value_regex",
                },
                TagDomainError::ValueRegexNotAllowed => Self::BadRequest {
                    message: "library.tag.value_regex_not_allowed",
                },
                TagDomainError::ValueRequired => Self::BadRequest {
                    message: "library.tag.value_required",
                },
                TagDomainError::ValueNotAllowed => Self::BadRequest {
                    message: "library.tag.value_not_allowed",
                },
                TagDomainError::ValueRegexMismatch => Self::BadRequest {
                    message: "library.tag.value_regex_mismatch",
                },
                TagDomainError::AlreadyDeleted => Self::Conflict {
                    message: "library.tag.already_deleted",
                },
                TagDomainError::NotDeleted => Self::Conflict {
                    message: "library.tag.not_deleted",
                },
                TagDomainError::NotFound => Self::NotFound {
                    message: "library.tag.not_found",
                },
                TagDomainError::ParentNotFound => Self::NotFound {
                    message: "library.tag.parent_not_found",
                },
                TagDomainError::InvalidMove => Self::BadRequest {
                    message: "library.tag.invalid_move",
                },
                TagDomainError::InvalidTree => Self::Internal(error.into()),
            },
            TagApplicationError::ParentNotFound => Self::NotFound {
                message: "library.tag.parent_not_found",
            },
            TagApplicationError::SiblingNameConflict => Self::Conflict {
                message: "library.tag.sibling_name_conflict",
            },
            TagApplicationError::Storage(error) => Self::Internal(error),
        }
    }
}

impl From<BookFileAPIError> for AppError {
    fn from(value: BookFileAPIError) -> Self {
        match value {
            BookFileAPIError::DuplicateHashField => AppError::BadRequest {
                message: "library.book.file.upload.duplicate_hash",
            },
            BookFileAPIError::MissingHashField => AppError::BadRequest {
                message: "library.book.file.upload.missing_hash",
            },
            BookFileAPIError::DuplicateSizeField => AppError::BadRequest {
                message: "library.book.file.upload.duplicate_size",
            },
            BookFileAPIError::MissingSizeField => AppError::BadRequest {
                message: "library.book.file.upload.missing_size",
            },
            BookFileAPIError::InvalidSizeField => AppError::BadRequest {
                message: "library.book.file.upload.invalid_size",
            },
            BookFileAPIError::MissingFileField => AppError::BadRequest {
                message: "library.book.file.upload.missing_file",
            },
        }
    }
}

impl From<MultipartError> for AppError {
    fn from(value: MultipartError) -> Self {
        AppError::Internal(anyhow::Error::new(value))
    }
}

#[cfg(test)]
mod tests {
    use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};
    use shiro_error_catalog::ErrorCode;
    use shiro_http_contract::ErrorResponse;

    use super::*;

    async fn assert_app_error(
        err: impl Into<AppError>,
        expected_status: StatusCode,
        expected_code: ErrorCode,
    ) -> ErrorResponse {
        let resp = err.into().into_response();
        assert_eq!(resp.status(), expected_status);
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        let parsed: ErrorResponse = serde_json::from_slice(&bytes).unwrap();
        assert_ne!(parsed.error.code, ErrorCode::Unknown.code());
        assert_eq!(parsed.error.code, expected_code.code());
        assert_eq!(parsed.error.message, expected_code.key());
        parsed
    }

    #[tokio::test]
    async fn all_application_and_api_errors_map_to_known_http_statuses_and_catalog_codes() {
        let storage_err = || anyhow::anyhow!("internal sqlite detail");

        for (err, status, code) in [
            (
                AuthenticationApplicationError::InvalidCredentials,
                StatusCode::UNAUTHORIZED,
                ErrorCode::AuthenticationInvalidCredentials,
            ),
            (
                AuthenticationApplicationError::MissingBearerToken,
                StatusCode::UNAUTHORIZED,
                ErrorCode::AuthenticationMissingBearerToken,
            ),
            (
                AuthenticationApplicationError::InvalidToken,
                StatusCode::UNAUTHORIZED,
                ErrorCode::AuthenticationInvalidToken,
            ),
            (
                AuthenticationApplicationError::NotFound,
                StatusCode::NOT_FOUND,
                ErrorCode::AuthenticationUserNotFound,
            ),
            (
                AuthenticationApplicationError::Storage(storage_err()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
        ] {
            assert_app_error(err, status, code).await;
        }

        for (err, status, code) in [
            (
                UserApplicationError::InvalidId,
                StatusCode::BAD_REQUEST,
                ErrorCode::UserInvalidId,
            ),
            (
                UserApplicationError::MissingUserName,
                StatusCode::BAD_REQUEST,
                ErrorCode::UserMissingName,
            ),
            (
                UserApplicationError::InvalidUserNameFormat,
                StatusCode::BAD_REQUEST,
                ErrorCode::UserInvalidNameFormat,
            ),
            (
                UserApplicationError::InvalidPasswordHash,
                StatusCode::BAD_REQUEST,
                ErrorCode::UserInvalidPasswordHash,
            ),
            (
                UserApplicationError::NotFound,
                StatusCode::NOT_FOUND,
                ErrorCode::UserNotFound,
            ),
            (
                UserApplicationError::NameConflict,
                StatusCode::CONFLICT,
                ErrorCode::UserNameConflict,
            ),
            (
                UserApplicationError::NameUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::UserNameUnchanged,
            ),
            (
                UserApplicationError::PasswordHashUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::UserPasswordHashUnchanged,
            ),
            (
                UserApplicationError::Storage(storage_err()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
        ] {
            assert_app_error(IdentityApplicationError::User(err), status, code).await;
        }

        for (err, status, code) in [
            (
                CryptoApplicationError::InvalidTokenType,
                StatusCode::UNAUTHORIZED,
                ErrorCode::AuthenticationInvalidTokenType,
            ),
            (
                CryptoApplicationError::InvalidToken,
                StatusCode::UNAUTHORIZED,
                ErrorCode::AuthenticationInvalidToken,
            ),
            (
                CryptoApplicationError::SaltGeneration,
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
            (
                CryptoApplicationError::PasswordHashParse("parse".into()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
            (
                CryptoApplicationError::PasswordHash("hash".into()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
            (
                CryptoApplicationError::Internal(storage_err()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
        ] {
            assert_app_error(IdentityApplicationError::Crypto(err), status, code).await;
        }

        for (err, status, code) in [
            (
                BookApplicationError::InvalidId,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidId,
            ),
            (
                BookApplicationError::MissingTitle,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookMissingTitle,
            ),
            (
                BookApplicationError::InvalidTitleFormat,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidTitleFormat,
            ),
            (
                BookApplicationError::NotFound,
                StatusCode::NOT_FOUND,
                ErrorCode::BookNotFound,
            ),
            (
                BookApplicationError::TitleConflict,
                StatusCode::CONFLICT,
                ErrorCode::BookTitleConflict,
            ),
            (
                BookApplicationError::TitleUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookTitleUnchanged,
            ),
            (
                BookApplicationError::AlreadyDeleted,
                StatusCode::CONFLICT,
                ErrorCode::BookAlreadyDeleted,
            ),
            (
                BookApplicationError::NotDeleted,
                StatusCode::CONFLICT,
                ErrorCode::BookNotDeleted,
            ),
            (
                BookApplicationError::InvalidSubtitle,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidSubtitle,
            ),
            (
                BookApplicationError::InvalidAuthor,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidAuthor,
            ),
            (
                BookApplicationError::InvalidPublisher,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidPublisher,
            ),
            (
                BookApplicationError::InvalidPublishedDate,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidPublishedDate,
            ),
            (
                BookApplicationError::InvalidLanguage,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidLanguage,
            ),
            (
                BookApplicationError::InvalidDescription,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidDescription,
            ),
            (
                BookApplicationError::InvalidIdentifier,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidIdentifier,
            ),
            (
                BookApplicationError::SubtitleUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookSubtitleUnchanged,
            ),
            (
                BookApplicationError::AuthorsUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookAuthorsUnchanged,
            ),
            (
                BookApplicationError::PublisherUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookPublisherUnchanged,
            ),
            (
                BookApplicationError::PublishedDateUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookPublishedDateUnchanged,
            ),
            (
                BookApplicationError::LanguageUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookLanguageUnchanged,
            ),
            (
                BookApplicationError::DescriptionUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookDescriptionUnchanged,
            ),
            (
                BookApplicationError::IdentifierUnchanged,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookIdentifierUnchanged,
            ),
            (
                BookApplicationError::InvalidReadingUnitOffset,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidReadingUnitOffset,
            ),
            (
                BookApplicationError::InvalidBookProgression,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidProgression,
            ),
            (
                BookApplicationError::InvalidEpubResourcePath,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidEpubResourcePath,
            ),
            (
                BookApplicationError::InvalidEpubFragment,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidEpubFragment,
            ),
            (
                BookApplicationError::InvalidEpubCfi,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidEpubCfi,
            ),
            (
                BookApplicationError::InvalidPdfDestination,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidPdfDestination,
            ),
            (
                BookApplicationError::InvalidNormalizedRect,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidNormalizedRect,
            ),
            (
                BookApplicationError::InvalidPdfSelection,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookInvalidPdfSelection,
            ),
            (
                BookApplicationError::ConflictingSectionFilter,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookConflictingSectionFilter,
            ),
            (
                BookApplicationError::LocatorFormatMismatch,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookLocatorFormatMismatch,
            ),
            (
                BookApplicationError::Storage(storage_err()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
        ] {
            assert_app_error(LibraryApplicationError::Book(err), status, code).await;
        }

        for (err, status, code) in [
            (
                BookFileApplicationError::UploadConflict,
                StatusCode::CONFLICT,
                ErrorCode::BookFileUploadConflict,
            ),
            (
                BookFileApplicationError::UploadTimeout,
                StatusCode::REQUEST_TIMEOUT,
                ErrorCode::BookFileUploadTimeout,
            ),
            (
                BookFileApplicationError::SizeMismatch,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileSizeMismatch,
            ),
            (
                BookFileApplicationError::RangeNotSatisfiable { file_size: 123 },
                StatusCode::RANGE_NOT_SATISFIABLE,
                ErrorCode::BookFileRangeNotSatisfiable,
            ),
            (
                BookFileApplicationError::AlreadyExists,
                StatusCode::CONFLICT,
                ErrorCode::BookFileAlreadyExists,
            ),
            (
                BookFileApplicationError::InvalidHashFormat,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileInvalidHashFormat,
            ),
            (
                BookFileApplicationError::HashMismatch,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileHashMismatch,
            ),
            (
                BookFileApplicationError::NotFound,
                StatusCode::NOT_FOUND,
                ErrorCode::BookFileNotFound,
            ),
            (
                BookFileApplicationError::Unsupported,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileUnsupported,
            ),
            (
                BookFileApplicationError::Storage(storage_err()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
        ] {
            assert_app_error(LibraryApplicationError::BookFile(err), status, code).await;
        }

        for (err, status, code) in [
            (
                TagApplicationError::Domain(TagDomainError::InvalidId),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagInvalidId,
            ),
            (
                TagApplicationError::Domain(TagDomainError::MissingName),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagMissingName,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidNameFormat),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagInvalidNameFormat,
            ),
            (
                TagApplicationError::Domain(TagDomainError::NameUnchanged),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagNameUnchanged,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidColor),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagInvalidColor,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ColorUnchanged),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagColorUnchanged,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidValueRegex),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagInvalidValueRegex,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ValueRegexNotAllowed),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagValueRegexNotAllowed,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ValueRequired),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagValueRequired,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ValueNotAllowed),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagValueNotAllowed,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ValueRegexMismatch),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagValueRegexMismatch,
            ),
            (
                TagApplicationError::Domain(TagDomainError::AlreadyDeleted),
                StatusCode::CONFLICT,
                ErrorCode::TagAlreadyDeleted,
            ),
            (
                TagApplicationError::Domain(TagDomainError::NotDeleted),
                StatusCode::CONFLICT,
                ErrorCode::TagNotDeleted,
            ),
            (
                TagApplicationError::Domain(TagDomainError::NotFound),
                StatusCode::NOT_FOUND,
                ErrorCode::TagNotFound,
            ),
            (
                TagApplicationError::Domain(TagDomainError::ParentNotFound),
                StatusCode::NOT_FOUND,
                ErrorCode::TagParentNotFound,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidMove),
                StatusCode::BAD_REQUEST,
                ErrorCode::TagInvalidMove,
            ),
            (
                TagApplicationError::Domain(TagDomainError::InvalidTree),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
            (
                TagApplicationError::ParentNotFound,
                StatusCode::NOT_FOUND,
                ErrorCode::TagParentNotFound,
            ),
            (
                TagApplicationError::SiblingNameConflict,
                StatusCode::CONFLICT,
                ErrorCode::TagSiblingNameConflict,
            ),
            (
                TagApplicationError::Storage(storage_err()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
        ] {
            assert_app_error(LibraryApplicationError::Tag(err), status, code).await;
        }

        for (err, status, code) in [
            (
                BookmarkApplicationError::Domain(BookmarkDomainError::InvalidId),
                StatusCode::BAD_REQUEST,
                ErrorCode::BookmarkInvalidId,
            ),
            (
                BookmarkApplicationError::Domain(BookmarkDomainError::InvalidLabel),
                StatusCode::BAD_REQUEST,
                ErrorCode::BookmarkInvalidLabel,
            ),
            (
                BookmarkApplicationError::Domain(BookmarkDomainError::LabelUnchanged),
                StatusCode::BAD_REQUEST,
                ErrorCode::BookmarkLabelUnchanged,
            ),
            (
                BookmarkApplicationError::NotFound,
                StatusCode::NOT_FOUND,
                ErrorCode::BookmarkNotFound,
            ),
            (
                BookmarkApplicationError::AlreadyExists,
                StatusCode::CONFLICT,
                ErrorCode::BookmarkAlreadyExists,
            ),
            (
                BookmarkApplicationError::Storage(storage_err()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
        ] {
            assert_app_error(LibraryApplicationError::Bookmark(err), status, code).await;
        }

        for (err, status, code) in [
            (
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidId),
                StatusCode::BAD_REQUEST,
                ErrorCode::HighlightInvalidId,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidQuote),
                StatusCode::BAD_REQUEST,
                ErrorCode::HighlightInvalidQuote,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidColorFormat),
                StatusCode::BAD_REQUEST,
                ErrorCode::HighlightInvalidColorFormat,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::ColorTooTransparent),
                StatusCode::BAD_REQUEST,
                ErrorCode::HighlightColorTooTransparent,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::InvalidStyle),
                StatusCode::BAD_REQUEST,
                ErrorCode::HighlightInvalidStyle,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::MissingColorForStyle),
                StatusCode::BAD_REQUEST,
                ErrorCode::HighlightMissingColor,
            ),
            (
                HighlightApplicationError::Domain(BookSpanDomainError::AppearanceUnchanged),
                StatusCode::BAD_REQUEST,
                ErrorCode::HighlightAppearanceUnchanged,
            ),
            (
                HighlightApplicationError::NotFound,
                StatusCode::NOT_FOUND,
                ErrorCode::HighlightNotFound,
            ),
            (
                HighlightApplicationError::Storage(storage_err()),
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::CommonInternalServerError,
            ),
        ] {
            assert_app_error(LibraryApplicationError::Highlight(err), status, code).await;
        }

        for (err, status, code) in [
            (
                BookFileAPIError::DuplicateHashField,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileUploadDuplicateHash,
            ),
            (
                BookFileAPIError::MissingHashField,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileUploadMissingHash,
            ),
            (
                BookFileAPIError::DuplicateSizeField,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileUploadDuplicateSize,
            ),
            (
                BookFileAPIError::MissingSizeField,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileUploadMissingSize,
            ),
            (
                BookFileAPIError::InvalidSizeField,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileUploadInvalidSize,
            ),
            (
                BookFileAPIError::MissingFileField,
                StatusCode::BAD_REQUEST,
                ErrorCode::BookFileUploadMissingFile,
            ),
        ] {
            assert_app_error(err, status, code).await;
        }

        assert_app_error(
            AppError::RequestTimeout {
                message: ErrorCode::BookFileUploadTimeout.key(),
            },
            StatusCode::REQUEST_TIMEOUT,
            ErrorCode::BookFileUploadTimeout,
        )
        .await;

        assert_app_error(
            AppError::PayloadTooLarge,
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::CommonPayloadTooLarge,
        )
        .await;

        let range_resp = AppError::RangeNotSatisfiable { total_size: 456 }.into_response();
        assert_eq!(range_resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(range_resp.headers()["content-range"], "bytes */456");
    }

    #[tokio::test]
    async fn internal_errors_redact_details_and_recognize_upload_size_markers() {
        let resp = AppError::Internal(anyhow::anyhow!("sensitive db secret")).into_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(!text.contains("sensitive db secret"));
        let parsed: ErrorResponse = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            parsed.error.code,
            ErrorCode::CommonInternalServerError.code()
        );
        assert_eq!(
            parsed.error.message,
            ErrorCode::CommonInternalServerError.key()
        );

        assert_app_error(
            AppError::Internal(anyhow::Error::new(NetUploadSizeExceeded)),
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::CommonPayloadTooLarge,
        )
        .await;
        assert_app_error(
            AppError::Internal(anyhow::Error::new(axum::Error::new(std::io::Error::other(
                "aborted",
            )))),
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::CommonPayloadTooLarge,
        )
        .await;
    }
}
