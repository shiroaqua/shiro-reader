use serde::{Deserialize, Serialize};
use shiro_error_catalog::{AppLocale, ErrorEventPayload};

use self::compat::{TagDefinitionOutput, TagTreeNodeOutput, TagUndefineStrategy};
use crate::{config::AppTheme, tag_value::TagValueType};

/// Phase 1 strangler-fig chokepoint isolating legacy core symbols so client
/// modules can decouple incrementally before `crates/core` is removed from the workspace.
pub mod compat {
    pub use super::stub_domain_cmds::{
        BookCommand, BookFileDescriptor, BookId, BookTitle, BookType, CoverByteStream,
        GetBookCoverQuery, GetBookFileDescriptorQuery, GetBookNavigationQuery, GroupCommand,
        GroupId, LibraryInvalidation, Phase1BridgeError, TagCommand, TagUndefineStrategy,
    };
    pub use super::stub_dtos::{
        ArchivedBookDto, ArchivedGroupDto, ArchivedItemDto, BookAnchorDto, BookDetailDto,
        BookMetadataOutput, BookNavigationOutput, BookSummaryDto, BookTagIndexEntryDto,
        BookTagOutput, BookmarkLocatorDto, BookmarkOutput, EpubNavTargetDto,
        EpubPointTargetDto, EpubRangeTargetDto, GroupOutput, GroupTreeNodeOutput,
        HighlightAppearanceDto, HighlightLocatorDto, HighlightOutput, HighlightStyleDto,
        LinearUnitOutput, NavigationLocatorDto, NormalizedRectDto, PdfDestDto,
        PdfPageRectsDto, PdfSelectionTargetDto, TagDefinitionOutput, TagTreeNodeOutput,
        TocNodeOutput,
    };
    pub use crate::library_scheduler::actor::stub_engine::{
        StubBookFileService as SqliteBookFileService, StubLocalLibrary as LocalLibrary,
        stub_checkpoint_library_wal as checkpoint_library_wal,
        stub_detect_book_type as detect_book_type,
        stub_extract_book_file_metadata_title as extract_book_file_metadata_title,
    };
}

