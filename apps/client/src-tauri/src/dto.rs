use serde::{Deserialize, Deserializer, Serialize};
use shiro_client_engine::db::{
    BookDetailView, BookSpanItemView, BookTagBindingView, BookmarkItemView, BookshelfCardView,
    ConflictInboxItemView, GroupTreeNodeView, TagTreeNodeView,
};
use shiro_client_engine::{
    BookEvictionNotice, BookEvictionReason, CrossDeviceProgressPrompt, SyncConnectionSnapshot,
    WorkspaceState,
};
use shiro_domain::{
    BookAuthor, BookDescription, BookIdentifier, BookLanguage, BookPublishedDate, BookPublisher,
    BookSubtitle, CompiledTagRegex, DomainError, HighlightAppearance, HighlightStyle,
    TagValueRule, Timestamp,
};
use shiro_protocol::{
    BookLatestPosition, BookMetadataFieldPatch, ClientPlatform, DeviceBookProgressDto,
    SystemInfoDto, TelemetryPayload,
};
use shiro_error_catalog::{AppLocale, ErrorEventPayload};

use crate::config::AppTheme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UndefineTagStrategyDto {
    Cascade,
    Promote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "UPPERCASE")]
pub enum BookTypeDto {
    Epub,
    Pdf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ImportActiveStage {
    Staging,
    Finalizing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportTaskDto {
    pub id: u64,
    pub file_name: String,
    pub status: ImportTaskStatusDto,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportSessionStatsDto {
    pub total: usize,
    pub remaining: usize,
    pub active: usize,
    pub succeeded: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "shiro://import-state")]
pub struct ImportPanelSnapshotDto {
    pub revision: u64,
    pub visible: bool,
    pub concurrency: usize,
    pub completed_counter: u64,
    pub stats: ImportSessionStatsDto,
    pub has_dismissible_errors: bool,
    pub tasks: Vec<ImportTaskDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum StartupPhase {
    Ready,
    StartupFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StartupDiagnostic {
    pub error_id: String,
    pub code: u32,
    pub key: String,
    pub message: String,
    pub detail: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "shiro://runtime-state")]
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
    pub workspace_binding: WorkspaceBindingDto,
    pub sync_status: SyncStatusDto,
    pub conflict_inbox_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsRequest {
    pub locale: Option<AppLocale>,
    pub local_library_root: Option<String>,
}

fn format_timestamp(ts: Timestamp) -> String {
    ts.as_millis().to_string()
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BookSummaryDto {
    pub id: String,
    pub title: String,
    pub file_hash: String,
    #[specta(type = BookTypeDto)]
    pub book_type: String,
    pub file_size: u64,
    pub page_count: u32,
    pub group_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<&BookshelfCardView> for BookSummaryDto {
    fn from(view: &BookshelfCardView) -> Self {
        Self {
            id: view.id.as_uuid().to_string(),
            title: view.title.clone(),
            file_hash: view.file_hash.to_hex(),
            book_type: view.book_type.as_str().to_owned(),
            file_size: view.file_size.as_u64(),
            page_count: view.page_count.as_u32(),
            group_id: view.group_id.map(|id| id.as_uuid().to_string()),
            created_at: format_timestamp(view.created_at),
            updated_at: format_timestamp(view.updated_at),
        }
    }
}

impl From<BookshelfCardView> for BookSummaryDto {
    fn from(view: BookshelfCardView) -> Self {
        Self::from(&view)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ArchivedBookDto {
    #[serde(flatten)]
    pub book: BookSummaryDto,
    pub archived_at: String,
}

impl From<&BookshelfCardView> for ArchivedBookDto {
    fn from(view: &BookshelfCardView) -> Self {
        let archived_ts = view.archive_state.archived_at().unwrap_or(view.updated_at);
        Self {
            book: BookSummaryDto::from(view),
            archived_at: format_timestamp(archived_ts),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArchivedItemDto {
    Book(ArchivedBookDto),
    Group(ArchivedGroupDto),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct BookDetailDto {
    pub title: String,
    pub file_hash: String,
    pub group_id: Option<String>,
    pub metadata: BookMetadataOutput,
    pub tags: Vec<BookTagOutput>,
}

impl From<&BookDetailView> for BookDetailDto {
    fn from(view: &BookDetailView) -> Self {
        Self {
            title: view.card.title.clone(),
            file_hash: view.card.file_hash.to_hex(),
            group_id: view.card.group_id.map(|id| id.as_uuid().to_string()),
            metadata: BookMetadataOutput {
                book_id: view.card.id.as_uuid().to_string(),
                subtitle: view.card.subtitle.clone(),
                authors: view.card.authors.as_slice().to_vec(),
                publisher: view.publisher.clone(),
                published_date: view.published_date.clone(),
                language: view.language.clone(),
                description: view.description.clone(),
                identifier: view.identifier.clone(),
                book_type: view.card.book_type.as_str().to_owned(),
                file_size: view.card.file_size.as_u64(),
                created_at: format_timestamp(view.card.created_at),
                updated_at: format_timestamp(view.card.updated_at),
            },
            tags: view.tags.iter().map(BookTagOutput::from).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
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
    #[specta(type = BookTypeDto)]
    pub book_type: String,
    pub file_size: u64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct BookNavigationOutput {
    pub toc: Vec<TocNodeOutput>,
    pub linear_units: Vec<LinearUnitOutput>,
    pub total_weight: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct LinearUnitOutput {
    pub index: u32,
    pub is_linear: bool,
    pub weight: u64,
    pub cumulative_weight: u64,
    pub display_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EpubNavTargetDto {
    Start,
    Fragment { fragment: String },
    Cfi { cfi: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EpubPointTargetDto {
    Cfi { cfi: String },
    UnitOffset { offset: f32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct EpubRangeTargetDto {
    pub cfi: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct NormalizedRectDto {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct PdfPageRectsDto {
    pub page_index: u32,
    pub rects: Vec<NormalizedRectDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct PdfSelectionTargetDto {
    pub rects: Vec<NormalizedRectDto>,
    #[serde(default)]
    pub extra_pages: Vec<PdfPageRectsDto>,
}

pub type NavigationLocatorDto = BookAnchorDto<EpubNavTargetDto, PdfDestDto>;
pub type BookmarkLocatorDto = BookAnchorDto<EpubPointTargetDto, PdfDestDto>;
pub type HighlightLocatorDto = BookAnchorDto<EpubRangeTargetDto, PdfSelectionTargetDto>;

fn pdf_dest_parts(dest: &shiro_domain::PdfDestination) -> (u32, PdfDestDto) {
    match dest {
        shiro_domain::PdfDestination::PageOnly { page_index } => (*page_index, PdfDestDto::PageOnly),
        shiro_domain::PdfDestination::Xyz {
            page_index,
            left,
            top,
            zoom,
        } => (
            *page_index,
            PdfDestDto::Xyz {
                left: *left,
                top: *top,
                zoom: *zoom,
                normalized_top: None,
            },
        ),
        shiro_domain::PdfDestination::FitH { page_index, top } => (
            *page_index,
            PdfDestDto::FitH {
                top: *top,
                normalized_top: None,
            },
        ),
        shiro_domain::PdfDestination::FitPage { page_index } => (*page_index, PdfDestDto::FitPage),
    }
}

impl From<&shiro_domain::NormalizedRect> for NormalizedRectDto {
    fn from(rect: &shiro_domain::NormalizedRect) -> Self {
        Self {
            left: rect.x(),
            top: rect.y(),
            width: rect.width(),
            height: rect.height(),
        }
    }
}

impl From<&shiro_domain::NavigationLocator> for NavigationLocatorDto {
    fn from(locator: &shiro_domain::NavigationLocator) -> Self {
        match locator {
            shiro_domain::NavigationLocator::Epub {
                resource_path,
                fragment,
                target,
            } => {
                let nav_target = match target {
                    shiro_domain::EpubPointTarget::Cfi(cfi) => EpubNavTargetDto::Cfi {
                        cfi: cfi.as_str().to_owned(),
                    },
                    shiro_domain::EpubPointTarget::UnitOffset(_) => match fragment {
                        Some(frag) => EpubNavTargetDto::Fragment {
                            fragment: frag.as_str().to_owned(),
                        },
                        None => EpubNavTargetDto::Start,
                    },
                };
                Self::Epub {
                    spine_index: None,
                    href: resource_path.as_str().to_owned(),
                    target: nav_target,
                }
            }
            shiro_domain::NavigationLocator::Pdf { destination } => {
                let (page_index, target) = pdf_dest_parts(destination);
                Self::Pdf { page_index, target }
            }
        }
    }
}

impl From<&shiro_domain::BookmarkLocator> for BookmarkLocatorDto {
    fn from(locator: &shiro_domain::BookmarkLocator) -> Self {
        match locator {
            shiro_domain::BookmarkLocator::Epub {
                resource_path,
                fragment: _,
                target,
            } => Self::Epub {
                spine_index: None,
                href: resource_path.as_str().to_owned(),
                target: match target {
                    shiro_domain::EpubPointTarget::Cfi(cfi) => EpubPointTargetDto::Cfi {
                        cfi: cfi.as_str().to_owned(),
                    },
                    shiro_domain::EpubPointTarget::UnitOffset(offset) => {
                        EpubPointTargetDto::UnitOffset {
                            offset: offset.get(),
                        }
                    }
                },
            },
            shiro_domain::BookmarkLocator::Pdf { destination } => {
                let (page_index, target) = pdf_dest_parts(destination);
                Self::Pdf { page_index, target }
            }
        }
    }
}

impl From<&shiro_domain::HighlightLocator> for HighlightLocatorDto {
    fn from(locator: &shiro_domain::HighlightLocator) -> Self {
        match locator {
            shiro_domain::HighlightLocator::Epub {
                resource_path,
                range_cfi,
            } => Self::Epub {
                spine_index: None,
                href: resource_path.as_str().to_owned(),
                target: EpubRangeTargetDto {
                    cfi: range_cfi.as_str().to_owned(),
                },
            },
            shiro_domain::HighlightLocator::Pdf { selection } => {
                if let Some((first, rest)) = selection.pages.split_first() {
                    let extra_pages = rest
                        .iter()
                        .map(|page| PdfPageRectsDto {
                            page_index: page.page_index,
                            rects: page.rects.iter().map(NormalizedRectDto::from).collect(),
                        })
                        .collect();
                    Self::Pdf {
                        page_index: first.page_index,
                        target: PdfSelectionTargetDto {
                            rects: first.rects.iter().map(NormalizedRectDto::from).collect(),
                            extra_pages,
                        },
                    }
                } else {
                    Self::Pdf {
                        page_index: 0,
                        target: PdfSelectionTargetDto {
                            rects: Vec::new(),
                            extra_pages: Vec::new(),
                        },
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct BookmarkItemDto {
    pub id: String,
    pub book_id: String,
    pub locator: BookmarkLocatorDto,
    pub progression: Option<f64>,
    pub label: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<&BookmarkItemView> for BookmarkItemDto {
    fn from(view: &BookmarkItemView) -> Self {
        Self {
            id: view.id.as_uuid().to_string(),
            book_id: view.book_id.as_uuid().to_string(),
            locator: BookmarkLocatorDto::from(&view.locator),
            progression: view.progression.map(|p| p.get()),
            label: view.label.clone(),
            created_at: format_timestamp(view.created_at),
            updated_at: format_timestamp(view.updated_at),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum HighlightStyleDto {
    Highlight,
    Underline,
    WavyUnderline,
    Strikethrough,
}

impl From<HighlightStyle> for HighlightStyleDto {
    fn from(style: HighlightStyle) -> Self {
        match style {
            HighlightStyle::Highlight => Self::Highlight,
            HighlightStyle::Underline => Self::Underline,
            HighlightStyle::WavyUnderline => Self::WavyUnderline,
            HighlightStyle::Strikethrough => Self::Strikethrough,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct HighlightAppearanceDto {
    pub style: HighlightStyleDto,
    #[serde(default)]
    pub color: Option<String>,
}

impl From<&HighlightAppearance> for HighlightAppearanceDto {
    fn from(appearance: &HighlightAppearance) -> Self {
        match appearance {
            HighlightAppearance::Highlight { color } => Self {
                style: HighlightStyleDto::Highlight,
                color: Some(color.as_str().to_owned()),
            },
            HighlightAppearance::Underline { color } => Self {
                style: HighlightStyleDto::Underline,
                color: Some(color.as_str().to_owned()),
            },
            HighlightAppearance::WavyUnderline { color } => Self {
                style: HighlightStyleDto::WavyUnderline,
                color: Some(color.as_str().to_owned()),
            },
            HighlightAppearance::Strikethrough { color } => Self {
                style: HighlightStyleDto::Strikethrough,
                color: color.as_ref().map(|c| c.as_str().to_owned()),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct BookSpanItemDto {
    pub id: String,
    pub book_id: String,
    pub locator: HighlightLocatorDto,
    pub progression: Option<f64>,
    pub quote: String,
    pub appearance: HighlightAppearanceDto,
    pub created_at: String,
    pub updated_at: String,
}

impl From<&BookSpanItemView> for BookSpanItemDto {
    fn from(view: &BookSpanItemView) -> Self {
        Self {
            id: view.id.as_uuid().to_string(),
            book_id: view.book_id.as_uuid().to_string(),
            locator: HighlightLocatorDto::from(&view.locator),
            progression: view.progression.map(|p| p.get()),
            quote: view.quote.clone(),
            appearance: HighlightAppearanceDto::from(&view.appearance),
            created_at: format_timestamp(view.created_at),
            updated_at: format_timestamp(view.updated_at),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct GroupOutput {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<&GroupTreeNodeView> for GroupOutput {
    fn from(view: &GroupTreeNodeView) -> Self {
        Self {
            id: view.id.as_uuid().to_string(),
            name: view.name.clone(),
            parent_id: view.parent_id.map(|id| id.as_uuid().to_string()),
            created_at: format_timestamp(view.created_at),
            updated_at: format_timestamp(view.updated_at),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct GroupTreeNodeDto {
    #[serde(flatten)]
    pub group: GroupOutput,
    pub children: Vec<GroupTreeNodeDto>,
}

impl From<&GroupTreeNodeView> for GroupTreeNodeDto {
    fn from(view: &GroupTreeNodeView) -> Self {
        Self {
            group: GroupOutput::from(view),
            children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BookTagOutput {
    pub tag_id: String,
    pub value: Option<String>,
}

impl From<&BookTagBindingView> for BookTagOutput {
    fn from(view: &BookTagBindingView) -> Self {
        Self {
            tag_id: view.tag_id.as_uuid().to_string(),
            value: view.value.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct BookTagIndexEntryDto {
    pub book_id: String,
    pub tags: Vec<BookTagOutput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum BookEvictionReasonDto {
    EffectivelyArchived,
    Deleted,
    UnsentCompacted,
    CasRejected,
    CheckpointRemoved,
    WorkspaceSwitched,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[tauri_specta(event_name = "shiro://book-eviction")]
pub struct BookEvictionNoticeDto {
    pub book_ids: Vec<String>,
    pub reason: BookEvictionReasonDto,
}

impl From<&BookEvictionNotice> for BookEvictionNoticeDto {
    fn from(notice: &BookEvictionNotice) -> Self {
        let book_ids = std::iter::once(notice.book_ids.head())
            .chain(notice.book_ids.tail().iter())
            .map(|id| id.as_uuid().to_string())
            .collect();
        let reason = match notice.reason {
            BookEvictionReason::EffectivelyArchived => BookEvictionReasonDto::EffectivelyArchived,
            BookEvictionReason::Deleted => BookEvictionReasonDto::Deleted,
            BookEvictionReason::UnsentCompacted => BookEvictionReasonDto::UnsentCompacted,
            BookEvictionReason::CasRejected => BookEvictionReasonDto::CasRejected,
            BookEvictionReason::CheckpointRemoved => BookEvictionReasonDto::CheckpointRemoved,
            BookEvictionReason::WorkspaceSwitched => BookEvictionReasonDto::WorkspaceSwitched,
        };
        Self { book_ids, reason }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TagValueRuleDto {
    FlagOnly,
    FreeText,
    RegexConstrained { pattern: String },
}

impl From<&TagValueRule> for TagValueRuleDto {
    fn from(rule: &TagValueRule) -> Self {
        match rule {
            TagValueRule::FlagOnly => Self::FlagOnly,
            TagValueRule::FreeText => Self::FreeText,
            TagValueRule::RegexConstrained(compiled) => Self::RegexConstrained {
                pattern: compiled.pattern().to_owned(),
            },
        }
    }
}

impl TryFrom<&TagValueRuleDto> for TagValueRule {
    type Error = DomainError;

    fn try_from(dto: &TagValueRuleDto) -> Result<Self, Self::Error> {
        match dto {
            TagValueRuleDto::FlagOnly => Ok(Self::FlagOnly),
            TagValueRuleDto::FreeText => Ok(Self::FreeText),
            TagValueRuleDto::RegexConstrained { pattern } => {
                CompiledTagRegex::compile(pattern.clone()).map(Self::RegexConstrained)
            }
        }
    }
}

/// Client-facing tag definition carrying a closed [`TagValueRuleDto`] ADT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct TagDefinitionDto {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub color: String,
    pub value_rule: TagValueRuleDto,
    pub created_at: String,
    pub updated_at: String,
}

impl From<&TagTreeNodeView> for TagDefinitionDto {
    fn from(view: &TagTreeNodeView) -> Self {
        Self {
            id: view.id.as_uuid().to_string(),
            name: view.name.clone(),
            parent_id: view.parent_id.map(|id| id.as_uuid().to_string()),
            color: view.color.clone(),
            value_rule: TagValueRuleDto::from(&view.value_rule),
            created_at: format_timestamp(view.created_at),
            updated_at: format_timestamp(view.updated_at),
        }
    }
}

/// Client-facing tag tree node wrapping [`TagDefinitionDto`] and recursive children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct TagTreeNodeDto {
    #[serde(flatten)]
    pub tag: TagDefinitionDto,
    pub children: Vec<TagTreeNodeDto>,
}

impl From<&TagTreeNodeView> for TagTreeNodeDto {
    fn from(view: &TagTreeNodeView) -> Self {
        Self {
            tag: TagDefinitionDto::from(view),
            children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub struct DirtyBookMetadataPatchDto {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[specta(optional, type = Option<String>)]
    pub subtitle: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub authors: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[specta(optional, type = Option<String>)]
    pub publisher: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[specta(optional, type = Option<String>)]
    pub published_date: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[specta(optional, type = Option<String>)]
    pub language: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[specta(optional, type = Option<String>)]
    pub description: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    #[specta(optional, type = Option<String>)]
    pub identifier: Option<Option<String>>,
}

impl DirtyBookMetadataPatchDto {
    pub fn try_into_field_patches(&self) -> Result<Vec<BookMetadataFieldPatch>, DomainError> {
        let mut patches = Vec::new();
        if let Some(subtitle) = &self.subtitle {
            let parsed = subtitle
                .as_ref()
                .map(|raw| BookSubtitle::parse(raw.clone()))
                .transpose()?;
            patches.push(BookMetadataFieldPatch::Subtitle(parsed));
        }
        if let Some(authors) = &self.authors {
            let parsed = authors
                .iter()
                .map(|raw| BookAuthor::parse(raw.clone()))
                .collect::<Result<Vec<_>, _>>()?;
            patches.push(BookMetadataFieldPatch::Authors(parsed));
        }
        if let Some(publisher) = &self.publisher {
            let parsed = publisher
                .as_ref()
                .map(|raw| BookPublisher::parse(raw.clone()))
                .transpose()?;
            patches.push(BookMetadataFieldPatch::Publisher(parsed));
        }
        if let Some(published_date) = &self.published_date {
            let parsed = published_date
                .as_ref()
                .map(|raw| BookPublishedDate::parse(raw))
                .transpose()?;
            patches.push(BookMetadataFieldPatch::PublishedDate(parsed));
        }
        if let Some(language) = &self.language {
            let parsed = language
                .as_ref()
                .map(|raw| BookLanguage::parse(raw.clone()))
                .transpose()?;
            patches.push(BookMetadataFieldPatch::Language(parsed));
        }
        if let Some(description) = &self.description {
            let parsed = description
                .as_ref()
                .map(|raw| BookDescription::parse(raw.clone()))
                .transpose()?;
            patches.push(BookMetadataFieldPatch::Description(parsed));
        }
        if let Some(identifier) = &self.identifier {
            let parsed = identifier
                .as_ref()
                .map(|raw| BookIdentifier::parse(raw.clone()))
                .transpose()?;
            patches.push(BookMetadataFieldPatch::Identifier(parsed));
        }
        Ok(patches)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WorkspaceBindingDto {
    UnboundLocal,
    BoundRemote {
        server_id: String,
        user_id: String,
        server_url: String,
    },
}

impl WorkspaceBindingDto {
    pub fn from_workspace_state(state: &WorkspaceState, server_url: Option<String>) -> Self {
        match state {
            WorkspaceState::UnboundLocal { .. } => Self::UnboundLocal,
            WorkspaceState::BoundRemote {
                server_id,
                user_id,
                ..
            } => Self::BoundRemote {
                server_id: server_id.as_uuid().to_string(),
                user_id: user_id.as_uuid().to_string(),
                server_url: server_url.unwrap_or_default(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SyncConnectionStateDto {
    OfflineLocalOnly,
    Connecting,
    Authenticating,
    CatchingUp { target_seq: Option<u64> },
    LocalRebasing { target_seq: u64 },
    OnlineFullDuplex { active_reading: bool, clock_drift_paused: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "shiro://sync-state")]
pub struct SyncStatusDto {
    #[specta(type = SyncConnectionStateDto)]
    pub connection: SyncConnectionSnapshot,
}

impl From<SyncConnectionSnapshot> for SyncStatusDto {
    fn from(connection: SyncConnectionSnapshot) -> Self {
        Self { connection }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConflictInboxItemDto {
    pub command_id: String,
    pub error_code: u32,
    pub error_key: String,
    pub detected_at: String,
}

impl From<&ConflictInboxItemView> for ConflictInboxItemDto {
    fn from(view: &ConflictInboxItemView) -> Self {
        Self {
            command_id: view.command_id.as_uuid().to_string(),
            error_code: view.error_code.code(),
            error_key: view.error_code.key().to_owned(),
            detected_at: format_timestamp(view.detected_at),
        }
    }
}

impl From<ConflictInboxItemView> for ConflictInboxItemDto {
    fn from(view: ConflictInboxItemView) -> Self {
        Self::from(&view)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ClientPlatformDto {
    Windows,
    Linux,
    Macos,
    Android,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeviceProgressSummaryDto {
    pub device_id: String,
    pub device_model: String,
    pub device_alias: Option<String>,
    #[specta(type = ClientPlatformDto)]
    pub platform: ClientPlatform,
    pub updated_at: String,
    pub locator: NavigationLocatorDto,
    pub progression: f64,
}

impl From<&DeviceBookProgressDto> for DeviceProgressSummaryDto {
    fn from(progress: &DeviceBookProgressDto) -> Self {
        Self {
            device_id: progress.device_id.as_uuid().to_string(),
            device_model: progress.device_model.as_str().to_owned(),
            device_alias: progress.device_alias.as_ref().map(|a| a.as_str().to_owned()),
            platform: progress.platform,
            updated_at: format_timestamp(progress.updated_at),
            locator: NavigationLocatorDto::from(&progress.locator),
            progression: progress.progression.get(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CrossDeviceProgressPromptDto {
    pub book_id: String,
    pub newer_remote_devices: Vec<DeviceProgressSummaryDto>,
}

impl From<&CrossDeviceProgressPrompt> for CrossDeviceProgressPromptDto {
    fn from(prompt: &CrossDeviceProgressPrompt) -> Self {
        let newer_remote_devices = std::iter::once(prompt.newer_remote_devices.head())
            .chain(prompt.newer_remote_devices.tail().iter())
            .map(DeviceProgressSummaryDto::from)
            .collect();
        Self {
            book_id: prompt.book_id.as_uuid().to_string(),
            newer_remote_devices,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BookLatestPositionDto {
    pub book_id: String,
    pub updated_at: String,
    pub locator: NavigationLocatorDto,
    pub progression: f64,
}

impl From<&BookLatestPosition> for BookLatestPositionDto {
    fn from(pos: &BookLatestPosition) -> Self {
        Self {
            book_id: pos.book_id.as_uuid().to_string(),
            updated_at: format_timestamp(pos.updated_at),
            locator: NavigationLocatorDto::from(&pos.locator),
            progression: pos.progression.get(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ServerSystemInfoDto {
    pub server_id: String,
    pub protocol_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerDiscoveryDto {
    pub server_url: String,
    #[specta(type = ServerSystemInfoDto)]
    pub system_info: SystemInfoDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LoginInputDto {
    pub server_url: String,
    pub username: String,
    pub password: String,
    pub device_model: String,
    pub device_alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManualMergeBooksDto {
    pub command_id: String,
    pub source_book_id: String,
    pub target_book_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManualMergeGroupsDto {
    pub command_id: String,
    pub source_group_id: String,
    pub target_group_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManualMergeTagsDto {
    pub command_id: String,
    pub source_tag_id: String,
    pub target_tag_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReaderRenderModeDto {
    Paginated,
    ContinuousScroll,
    FixedPage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PageTurnDirectionDto {
    Forward,
    Backward,
    Jump,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationActionKindDto {
    AddBookmark,
    RemoveBookmark,
    AddSpan,
    RestyleSpan,
    RemoveSpan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LocationFixTriggerDto {
    SessionStart,
    SignificantDisplacement,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum TelemetryEpubPointTargetDto {
    Cfi(String),
    UnitOffset(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TelemetryPdfDestinationDto {
    PageOnly { page_index: u32 },
    Xyz { page_index: u32, left: Option<f32>, top: Option<f32>, zoom: Option<f32> },
    FitH { page_index: u32, top: Option<f32> },
    FitPage { page_index: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum TelemetryNavigationLocatorDto {
    Epub {
        resource_path: String,
        fragment: Option<String>,
        target: TelemetryEpubPointTargetDto,
    },
    Pdf {
        destination: TelemetryPdfDestinationDto,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "event", content = "detail", rename_all = "snake_case")]
pub enum TelemetryInteractionEventKindDto {
    SessionOpen,
    SessionClose,
    FocusGained,
    FocusLost,
    PageTurn { direction: PageTurnDirectionDto, page_delta: i32 },
    TextLookup,
    TextCopy,
    AnnotationAction { action: AnnotationActionKindDto },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "stream", content = "data", rename_all = "snake_case")]
pub enum TelemetryPayloadDto {
    ProgressSample {
        locator: TelemetryNavigationLocatorDto,
        chapter_index: Option<u32>,
        progression: f64,
        visible_start_offset: Option<u64>,
        visible_end_offset: Option<u64>,
        render_mode: ReaderRenderModeDto,
        is_closing_flush: bool,
    },
    InteractionEvent {
        kind: TelemetryInteractionEventKindDto,
    },
    SensorWindow {
        window_duration_ms: u32,
        accel_mean_mps2: [f32; 3],
        accel_variance_mps2: [f32; 3],
        step_cadence_spm: Option<f32>,
        gravity_tilt_deg: [f32; 2],
        ambient_lux: Option<f32>,
        screen_orientation_deg: u16,
        screen_brightness_norm: Option<f32>,
        battery_level_pct: Option<u8>,
        battery_charging: Option<bool>,
    },
    LocationFix {
        latitude_deg: f64,
        longitude_deg: f64,
        accuracy_m: f32,
        altitude_m: Option<f64>,
        trigger: LocationFixTriggerDto,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryEventInputDto {
    pub book_id: String,
    pub session_id: String,
    pub monotonic_ms: u64,
    #[specta(type = TelemetryPayloadDto)]
    pub payload: TelemetryPayload,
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
    fn tag_value_rule_dto_serializes_as_closed_tagged_adt() {
        let flag = TagValueRuleDto::FlagOnly;
        let free = TagValueRuleDto::FreeText;
        let regex = TagValueRuleDto::RegexConstrained {
            pattern: "^[A-Z]{3}$".to_owned(),
        };

        let flag_json = serde_json::to_value(&flag).unwrap();
        let free_json = serde_json::to_value(&free).unwrap();
        let regex_json = serde_json::to_value(&regex).unwrap();

        assert_eq!(flag_json, serde_json::json!({ "kind": "flag_only" }));
        assert_eq!(free_json, serde_json::json!({ "kind": "free_text" }));
        assert_eq!(
            regex_json,
            serde_json::json!({ "kind": "regex_constrained", "pattern": "^[A-Z]{3}$" })
        );

        assert_eq!(serde_json::from_value::<TagValueRuleDto>(flag_json).unwrap(), flag);
        assert_eq!(serde_json::from_value::<TagValueRuleDto>(free_json).unwrap(), free);
        assert_eq!(serde_json::from_value::<TagValueRuleDto>(regex_json).unwrap(), regex);
    }

    #[test]
    fn tag_tree_node_dto_flattens_fields_and_serializes_children() {
        let dto = TagTreeNodeDto {
            tag: TagDefinitionDto {
                id: "root".to_owned(),
                name: "Root".to_owned(),
                parent_id: None,
                color: "#112233".to_owned(),
                value_rule: TagValueRuleDto::RegexConstrained {
                    pattern: "^[0-9]{4}-[0-9]{2}-[0-9]{2}$".to_owned(),
                },
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                updated_at: "2026-01-01T00:00:00Z".to_owned(),
            },
            children: vec![TagTreeNodeDto {
                tag: TagDefinitionDto {
                    id: "child".to_owned(),
                    name: "Child".to_owned(),
                    parent_id: Some("root".to_owned()),
                    color: "#445566".to_owned(),
                    value_rule: TagValueRuleDto::FreeText,
                    created_at: "2026-01-01T00:00:00Z".to_owned(),
                    updated_at: "2026-01-01T00:00:00Z".to_owned(),
                },
                children: vec![],
            }],
        };

        let value = serde_json::to_value(&dto).unwrap();
        assert_eq!(value["id"], "root");
        assert_eq!(value["value_rule"]["kind"], "regex_constrained");
        assert_eq!(value["value_rule"]["pattern"], "^[0-9]{4}-[0-9]{2}-[0-9]{2}$");
        assert!(value.get("allows_value").is_none());
        assert!(value.get("value_type").is_none());
        assert!(value.get("value_regex").is_none());
        assert_eq!(value["children"][0]["id"], "child");
        assert_eq!(value["children"][0]["parent_id"], "root");
        assert_eq!(value["children"][0]["value_rule"]["kind"], "free_text");
    }

    #[test]
    fn book_eviction_notice_dto_converts_without_non_empty_vec_iter_and_roundtrips_json() {
        let id1 = uuid::Uuid::now_v7();
        let id2 = uuid::Uuid::now_v7();
        let notice = BookEvictionNotice {
            book_ids: shiro_domain::NonEmptyVec::new(
                shiro_domain::BookId::from_uuid(id1),
                vec![shiro_domain::BookId::from_uuid(id2)],
            ),
            reason: BookEvictionReason::EffectivelyArchived,
        };
        let dto = BookEvictionNoticeDto::from(&notice);
        assert_eq!(dto.book_ids, vec![id1.to_string(), id2.to_string()]);
        assert_eq!(dto.reason, BookEvictionReasonDto::EffectivelyArchived);

        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["reason"], "effectively_archived");
        let parsed: BookEvictionNoticeDto = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, dto);
    }

    #[test]
    fn dirty_book_metadata_patch_dto_distinguishes_absent_null_and_value_in_json() {
        let patch = DirtyBookMetadataPatchDto {
            subtitle: Some(None),
            authors: Some(vec!["Alice".to_owned()]),
            publisher: Some(Some("Shiro Press".to_owned())),
            ..DirtyBookMetadataPatchDto::default()
        };
        let json = serde_json::to_value(&patch).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "subtitle": null,
                "authors": ["Alice"],
                "publisher": "Shiro Press"
            })
        );
        let parsed: DirtyBookMetadataPatchDto = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, patch);
        assert_eq!(parsed.language, None);
    }

    #[test]
    fn domain_conversions_validate_tag_rule_and_metadata_patch() {
        let rule_dto = TagValueRuleDto::RegexConstrained {
            pattern: "^[0-9]+$".to_owned(),
        };
        let rule = TagValueRule::try_from(&rule_dto).unwrap();
        assert_eq!(TagValueRuleDto::from(&rule), rule_dto);

        let invalid_rule = TagValueRuleDto::RegexConstrained {
            pattern: "[unclosed".to_owned(),
        };
        assert!(TagValueRule::try_from(&invalid_rule).is_err());

        let patch = DirtyBookMetadataPatchDto {
            subtitle: Some(Some("Sub".to_owned())),
            ..DirtyBookMetadataPatchDto::default()
        };
        let patches = patch.try_into_field_patches().unwrap();
        assert_eq!(patches.len(), 1);
        assert!(matches!(
            patches.first(),
            Some(BookMetadataFieldPatch::Subtitle(Some(sub))) if sub.as_str() == "Sub"
        ));
    }

    #[test]
    fn telemetry_event_input_dto_accepts_frontend_progress_sample_and_rejects_float_visible_offset() {
        let unit_offset_payload = serde_json::json!({
            "bookId": "01950000-0000-7000-8000-000000000001",
            "sessionId": "01950000-0000-7000-8000-000000000002",
            "monotonicMs": 1200,
            "payload": {
                "stream": "progress_sample",
                "data": {
                    "locator": {
                        "format": "epub",
                        "resource_path": "OEBPS/ch1.xhtml",
                        "fragment": null,
                        "target": { "kind": "unit_offset", "value": 0.37142857 }
                    },
                    "chapter_index": 0,
                    "progression": 0.63,
                    "visible_start_offset": null,
                    "visible_end_offset": null,
                    "render_mode": "paginated",
                    "is_closing_flush": false
                }
            }
        });
        assert!(serde_json::from_value::<TelemetryEventInputDto>(unit_offset_payload).is_ok());

        let cfi_payload = serde_json::json!({
            "bookId": "01950000-0000-7000-8000-000000000001",
            "sessionId": "01950000-0000-7000-8000-000000000002",
            "monotonicMs": 1300,
            "payload": {
                "stream": "progress_sample",
                "data": {
                    "locator": {
                        "format": "epub",
                        "resource_path": "OEBPS/ch4.xhtml",
                        "fragment": null,
                        "target": { "kind": "cfi", "value": "epubcfi(/6/4!/4/2/1:0)" }
                    },
                    "chapter_index": 3,
                    "progression": 0.63,
                    "visible_start_offset": null,
                    "visible_end_offset": null,
                    "render_mode": "paginated",
                    "is_closing_flush": true
                }
            }
        });
        assert!(serde_json::from_value::<TelemetryEventInputDto>(cfi_payload).is_ok());

        let jump_event_payload = serde_json::json!({
            "bookId": "01950000-0000-7000-8000-000000000001",
            "sessionId": "01950000-0000-7000-8000-000000000002",
            "monotonicMs": 1400,
            "payload": {
                "stream": "interaction_event",
                "data": {
                    "kind": {
                        "event": "page_turn",
                        "detail": { "direction": "jump", "page_delta": 47 }
                    }
                }
            }
        });
        assert!(serde_json::from_value::<TelemetryEventInputDto>(jump_event_payload).is_ok());

        let invalid_float_visible_offset = serde_json::json!({
            "bookId": "01950000-0000-7000-8000-000000000001",
            "sessionId": "01950000-0000-7000-8000-000000000002",
            "monotonicMs": 1500,
            "payload": {
                "stream": "progress_sample",
                "data": {
                    "locator": {
                        "format": "epub",
                        "resource_path": "OEBPS/ch1.xhtml",
                        "fragment": null,
                        "target": { "kind": "unit_offset", "value": 0.25 }
                    },
                    "chapter_index": 0,
                    "progression": 0.25,
                    "visible_start_offset": 0.25,
                    "visible_end_offset": null,
                    "render_mode": "paginated",
                    "is_closing_flush": false
                }
            }
        });
        assert!(serde_json::from_value::<TelemetryEventInputDto>(invalid_float_visible_offset).is_err());
    }

    #[test]
    fn mirror_dtos_roundtrip_exact_wire_shapes_for_cross_crate_types() {
        use shiro_domain::{
            BookType, EpubFragment, EpubPointCfi, EpubPointTarget, EpubResourcePath,
            NavigationLocator, PdfDestination, ReadingUnitOffset, ServerId,
        };
        use shiro_protocol::{
            AnnotationActionKind, InteractionEventKind, LocationFixTrigger, PageTurnDirection,
            ProtocolVersion, ReaderRenderMode, ServerSeq,
        };

        for (domain_type, dto_type) in [
            (BookType::Epub, BookTypeDto::Epub),
            (BookType::Pdf, BookTypeDto::Pdf),
        ] {
            assert_eq!(
                serde_json::to_value(dto_type).unwrap(),
                serde_json::json!(domain_type.as_str())
            );
        }

        let sync_variants = [
            SyncConnectionSnapshot::OfflineLocalOnly,
            SyncConnectionSnapshot::Connecting,
            SyncConnectionSnapshot::Authenticating,
            SyncConnectionSnapshot::CatchingUp { target_seq: None },
            SyncConnectionSnapshot::CatchingUp {
                target_seq: Some(ServerSeq::new(42)),
            },
            SyncConnectionSnapshot::LocalRebasing {
                target_seq: ServerSeq::new(9),
            },
            SyncConnectionSnapshot::OnlineFullDuplex {
                active_reading: true,
                clock_drift_paused: false,
            },
        ];
        for variant in sync_variants {
            let wire = serde_json::to_value(&variant).unwrap();
            let mirror: SyncConnectionStateDto = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(&mirror).unwrap(), wire);
            let roundtrip: SyncConnectionSnapshot =
                serde_json::from_value(serde_json::to_value(&mirror).unwrap()).unwrap();
            assert_eq!(roundtrip, variant);
        }

        let sys_info = SystemInfoDto {
            server_id: ServerId::from_uuid(uuid::Uuid::now_v7()),
            protocol_version: ProtocolVersion::CURRENT,
        };
        let sys_wire = serde_json::to_value(sys_info).unwrap();
        let sys_mirror: ServerSystemInfoDto = serde_json::from_value(sys_wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&sys_mirror).unwrap(), sys_wire);
        let sys_roundtrip: SystemInfoDto =
            serde_json::from_value(serde_json::to_value(&sys_mirror).unwrap()).unwrap();
        assert_eq!(sys_roundtrip, sys_info);

        for platform in [
            ClientPlatform::Windows,
            ClientPlatform::Linux,
            ClientPlatform::Macos,
            ClientPlatform::Android,
        ] {
            let wire = serde_json::to_value(platform).unwrap();
            let mirror: ClientPlatformDto = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(mirror).unwrap(), wire);
            let roundtrip: ClientPlatform =
                serde_json::from_value(serde_json::to_value(mirror).unwrap()).unwrap();
            assert_eq!(roundtrip, platform);
        }

        let telemetry_variants = vec![
            TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Epub {
                    resource_path: EpubResourcePath::parse("OEBPS/ch1.xhtml".to_owned()).unwrap(),
                    fragment: Some(EpubFragment::parse("sec-1".to_owned()).unwrap()),
                    target: EpubPointTarget::Cfi(
                        EpubPointCfi::parse("epubcfi(/6/2!/4/2/1:0)".to_owned()).unwrap(),
                    ),
                },
                chapter_index: Some(0),
                progression: shiro_domain::BookProgression::try_new(0.25).unwrap(),
                visible_start_offset: Some(10),
                visible_end_offset: None,
                render_mode: ReaderRenderMode::Paginated,
                is_closing_flush: false,
            },
            TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Epub {
                    resource_path: EpubResourcePath::parse("OEBPS/ch2.xhtml".to_owned()).unwrap(),
                    fragment: None,
                    target: EpubPointTarget::UnitOffset(ReadingUnitOffset::try_new(0.5).unwrap()),
                },
                chapter_index: None,
                progression: shiro_domain::BookProgression::try_new(0.75).unwrap(),
                visible_start_offset: None,
                visible_end_offset: Some(99),
                render_mode: ReaderRenderMode::ContinuousScroll,
                is_closing_flush: true,
            },
            TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Pdf {
                    destination: PdfDestination::Xyz {
                        page_index: 3,
                        left: Some(10.0),
                        top: Some(20.0),
                        zoom: Some(1.5),
                    },
                },
                chapter_index: None,
                progression: shiro_domain::BookProgression::try_new(0.1).unwrap(),
                visible_start_offset: None,
                visible_end_offset: None,
                render_mode: ReaderRenderMode::FixedPage,
                is_closing_flush: false,
            },
            TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Pdf {
                    destination: PdfDestination::PageOnly { page_index: 1 },
                },
                chapter_index: None,
                progression: shiro_domain::BookProgression::try_new(0.0).unwrap(),
                visible_start_offset: None,
                visible_end_offset: None,
                render_mode: ReaderRenderMode::FixedPage,
                is_closing_flush: false,
            },
            TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Pdf {
                    destination: PdfDestination::FitH {
                        page_index: 2,
                        top: None,
                    },
                },
                chapter_index: None,
                progression: shiro_domain::BookProgression::try_new(0.5).unwrap(),
                visible_start_offset: None,
                visible_end_offset: None,
                render_mode: ReaderRenderMode::FixedPage,
                is_closing_flush: false,
            },
            TelemetryPayload::ProgressSample {
                locator: NavigationLocator::Pdf {
                    destination: PdfDestination::FitPage { page_index: 4 },
                },
                chapter_index: None,
                progression: shiro_domain::BookProgression::try_new(1.0).unwrap(),
                visible_start_offset: None,
                visible_end_offset: None,
                render_mode: ReaderRenderMode::FixedPage,
                is_closing_flush: false,
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::SessionOpen,
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::SessionClose,
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::FocusGained,
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::FocusLost,
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::PageTurn {
                    direction: PageTurnDirection::Forward,
                    page_delta: 1,
                },
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::PageTurn {
                    direction: PageTurnDirection::Backward,
                    page_delta: -2,
                },
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::PageTurn {
                    direction: PageTurnDirection::Jump,
                    page_delta: 15,
                },
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::TextLookup,
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::TextCopy,
            },
            TelemetryPayload::InteractionEvent {
                kind: InteractionEventKind::AnnotationAction {
                    action: AnnotationActionKind::AddSpan,
                },
            },
            TelemetryPayload::SensorWindow {
                window_duration_ms: 5000,
                accel_mean_mps2: [0.1, 0.2, 9.8],
                accel_variance_mps2: [0.01, 0.02, 0.03],
                step_cadence_spm: Some(110.5),
                gravity_tilt_deg: [12.0, -4.0],
                ambient_lux: Some(250.0),
                screen_orientation_deg: 90,
                screen_brightness_norm: Some(0.6),
                battery_level_pct: Some(85),
                battery_charging: Some(false),
            },
            TelemetryPayload::LocationFix {
                latitude_deg: 35.6762,
                longitude_deg: 139.6503,
                accuracy_m: 12.5,
                altitude_m: Some(40.0),
                trigger: LocationFixTrigger::SignificantDisplacement,
            },
        ];
        for payload in telemetry_variants {
            let wire = serde_json::to_value(&payload).unwrap();
            let mirror: TelemetryPayloadDto = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(&mirror).unwrap(), wire);
            let roundtrip: TelemetryPayload =
                serde_json::from_value(serde_json::to_value(&mirror).unwrap()).unwrap();
            assert_eq!(roundtrip, payload);
        }
    }
}
