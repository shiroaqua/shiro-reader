pub mod auth;
pub mod error;
pub mod library;
pub mod meta;
pub mod paths;

pub use auth::{LoginRequest, LogoutRequest, RefreshAccessTokenRequest};
pub use error::{ErrorDetail, ErrorResponse};
pub use library::{
    BOOK_FILE_FIELD_FILE, BOOK_FILE_FIELD_HASH, BOOK_FILE_FIELD_SIZE, BindBookTagRequest,
    BookFileQuery, BookIdsRequest, BooksQuery, ChangeBookAuthorsRequest,
    ChangeBookDescriptionRequest, ChangeBookIdentifierRequest, ChangeBookLanguageRequest,
    ChangeBookPublishedDateRequest, ChangeBookPublisherRequest, ChangeBookSubtitleRequest,
    ChangeBookmarkLabelRequest, ChangeTagColorRequest, CreateBookRequest, DefineTagRequest,
    DeleteTagQuery, DeleteTagStrategy, MoveTagRequest, RenameBookRequest, RenameTagRequest,
    SectionFilterQuery, UnbindBookTagRequest,
};
pub use meta::ServerMetaResponse;

/// Canonical service identifier returned by `/api/v1/meta` to prevent connecting to non-Shiro servers.
pub const SERVICE_NAME: &str = "shiro-reader";

/// Supported HTTP API protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// Root prefix for all v1 API routes.
pub const API_PREFIX: &str = "/api/v1";