/// Phase 1 transitional standalone serde view DTO stubs decoupled from legacy core.
#[allow(dead_code)]
pub(crate) mod stub_dtos {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct BookSummaryDto {
        pub id: String,
        pub title: String,
        pub file_hash: String,
        pub book_type: String,
        pub file_size: u64,
        pub group_id: Option<String>,
        pub created_at: String,
        pub updated_at: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ArchivedBookDto {
        #[serde(flatten)]
        pub book: BookSummaryDto,
        pub archived_at: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum ArchivedItemDto {
        Book(ArchivedBookDto),
        Group(ArchivedGroupDto),
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct BookDetailDto {
        pub title: String,
        pub file_hash: String,
        pub group_id: Option<String>,
        pub metadata: BookMetadataOutput,
        pub tags: Vec<BookTagOutput>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct BookMetadataOutput {
        pub book_id: String,
        pub subtitle: Option<String>,
        pub authors: Vec<String>,
        pub publisher: Option<String>,
        pub published_date: Option<String>,
        pub language: Option<String>,
        pub description: Option<String>,
        pub identifier: Option<String>,
        pub book_type: String,
        pub file_size: u64,
        pub page_count: Option<u32>,
        pub created_at: String,
        pub updated_at: String,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct BookNavigationOutput {
        pub toc: Vec<TocNodeOutput>,
        pub linear_units: Vec<LinearUnitOutput>,
        pub total_weight: u64,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct TocNodeOutput {
        pub parent: Option<u32>,
        pub depth: u16,
        pub subtree_end: u32,
        pub title: String,
        pub locator: Option<NavigationLocatorDto>,
        pub unit_index: Option<u32>,
        pub unit_offset: f32,
        pub start_progression: Option<f64>,
        pub flags: u16,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct LinearUnitOutput {
        pub index: u32,
        pub is_linear: bool,
        pub weight: u64,
        pub cumulative_weight: u64,
        pub display_label: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum BookAnchorDto<E, P> {
        Epub {
            spine_index: Option<u32>,
            href: String,
            target: E,
        },
        Pdf {
            page_index: u32,
            target: P,
        },
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum EpubNavTargetDto {
        Start,
        Fragment { fragment: String },
        Cfi { cfi: String },
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum EpubPointTargetDto {
        Cfi { cfi: String },
        UnitOffset { offset: f32 },
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct EpubRangeTargetDto {
        pub cfi: String,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum PdfDestDto {
        PageOnly,
        Xyz {
            left: Option<f32>,
            top: Option<f32>,
            zoom: Option<f32>,
            normalized_top: Option<f32>,
        },
        FitH {
            top: Option<f32>,
            normalized_top: Option<f32>,
        },
        FitPage,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct NormalizedRectDto {
        pub left: f32,
        pub top: f32,
        pub width: f32,
        pub height: f32,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct PdfPageRectsDto {
        pub page_index: u32,
        pub rects: Vec<NormalizedRectDto>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct PdfSelectionTargetDto {
        pub rects: Vec<NormalizedRectDto>,
        #[serde(default)]
        pub extra_pages: Vec<PdfPageRectsDto>,
    }

    pub type NavigationLocatorDto = BookAnchorDto<EpubNavTargetDto, PdfDestDto>;
    pub type BookmarkLocatorDto = BookAnchorDto<EpubPointTargetDto, PdfDestDto>;
    pub type HighlightLocatorDto = BookAnchorDto<EpubRangeTargetDto, PdfSelectionTargetDto>;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct BookmarkOutput {
        pub id: String,
        pub book_id: String,
        pub locator: BookmarkLocatorDto,
        pub progression: Option<f64>,
        pub label: Option<String>,
        pub created_at: String,
        pub updated_at: String,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum HighlightStyleDto {
        Highlight,
        Underline,
        WavyUnderline,
        Strikethrough,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct HighlightAppearanceDto {
        pub style: HighlightStyleDto,
        #[serde(default)]
        pub color: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct HighlightOutput {
        pub id: String,
        pub book_id: String,
        pub locator: HighlightLocatorDto,
        pub progression: Option<f64>,
        pub quote: String,
        pub appearance: HighlightAppearanceDto,
        pub created_at: String,
        pub updated_at: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct GroupOutput {
        pub id: String,
        pub name: String,
        pub parent_id: Option<String>,
        pub created_at: String,
        pub updated_at: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct GroupTreeNodeOutput {
        #[serde(flatten)]
        pub group: GroupOutput,
        pub children: Vec<GroupTreeNodeOutput>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ArchivedGroupDto {
        pub id: String,
        pub name: String,
        pub parent_id: Option<String>,
        pub created_at: String,
        pub updated_at: String,
        pub archived_at: String,
        pub child_group_count: u64,
        pub book_count: u64,
        pub preview_book_ids: Vec<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct BookTagOutput {
        pub tag_id: String,
        pub value: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct BookTagIndexEntryDto {
        pub book_id: String,
        pub tags: Vec<BookTagOutput>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct TagDefinitionOutput {
        pub id: String,
        pub name: String,
        pub parent_id: Option<String>,
        pub color: String,
        pub allows_value: bool,
        pub value_regex: Option<String>,
        pub created_at: String,
        pub updated_at: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct TagTreeNodeOutput {
        #[serde(flatten)]
        pub tag: TagDefinitionOutput,
        pub children: Vec<TagTreeNodeOutput>,
    }
}

/// Phase 1 transitional strongly typed IDs, commands, invalidation events, and
/// `CatalogMappedError` bridge stubs decoupled from legacy core.
#[allow(dead_code)]
pub(crate) mod stub_domain_cmds {
    use std::{fmt, io, pin::Pin};

    use bytes::Bytes;
    use futures_util::Stream;
    use serde::{Deserialize, Serialize};
    use shiro_error_catalog::{CatalogMappedError, ErrorCode};
    use uuid::Uuid;

    use super::stub_dtos::{BookmarkLocatorDto, HighlightAppearanceDto, HighlightLocatorDto};

    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    pub struct BookId(Uuid);

    impl BookId {
        pub const fn from_uuid(id: Uuid) -> Self {
            Self(id)
        }

        pub fn parse(raw: &str) -> Result<Self, Phase1BridgeError> {
            Uuid::parse_str(raw)
                .map(Self)
                .map_err(|_| Phase1BridgeError::InvalidId)
        }

        pub const fn as_uuid(self) -> Uuid {
            self.0
        }
    }

    impl fmt::Display for BookId {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    #[repr(transparent)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    pub struct GroupId(Uuid);

    impl GroupId {
        pub const fn from_uuid(id: Uuid) -> Self {
            Self(id)
        }

        pub const fn as_uuid(self) -> Uuid {
            self.0
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "UPPERCASE")]
    pub enum BookType {
        Pdf,
        Epub,
    }

    impl BookType {
        #[allow(non_upper_case_globals)]
        pub const PDF: Self = Self::Pdf;
        #[allow(non_upper_case_globals)]
        pub const EPUB: Self = Self::Epub;

        pub const fn as_str(self) -> &'static str {
            match self {
                Self::Pdf => "PDF",
                Self::Epub => "EPUB",
            }
        }
    }

    impl fmt::Display for BookType {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.as_str())
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct BookTitle(String);

    impl BookTitle {
        pub fn parse(raw: String) -> Result<Self, Phase1BridgeError> {
            if raw.is_empty() {
                return Err(Phase1BridgeError::MissingTitle);
            }
            if raw.trim() != raw || raw.chars().any(char::is_control) {
                return Err(Phase1BridgeError::InvalidTitleFormat);
            }
            Ok(Self(raw))
        }

        pub fn into_inner(self) -> String {
            self.0
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct BookFileDescriptor {
        pub title: String,
        pub file_hash: blake3::Hash,
        pub book_type: BookType,
        pub file_size: u64,
        pub is_archived: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum TagUndefineStrategy {
        Cascade,
        Promote,
    }

    pub type CoverByteStream = Pin<Box<dyn Stream<Item = io::Result<Bytes>> + Send + 'static>>;

    #[derive(Debug, thiserror::Error)]
    pub enum Phase1BridgeError {
        #[error("phase 1 transitional stub: library engine detached")]
        RuntimeNotReady,
        #[error("invalid entity identifier")]
        InvalidId,
        #[error("missing book title")]
        MissingTitle,
        #[error("invalid book title format")]
        InvalidTitleFormat,
        #[error("book file not found")]
        BookFileNotFound,
        #[error("book file already exists")]
        BookFileAlreadyExists,
        #[error("unsupported book file format")]
        UnsupportedBookFile,
    }

    impl CatalogMappedError for Phase1BridgeError {
        fn error_code(&self) -> ErrorCode {
            match self {
                Self::RuntimeNotReady => ErrorCode::RuntimeNotReady,
                Self::InvalidId => ErrorCode::BookInvalidId,
                Self::MissingTitle => ErrorCode::BookMissingTitle,
                Self::InvalidTitleFormat => ErrorCode::BookInvalidTitleFormat,
                Self::BookFileNotFound => ErrorCode::BookFileNotFound,
                Self::BookFileAlreadyExists => ErrorCode::BookFileAlreadyExists,
                Self::UnsupportedBookFile => ErrorCode::BookFileUnsupported,
            }
        }
    }

    impl From<&Phase1BridgeError> for ErrorCode {
        fn from(err: &Phase1BridgeError) -> Self {
            err.error_code()
        }
    }

    /// 完整对齐 `ports.rs` 与 `actor.rs` 穷尽匹配的 17 个失活事件变体。
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum LibraryInvalidation {
        BookAdded { book_id: BookId, has_tags: bool },
        BookRenamed { book_id: BookId },
        BookMetadataEdited { book_id: BookId },
        BooksArchived { book_ids: Vec<BookId> },
        BookRestored { book_id: BookId },
        ArchivedBooksPurged { book_ids: Vec<BookId> },
        BooksGroupChanged { book_ids: Vec<BookId> },
        BookBookmarksChanged { book_id: BookId },
        BookHighlightsChanged { book_id: BookId },
        GroupTreeChanged,
        GroupDissolved { moved_book_ids: Vec<BookId>, archived_items_affected: bool },
        GroupArchived { book_ids: Vec<BookId> },
        GroupRestored { book_ids: Vec<BookId> },
        ArchivedGroupsPurged { group_ids: Vec<GroupId>, book_ids: Vec<BookId> },
        TagTreeChanged,
        TagUndefined,
        BookTagBindingsChanged { book_id: BookId },
    }

    /// 完整对齐 `book/commands.rs` 的 14 个书目命令变体。
    #[derive(Debug, Clone)]
    #[allow(clippy::large_enum_variant)]
    pub enum BookCommand {
        Add { id: String, title: String, file_hash: String, group_id: Option<String> },
        MoveToGroup { book_ids: Vec<String>, group_id: Option<String> },
        Archive { ids: Vec<String> },
        Restore { id: String },
        PurgeArchived { ids: Vec<String> },
        Rename { id: String, title: String },
        EditMetadata {
            id: String,
            subtitle: String,
            authors: Vec<String>,
            publisher: String,
            published_date: String,
            language: String,
            description: String,
            identifier: String,
        },
        AddBookmark {
            id: String,
            book_id: String,
            locator: BookmarkLocatorDto,
            progression: Option<f64>,
            label: Option<String>,
        },
        ChangeBookmarkLabel { book_id: String, bookmark_id: String, label: String },
        ClearBookmarkLabel { book_id: String, bookmark_id: String },
        RemoveBookmark { book_id: String, bookmark_id: String },
        AddHighlight {
            id: String,
            book_id: String,
            locator: HighlightLocatorDto,
            progression: Option<f64>,
            quote: String,
            appearance: HighlightAppearanceDto,
        },
        RestyleHighlight {
            book_id: String,
            highlight_id: String,
            appearance: HighlightAppearanceDto,
        },
        RemoveHighlight { book_id: String, highlight_id: String },
    }

    /// 完整对齐 `group/commands.rs` 的 7 个分组命令变体。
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

    /// 完整对齐 `tag/commands.rs` 的 7 个标签命令变体。
    #[derive(Debug, Clone)]
    pub enum TagCommand {
        Define {
            id: String,
            name: String,
            parent_id: Option<String>,
            color: String,
            allows_value: bool,
            value_regex: Option<String>,
        },
        Undefine { id: String, strategy: TagUndefineStrategy },
        Rename { id: String, name: String },
        Recolor { id: String, color: String },
        Move { id: String, parent_id: Option<String> },
        BindBook { book_id: String, tag_id: String, value: Option<String> },
        UnbindBook { book_id: String, tag_id: String },
    }

    #[derive(Debug, Clone)]
    pub struct GetBookCoverQuery {
        pub id: String,
    }

    #[derive(Debug, Clone)]
    pub struct GetBookNavigationQuery {
        pub id: String,
    }

    #[derive(Debug, Clone)]
    pub struct GetBookFileDescriptorQuery {
        pub id: String,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UndefineTagStrategyDto {
    Cascade,
    Promote,
}

impl From<UndefineTagStrategyDto> for TagUndefineStrategy {
    fn from(value: UndefineTagStrategyDto) -> Self {
        match value {
            UndefineTagStrategyDto::Cascade => Self::Cascade,
            UndefineTagStrategyDto::Promote => Self::Promote,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportActiveStage {
    Staging,
    Finalizing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ImportTaskStatusDto {
    Queued,
    Active {
        stage: ImportActiveStage,
        progress_percent: u8,
        bytes_processed: u64,
        total_bytes: Option<u64>,
        speed_bytes_per_sec: Option<u64>,
        eta_seconds: Option<u64>,
    },
    Succeeded {
        book_id: String,
        title: String,
    },
    Failed {
        error: ErrorEventPayload,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportTaskDto {
    pub id: u64,
    pub file_name: String,
    pub status: ImportTaskStatusDto,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSessionStatsDto {
    pub total: usize,
    pub remaining: usize,
    pub active: usize,
    pub succeeded: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPanelSnapshotDto {
    pub revision: u64,
    pub visible: bool,
    pub concurrency: usize,
    pub completed_counter: u64,
    pub stats: ImportSessionStatsDto,
    pub has_dismissible_errors: bool,
    pub tasks: Vec<ImportTaskDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupPhase {
    Ready,
    StartupFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupDiagnostic {
    pub error_id: String,
    pub code: u32,
    pub key: String,
    pub message: String,
    pub detail: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapStateDto {
    pub phase: StartupPhase,
    pub pending_restart: bool,
    pub locale: AppLocale,
    pub theme: AppTheme,
    pub configured_library_root: String,
    pub default_library_root: String,
    pub can_pick_library_dir: bool,
    pub can_import_books: bool,
    pub cover_url_base: String,
    pub startup_error: Option<StartupDiagnostic>,
    pub buffered_errors: Vec<ErrorEventPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsRequest {
    pub locale: Option<AppLocale>,
    pub local_library_root: Option<String>,
}

/// Client-facing tag definition carrying a resolved [`TagValueType`] and optional regex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagDefinitionDto {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub color: String,
    pub value_type: TagValueType,
    pub value_regex: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<TagDefinitionOutput> for TagDefinitionDto {
    fn from(output: TagDefinitionOutput) -> Self {
        let normalized_regex = output.value_regex.filter(|pattern| !pattern.is_empty());
        let value_type =
            TagValueType::from_value_rule(output.allows_value, normalized_regex.as_deref());
        let value_regex = if output.allows_value {
            normalized_regex
        } else {
            None
        };
        Self {
            id: output.id,
            name: output.name,
            parent_id: output.parent_id,
            color: output.color,
            value_type,
            value_regex,
            created_at: output.created_at,
            updated_at: output.updated_at,
        }
    }
}

/// Client-facing tag tree node wrapping [`TagDefinitionDto`] and recursive children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagTreeNodeDto {
    #[serde(flatten)]
    pub tag: TagDefinitionDto,
    pub children: Vec<TagTreeNodeDto>,
}

impl From<TagTreeNodeOutput> for TagTreeNodeDto {
    fn from(node: TagTreeNodeOutput) -> Self {
        Self {
            tag: node.tag.into(),
            children: node.children.into_iter().map(Into::into).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_panel_snapshot_serializes_with_camel_case_tagged_status() {
        let snap = ImportPanelSnapshotDto {
            revision: 3,
            visible: true,
            concurrency: 4,
            completed_counter: 12,
            stats: ImportSessionStatsDto {
                total: 2,
                remaining: 1,
                active: 1,
                succeeded: 1,
                failed: 0,
            },
            has_dismissible_errors: false,
            tasks: vec![ImportTaskDto {
                id: 7,
                file_name: "demo.epub".to_owned(),
                status: ImportTaskStatusDto::Active {
                    stage: ImportActiveStage::Staging,
                    progress_percent: 42,
                    bytes_processed: 1024,
                    total_bytes: Some(2048),
                    speed_bytes_per_sec: Some(512),
                    eta_seconds: Some(2),
                },
            }],
        };

        let value = serde_json::to_value(&snap).unwrap();
        assert_eq!(value["completedCounter"], 12);
        assert_eq!(value["hasDismissibleErrors"], false);
        assert_eq!(value["tasks"][0]["fileName"], "demo.epub");
        assert_eq!(value["tasks"][0]["status"]["state"], "active");
        assert_eq!(value["tasks"][0]["status"]["stage"], "staging");
        assert_eq!(value["tasks"][0]["status"]["progressPercent"], 42);
        assert_eq!(value["tasks"][0]["status"]["bytesProcessed"], 1024);
        assert_eq!(value["tasks"][0]["status"]["totalBytes"], 2048);
        assert_eq!(value["tasks"][0]["status"]["speedBytesPerSec"], 512);
        assert_eq!(value["tasks"][0]["status"]["etaSeconds"], 2);
    }

    #[test]
    fn tag_definition_dto_maps_custom_regex_to_text_and_preserves_regex() {
        let custom = TagDefinitionOutput {
            id: "tag-1".to_owned(),
            name: "Code".to_owned(),
            parent_id: None,
            color: "#336699".to_owned(),
            allows_value: true,
            value_regex: Some("[A-Z]{3}".to_owned()),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
        };
        let dto = TagDefinitionDto::from(custom);
        assert_eq!(dto.value_type, TagValueType::Text);
        assert_eq!(dto.value_regex.as_deref(), Some("[A-Z]{3}"));

        let empty_regex = TagDefinitionOutput {
            id: "tag-2".to_owned(),
            name: "Note".to_owned(),
            parent_id: None,
            color: "#336699".to_owned(),
            allows_value: true,
            value_regex: Some(String::new()),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
        };
        let empty_dto = TagDefinitionDto::from(empty_regex);
        assert_eq!(empty_dto.value_type, TagValueType::Text);
        assert_eq!(empty_dto.value_regex, None);

        let disabled = TagDefinitionOutput {
            id: "tag-3".to_owned(),
            name: "Flag".to_owned(),
            parent_id: None,
            color: "#336699".to_owned(),
            allows_value: false,
            value_regex: Some("[A-Z]+".to_owned()),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
        };
        let disabled_dto = TagDefinitionDto::from(disabled);
        assert_eq!(disabled_dto.value_type, TagValueType::None);
        assert_eq!(disabled_dto.value_regex, None);
    }

    #[test]
    fn tag_tree_node_dto_flattens_fields_and_converts_children() {
        let node = TagTreeNodeOutput {
            tag: TagDefinitionOutput {
                id: "root".to_owned(),
                name: "Root".to_owned(),
                parent_id: None,
                color: "#112233".to_owned(),
                allows_value: true,
                value_regex: TagValueType::Date.default_regex().map(str::to_owned),
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
            },
            children: vec![TagTreeNodeOutput {
                tag: TagDefinitionOutput {
                    id: "child".to_owned(),
                    name: "Child".to_owned(),
                    parent_id: Some("root".to_owned()),
                    color: "#445566".to_owned(),
                    allows_value: true,
                    value_regex: Some("^[0-9]{4}$".to_owned()),
                    created_at: "2026-01-01T00:00:00Z".to_owned(),
                    updated_at: "2026-01-01T00:00:00Z".to_owned(),
                },
                children: vec![],
            }],
        };

        let dto = TagTreeNodeDto::from(node);
        let value = serde_json::to_value(&dto).unwrap();
        assert_eq!(value["id"], "root");
        assert_eq!(value["value_type"], "date");
        assert_eq!(
            value["value_regex"],
            TagValueType::Date.default_regex().unwrap()
        );
        assert!(value.get("allows_value").is_none());
        assert_eq!(value["children"][0]["id"], "child");
        assert_eq!(value["children"][0]["parent_id"], "root");
        assert_eq!(value["children"][0]["value_type"], "text");
        assert_eq!(value["children"][0]["value_regex"], "^[0-9]{4}$");
    }
}
