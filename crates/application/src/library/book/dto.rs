use blake3::Hash;
use serde::{Deserialize, Serialize};
use shiro_domain::library::{
    book::{
        entity::{Book, BookMetadata, Bookmark},
        errors::BookDomainError,
        locator::{
            BookAnchor, EpubFragment, EpubNavTarget, EpubPointCfi, EpubPointTarget, EpubRangeCfi,
            EpubResourcePath, NormalizedRect, PdfDestination, PdfPageRects, PdfSelectionTarget,
            ReadingUnitOffset, ValidateEpubTarget, ValidatePdfTarget,
        },
        navigation::{BookNavigation, ReadingUnit, TocEntry},
        value_objects::BookType,
    },
    span::{
        entity::BookSpan,
        errors::BookSpanDomainError,
        value_objects::{HighlightAppearance, HighlightColor, HighlightStyle},
    },
};

use crate::library::ports::{BookFileInformation, BookFileMetadata};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBookOutput {
    pub id: String,
    pub title: String,
    pub hash: String,
    #[serde(rename = "type")]
    pub file_type: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetBookOutput {
    pub id: String,
    pub title: String,
    pub hash: String,
    #[serde(rename = "type")]
    pub file_type: String,
    pub created_at: String,
    pub updated_at: String,
}

impl From<CreateBookOutput> for GetBookOutput {
    fn from(value: CreateBookOutput) -> Self {
        Self {
            id: value.id,
            title: value.title,
            hash: value.hash,
            file_type: value.file_type,
            created_at: value.created_at,
            updated_at: value.updated_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedBookOutput {
    #[serde(flatten)]
    pub book: GetBookOutput,
    pub deleted_at: String,
}

impl From<(Book, BookType)> for CreateBookOutput {
    fn from((book, file_type): (Book, BookType)) -> Self {
        let book = book.into_inner();
        Self {
            id: book.id.to_string(),
            title: book.title.into_inner(),
            hash: book.hash.as_hash().to_hex().to_string(),
            file_type: file_type.to_string(),
            created_at: book.created_at.to_string(),
            updated_at: book.updated_at.to_string(),
        }
    }
}

impl From<(Book, BookType)> for GetBookOutput {
    fn from((book, file_type): (Book, BookType)) -> Self {
        let book = book.into_inner();
        Self {
            id: book.id.to_string(),
            title: book.title.into_inner(),
            hash: book.hash.as_hash().to_hex().to_string(),
            file_type: file_type.to_string(),
            created_at: book.created_at.to_string(),
            updated_at: book.updated_at.to_string(),
        }
    }
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BookFileDescriptor {
    pub hash: Hash,
    pub file_type: BookType,
    pub size: u64,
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
    #[serde(rename = "type")]
    pub file_type: String,
    pub size: u64,
    pub page_count: Option<u32>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<(Book, BookMetadata, BookFileInformation, BookFileMetadata)> for BookMetadataOutput {
    fn from(
        (book, metadata, file_info, file_metadata): (
            Book,
            BookMetadata,
            BookFileInformation,
            BookFileMetadata,
        ),
    ) -> Self {
        let updated_at = if book.updated_at() > metadata.updated_at() {
            book.updated_at()
        } else {
            metadata.updated_at()
        };
        let created_at = book.created_at();
        let metadata = metadata.into_inner();
        Self {
            book_id: book.id().to_string(),
            subtitle: metadata.subtitle.map(Into::into),
            authors: metadata.authors.into_iter().map(Into::into).collect(),
            publisher: metadata.publisher.map(Into::into),
            published_date: metadata.published_date.map(|date| date.to_string()),
            language: metadata.language.map(Into::into),
            description: metadata.description.map(Into::into),
            identifier: metadata.identifier.map(Into::into),
            file_type: file_info.book_type.to_string(),
            size: file_info.file_size,
            page_count: file_metadata.page_count,
            created_at: created_at.to_string(),
            updated_at: updated_at.to_string(),
        }
    }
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

pub trait IntoDomainTarget {
    type Domain;

    fn try_into_domain(self) -> Result<Self::Domain, BookDomainError>;
}

impl IntoDomainTarget for EpubNavTargetDto {
    type Domain = EpubNavTarget;

    fn try_into_domain(self) -> Result<Self::Domain, BookDomainError> {
        match self {
            Self::Start => Ok(EpubNavTarget::Start),
            Self::Fragment { fragment } => Ok(EpubNavTarget::Fragment(EpubFragment::parse(fragment)?)),
            Self::Cfi { cfi } => Ok(EpubNavTarget::Cfi(EpubPointCfi::parse(cfi)?)),
        }
    }
}

impl IntoDomainTarget for EpubPointTargetDto {
    type Domain = EpubPointTarget;

    fn try_into_domain(self) -> Result<Self::Domain, BookDomainError> {
        match self {
            Self::Cfi { cfi } => Ok(EpubPointTarget::Cfi(EpubPointCfi::parse(cfi)?)),
            Self::UnitOffset { offset } => Ok(EpubPointTarget::UnitOffset(ReadingUnitOffset::new(offset)?)),
        }
    }
}

impl IntoDomainTarget for EpubRangeTargetDto {
    type Domain = EpubRangeCfi;

    fn try_into_domain(self) -> Result<Self::Domain, BookDomainError> {
        EpubRangeCfi::parse(self.cfi)
    }
}

impl IntoDomainTarget for PdfDestDto {
    type Domain = PdfDestination;

    fn try_into_domain(self) -> Result<Self::Domain, BookDomainError> {
        match self {
            Self::PageOnly => Ok(PdfDestination::PageOnly),
            Self::Xyz {
                left,
                top,
                zoom,
                normalized_top,
            } => PdfDestination::xyz(
                left,
                top,
                zoom,
                normalized_top.map(ReadingUnitOffset::new).transpose()?,
            ),
            Self::FitH {
                top,
                normalized_top,
            } => PdfDestination::fit_h(
                top,
                normalized_top.map(ReadingUnitOffset::new).transpose()?,
            ),
            Self::FitPage => Ok(PdfDestination::FitPage),
        }
    }
}

impl IntoDomainTarget for NormalizedRectDto {
    type Domain = NormalizedRect;

    fn try_into_domain(self) -> Result<Self::Domain, BookDomainError> {
        NormalizedRect::new(self.left, self.top, self.width, self.height)
    }
}

impl IntoDomainTarget for PdfPageRectsDto {
    type Domain = PdfPageRects;

    fn try_into_domain(self) -> Result<Self::Domain, BookDomainError> {
        let rects = self
            .rects
            .into_iter()
            .map(IntoDomainTarget::try_into_domain)
            .collect::<Result<Vec<_>, _>>()?;
        PdfPageRects::new(self.page_index, rects)
    }
}

impl IntoDomainTarget for PdfSelectionTargetDto {
    type Domain = PdfSelectionTarget;

    fn try_into_domain(self) -> Result<Self::Domain, BookDomainError> {
        let rects = self
            .rects
            .into_iter()
            .map(IntoDomainTarget::try_into_domain)
            .collect::<Result<Vec<_>, _>>()?;
        let extra_pages = self
            .extra_pages
            .into_iter()
            .map(IntoDomainTarget::try_into_domain)
            .collect::<Result<Vec<_>, _>>()?;
        PdfSelectionTarget::new(rects, extra_pages)
    }
}

impl<EDto, PDto> BookAnchorDto<EDto, PDto>
where
    EDto: IntoDomainTarget,
    PDto: IntoDomainTarget,
    EDto::Domain: ValidateEpubTarget,
    PDto::Domain: ValidatePdfTarget,
{
    pub fn try_into_domain(self) -> Result<BookAnchor<EDto::Domain, PDto::Domain>, BookDomainError> {
        match self {
            Self::Epub {
                spine_index,
                href,
                target,
            } => BookAnchor::epub(
                spine_index,
                EpubResourcePath::normalize(href)?,
                target.try_into_domain()?,
            ),
            Self::Pdf { page_index, target } => {
                BookAnchor::pdf(page_index, target.try_into_domain()?)
            }
        }
    }
}

impl From<&EpubNavTarget> for EpubNavTargetDto {
    fn from(target: &EpubNavTarget) -> Self {
        match target {
            EpubNavTarget::Start => Self::Start,
            EpubNavTarget::Fragment(fragment) => Self::Fragment {
                fragment: fragment.as_str().to_owned(),
            },
            EpubNavTarget::Cfi(cfi) => Self::Cfi {
                cfi: cfi.as_str().to_owned(),
            },
        }
    }
}

impl From<EpubNavTarget> for EpubNavTargetDto {
    fn from(target: EpubNavTarget) -> Self {
        match target {
            EpubNavTarget::Start => Self::Start,
            EpubNavTarget::Fragment(fragment) => Self::Fragment {
                fragment: fragment.into_inner(),
            },
            EpubNavTarget::Cfi(cfi) => Self::Cfi {
                cfi: cfi.into_inner(),
            },
        }
    }
}

impl From<&EpubPointTarget> for EpubPointTargetDto {
    fn from(target: &EpubPointTarget) -> Self {
        match target {
            EpubPointTarget::Cfi(cfi) => Self::Cfi {
                cfi: cfi.as_str().to_owned(),
            },
            EpubPointTarget::UnitOffset(offset) => Self::UnitOffset {
                offset: offset.value(),
            },
        }
    }
}

impl From<EpubPointTarget> for EpubPointTargetDto {
    fn from(target: EpubPointTarget) -> Self {
        match target {
            EpubPointTarget::Cfi(cfi) => Self::Cfi {
                cfi: cfi.into_inner(),
            },
            EpubPointTarget::UnitOffset(offset) => Self::UnitOffset {
                offset: offset.value(),
            },
        }
    }
}

impl From<&EpubRangeCfi> for EpubRangeTargetDto {
    fn from(cfi: &EpubRangeCfi) -> Self {
        Self {
            cfi: cfi.as_str().to_owned(),
        }
    }
}

impl From<EpubRangeCfi> for EpubRangeTargetDto {
    fn from(cfi: EpubRangeCfi) -> Self {
        Self {
            cfi: cfi.into_inner(),
        }
    }
}

impl From<&PdfDestination> for PdfDestDto {
    fn from(dest: &PdfDestination) -> Self {
        match *dest {
            PdfDestination::PageOnly => Self::PageOnly,
            PdfDestination::Xyz {
                left,
                top,
                zoom,
                normalized_top,
            } => Self::Xyz {
                left,
                top,
                zoom,
                normalized_top: normalized_top.map(ReadingUnitOffset::value),
            },
            PdfDestination::FitH {
                top,
                normalized_top,
            } => Self::FitH {
                top,
                normalized_top: normalized_top.map(ReadingUnitOffset::value),
            },
            PdfDestination::FitPage => Self::FitPage,
        }
    }
}

impl From<PdfDestination> for PdfDestDto {
    fn from(dest: PdfDestination) -> Self {
        Self::from(&dest)
    }
}

impl From<&NormalizedRect> for NormalizedRectDto {
    fn from(rect: &NormalizedRect) -> Self {
        Self {
            left: rect.left(),
            top: rect.top(),
            width: rect.width(),
            height: rect.height(),
        }
    }
}

impl From<NormalizedRect> for NormalizedRectDto {
    fn from(rect: NormalizedRect) -> Self {
        Self::from(&rect)
    }
}

impl From<&PdfPageRects> for PdfPageRectsDto {
    fn from(page: &PdfPageRects) -> Self {
        Self {
            page_index: page.page_index(),
            rects: page.rects().iter().map(Into::into).collect(),
        }
    }
}

impl From<PdfPageRects> for PdfPageRectsDto {
    fn from(page: PdfPageRects) -> Self {
        let (page_index, rects) = page.into_inner();
        Self {
            page_index,
            rects: rects.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<&PdfSelectionTarget> for PdfSelectionTargetDto {
    fn from(selection: &PdfSelectionTarget) -> Self {
        Self {
            rects: selection.rects().iter().map(Into::into).collect(),
            extra_pages: selection.extra_pages().iter().map(Into::into).collect(),
        }
    }
}

impl From<PdfSelectionTarget> for PdfSelectionTargetDto {
    fn from(selection: PdfSelectionTarget) -> Self {
        let (rects, extra_pages) = selection.into_inner();
        Self {
            rects: rects.into_iter().map(Into::into).collect(),
            extra_pages: extra_pages.into_iter().map(Into::into).collect(),
        }
    }
}

impl<'a, E, P, EDto, PDto> From<&'a BookAnchor<E, P>> for BookAnchorDto<EDto, PDto>
where
    EDto: From<&'a E>,
    PDto: From<&'a P>,
{
    fn from(anchor: &'a BookAnchor<E, P>) -> Self {
        match anchor {
            BookAnchor::Epub(epub) => Self::Epub {
                spine_index: epub.spine_index,
                href: epub.href.as_str().to_owned(),
                target: (&epub.target).into(),
            },
            BookAnchor::Pdf(pdf) => Self::Pdf {
                page_index: pdf.page_index,
                target: (&pdf.target).into(),
            },
        }
    }
}

impl<E, P, EDto, PDto> From<BookAnchor<E, P>> for BookAnchorDto<EDto, PDto>
where
    EDto: From<E>,
    PDto: From<P>,
{
    fn from(anchor: BookAnchor<E, P>) -> Self {
        match anchor {
            BookAnchor::Epub(epub) => Self::Epub {
                spine_index: epub.spine_index,
                href: epub.href.into_inner(),
                target: epub.target.into(),
            },
            BookAnchor::Pdf(pdf) => Self::Pdf {
                page_index: pdf.page_index,
                target: pdf.target.into(),
            },
        }
    }
}

impl From<ReadingUnit> for LinearUnitOutput {
    fn from(unit: ReadingUnit) -> Self {
        let unit = unit.into_inner();
        Self {
            index: unit.index,
            is_linear: unit.is_linear,
            weight: unit.weight,
            cumulative_weight: unit.cumulative_weight,
            display_label: unit.display_label,
        }
    }
}

impl From<TocEntry> for TocNodeOutput {
    fn from(node: TocEntry) -> Self {
        let node = node.into_inner();
        Self {
            parent: node.parent,
            depth: node.depth,
            subtree_end: node.subtree_end,
            title: node.title,
            locator: node.locator.map(Into::into),
            unit_index: node.unit_index,
            unit_offset: node.unit_offset.value(),
            start_progression: node.start_progression.map(|p| p.value()),
            flags: node.flags.bits(),
        }
    }
}

impl From<BookNavigation> for BookNavigationOutput {
    fn from(nav: BookNavigation) -> Self {
        let nav = nav.into_inner();
        Self {
            toc: nav.toc.into_iter().map(Into::into).collect(),
            linear_units: nav.reading_units.into_iter().map(Into::into).collect(),
            total_weight: nav.total_weight,
        }
    }
}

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

impl From<Bookmark> for BookmarkOutput {
    fn from(bookmark: Bookmark) -> Self {
        let inner = bookmark.into_inner();
        Self {
            id: inner.id.to_string(),
            book_id: inner.book_id.to_string(),
            locator: inner.locator.into(),
            progression: inner.progression.map(|p| p.value()),
            label: inner.label.map(|l| l.into_inner()),
            created_at: inner.created_at.to_string(),
            updated_at: inner.updated_at.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

impl From<HighlightStyleDto> for HighlightStyle {
    fn from(style: HighlightStyleDto) -> Self {
        match style {
            HighlightStyleDto::Highlight => Self::Highlight,
            HighlightStyleDto::Underline => Self::Underline,
            HighlightStyleDto::WavyUnderline => Self::WavyUnderline,
            HighlightStyleDto::Strikethrough => Self::Strikethrough,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HighlightAppearanceDto {
    pub style: HighlightStyleDto,
    #[serde(default)]
    pub color: Option<String>,
}

impl HighlightAppearanceDto {
    pub fn try_into_domain(self) -> Result<HighlightAppearance, BookSpanDomainError> {
        let color = self.color.map(HighlightColor::parse).transpose()?;
        HighlightAppearance::from_parts(self.style.into(), color)
    }
}

impl From<HighlightAppearance> for HighlightAppearanceDto {
    fn from(appearance: HighlightAppearance) -> Self {
        let (style, color) = appearance.into_parts();
        Self {
            style: style.into(),
            color: color.map(HighlightColor::into_inner),
        }
    }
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

impl HighlightOutput {
    pub fn try_from_span(span: BookSpan) -> Option<Self> {
        let inner = span.into_inner();
        let appearance = inner.appearance?;
        Some(Self {
            id: inner.id.to_string(),
            book_id: inner.book_id.to_string(),
            locator: inner.locator.into(),
            progression: inner.progression.map(|p| p.value()),
            quote: inner.quote.into_inner(),
            appearance: appearance.into(),
            created_at: inner.created_at.to_string(),
            updated_at: inner.updated_at.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBookmarkRequest {
    pub locator: BookmarkLocatorDto,
    #[serde(default)]
    pub progression: Option<f64>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateHighlightRequest {
    pub locator: HighlightLocatorDto,
    #[serde(default)]
    pub progression: Option<f64>,
    pub quote: String,
    pub appearance: HighlightAppearanceDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeHighlightAppearanceRequest {
    pub style: HighlightStyleDto,
    #[serde(default)]
    pub color: Option<String>,
}

impl From<HighlightAppearanceDto> for ChangeHighlightAppearanceRequest {
    fn from(value: HighlightAppearanceDto) -> Self {
        Self {
            style: value.style,
            color: value.color,
        }
    }
}

impl From<ChangeHighlightAppearanceRequest> for HighlightAppearanceDto {
    fn from(value: ChangeHighlightAppearanceRequest) -> Self {
        Self {
            style: value.style,
            color: value.color,
        }
    }
}