/// Default maximum net book file upload size in Cloud Mode (512 MiB).
pub const DEFAULT_MAX_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_roundtrip_and_protocol_constants() {
        assert_eq!(DEFAULT_MAX_UPLOAD_BYTES, 512 * 1024 * 1024);
        let meta = ServerMetaResponse {
            service: SERVICE_NAME.to_owned(),
            api_version: PROTOCOL_VERSION,
            server_version: "0.0.1".to_owned(),
            max_upload_bytes: DEFAULT_MAX_UPLOAD_BYTES,
        };
        let encoded = serde_json::to_string(&meta).unwrap();
        let decoded: ServerMetaResponse = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, meta);
        assert!(decoded.is_compatible());
    }

    #[test]
    fn sensitive_auth_dtos_redact_secrets_in_debug() {
        let login_req = LoginRequest {
            username: "alice".to_owned(),
            password: "super-secret-password".to_owned(),
        };
        let req_debug = format!("{login_req:?}");
        assert!(req_debug.contains("alice"));
        assert!(!req_debug.contains("super-secret-password"));

        let refresh_req = RefreshAccessTokenRequest {
            token: "refresh-token-secret".to_owned(),
        };
        assert!(!format!("{refresh_req:?}").contains("refresh-token-secret"));

        let logout_req = LogoutRequest {
            token: "logout-refresh-secret".to_owned(),
        };
        assert!(!format!("{logout_req:?}").contains("logout-refresh-secret"));
    }

    #[test]
    fn delete_tag_strategy_and_path_builders_match_v1_contract() {
        assert_eq!(DeleteTagStrategy::Cascade.as_query_str(), "CASCADE");
        assert_eq!(DeleteTagStrategy::Promote.as_query_str(), "PROMOTE");
        assert_eq!(paths::book("b1"), "/api/v1/library/bookshelf/books/b1");
        assert_eq!(
            paths::book_file("b1"),
            "/api/v1/library/bookshelf/books/b1/file"
        );
        assert_eq!(
            paths::BOOK_FILE_ROUTE,
            "/bookshelf/books/{book_id}/file"
        );
        assert_eq!(
            paths::book_navigation("b1"),
            "/api/v1/library/bookshelf/books/b1/navigation"
        );
        assert_eq!(
            paths::BOOK_NAVIGATION_ROUTE,
            "/bookshelf/books/{book_id}/navigation"
        );
        assert_eq!(
            paths::book_metadata("b1"),
            "/api/v1/library/bookshelf/books/b1/metadata"
        );
        assert_eq!(
            paths::BOOK_METADATA_ROUTE,
            "/bookshelf/books/{book_id}/metadata"
        );
        assert_eq!(
            paths::book_metadata_subtitle("b1"),
            "/api/v1/library/bookshelf/books/b1/metadata/subtitle"
        );
        assert_eq!(
            paths::BOOK_METADATA_SUBTITLE_ROUTE,
            "/bookshelf/books/{book_id}/metadata/subtitle"
        );
        assert_eq!(
            paths::book_metadata_authors("b1"),
            "/api/v1/library/bookshelf/books/b1/metadata/authors"
        );
        assert_eq!(
            paths::BOOK_METADATA_AUTHORS_ROUTE,
            "/bookshelf/books/{book_id}/metadata/authors"
        );
        assert_eq!(
            paths::book_metadata_publisher("b1"),
            "/api/v1/library/bookshelf/books/b1/metadata/publisher"
        );
        assert_eq!(
            paths::BOOK_METADATA_PUBLISHER_ROUTE,
            "/bookshelf/books/{book_id}/metadata/publisher"
        );
        assert_eq!(
            paths::book_metadata_published_date("b1"),
            "/api/v1/library/bookshelf/books/b1/metadata/published-date"
        );
        assert_eq!(
            paths::BOOK_METADATA_PUBLISHED_DATE_ROUTE,
            "/bookshelf/books/{book_id}/metadata/published-date"
        );
        assert_eq!(
            paths::book_metadata_language("b1"),
            "/api/v1/library/bookshelf/books/b1/metadata/language"
        );
        assert_eq!(
            paths::BOOK_METADATA_LANGUAGE_ROUTE,
            "/bookshelf/books/{book_id}/metadata/language"
        );
        assert_eq!(
            paths::book_metadata_description("b1"),
            "/api/v1/library/bookshelf/books/b1/metadata/description"
        );
        assert_eq!(
            paths::BOOK_METADATA_DESCRIPTION_ROUTE,
            "/bookshelf/books/{book_id}/metadata/description"
        );
        assert_eq!(
            paths::book_metadata_identifier("b1"),
            "/api/v1/library/bookshelf/books/b1/metadata/identifier"
        );
        assert_eq!(
            paths::BOOK_METADATA_IDENTIFIER_ROUTE,
            "/bookshelf/books/{book_id}/metadata/identifier"
        );
        assert_eq!(
            paths::book_cover("b1"),
            "/api/v1/library/bookshelf/books/b1/cover"
        );
        assert_eq!(
            paths::book_tags("b1"),
            "/api/v1/library/bookshelf/books/b1/tags"
        );
        assert_eq!(
            paths::book_bookmarks("b1"),
            "/api/v1/library/bookshelf/books/b1/bookmarks"
        );
        assert_eq!(
            paths::BOOK_BOOKMARKS_ROUTE,
            "/bookshelf/books/{book_id}/bookmarks"
        );
        assert_eq!(
            paths::book_bookmark("b1", "bm1"),
            "/api/v1/library/bookshelf/books/b1/bookmarks/bm1"
        );
        assert_eq!(
            paths::BOOK_BOOKMARK_ROUTE,
            "/bookshelf/books/{book_id}/bookmarks/{bookmark_id}"
        );
        assert_eq!(
            paths::book_bookmark_label("b1", "bm1"),
            "/api/v1/library/bookshelf/books/b1/bookmarks/bm1/label"
        );
        assert_eq!(
            paths::BOOK_BOOKMARK_LABEL_ROUTE,
            "/bookshelf/books/{book_id}/bookmarks/{bookmark_id}/label"
        );
        assert_eq!(
            paths::book_highlights("b1"),
            "/api/v1/library/bookshelf/books/b1/highlights"
        );
        assert_eq!(
            paths::BOOK_HIGHLIGHTS_ROUTE,
            "/bookshelf/books/{book_id}/highlights"
        );
        assert_eq!(
            paths::book_highlight("b1", "hl1"),
            "/api/v1/library/bookshelf/books/b1/highlights/hl1"
        );
        assert_eq!(
            paths::BOOK_HIGHLIGHT_ROUTE,
            "/bookshelf/books/{book_id}/highlights/{highlight_id}"
        );
        assert_eq!(
            paths::book_highlight_appearance("b1", "hl1"),
            "/api/v1/library/bookshelf/books/b1/highlights/hl1/appearance"
        );
        assert_eq!(
            paths::BOOK_HIGHLIGHT_APPEARANCE_ROUTE,
            "/bookshelf/books/{book_id}/highlights/{highlight_id}/appearance"
        );
        assert_eq!(
            paths::trash_restore("b1"),
            "/api/v1/library/bookshelf/trash/b1/restore"
        );
        assert_eq!(paths::tag("t1"), "/api/v1/library/tags/t1");
        assert_eq!(paths::tag_name("t1"), "/api/v1/library/tags/t1/name");
        assert_eq!(paths::tag_color("t1"), "/api/v1/library/tags/t1/color");
        assert_eq!(paths::tag_parent("t1"), "/api/v1/library/tags/t1/parent");
    }

    #[test]
    fn deny_unknown_fields_rejects_unexpected_keys() {
        let parsed = serde_json::from_str::<CreateBookRequest>(
            r#"{"title":"Book","hash":"abc","extra":true}"#,
        );
        assert!(parsed.is_err());
        assert!(
            serde_json::from_str::<ChangeBookSubtitleRequest>(
                r#"{"subtitle":"Sub","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ChangeBookAuthorsRequest>(
                r#"{"authors":["Alice"],"extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ChangeBookPublisherRequest>(
                r#"{"publisher":"Pub","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ChangeBookPublishedDateRequest>(
                r#"{"published_date":"2024","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ChangeBookLanguageRequest>(
                r#"{"language":"en","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ChangeBookDescriptionRequest>(
                r#"{"description":"Desc","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ChangeBookIdentifierRequest>(
                r#"{"identifier":"9780306406157","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ChangeBookmarkLabelRequest>(
                r#"{"label":"Note","extra":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SectionFilterQuery>(
                r#"{"href":"OEBPS/ch1.xhtml","extra":true}"#
            )
            .is_err()
        );
        let empty_filter = SectionFilterQuery::default();
        assert_eq!(serde_json::to_string(&empty_filter).unwrap(), "{}");
        let epub_filter = SectionFilterQuery {
            href: Some("OEBPS/ch1.xhtml".to_owned()),
            page_index: None,
        };
        assert_eq!(
            serde_json::to_string(&epub_filter).unwrap(),
            r#"{"href":"OEBPS/ch1.xhtml"}"#
        );
    }
}
