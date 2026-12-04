use uuid::Uuid;

use crate::domain::library::{
    book::{
        entity::{Book, BookMetadata, Bookmark},
        locator::{BookProgression, BookmarkLocator, HighlightLocator},
        value_objects::{
            BookAuthor, BookDescription, BookHash, BookId, BookIdentifier, BookLanguage,
            BookPublishedDate, BookPublisher, BookSubtitle, BookTitle, BookmarkId, BookmarkLabel,
        },
    },
    group::{
        entity::BookGroup,
        value_objects::{GroupId, GroupName},
    },
    span::{
        entity::BookSpan,
        value_objects::{
            BookSpanId, HighlightAppearance, HighlightColor, HighlightStyle, SpanQuote,
        },
    },
    tag::{
        entity::{BookTag, TagDefinition},
        value_objects::{TagColor, TagId, TagName, TagValueRule},
    },
};

#[cfg(feature = "identity")]
use crate::domain::identity::{
    session::{AuthAccessToken, AuthSession},
    user::{
        entity::User,
        value_objects::{UserId, UserName, UserPasswordHash},
    },
};

use super::scalars::{
    DbBookAuthors, DbBookSyncState, DbBookType, DbBookmarkLocator, DbFileSize, DbHighlightLocator,
    DbPageCount, DbTagValueRule, DbTimestamp,
};

#[derive(Debug, Clone, toasty::Model)]
#[table = "book_groups"]
pub struct BookGroupRecord {
    #[key]
    pub id: Uuid,
    pub name: String,
    #[index]
    pub parent_id: Option<Uuid>,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
    pub archived_at: Option<DbTimestamp>,
    #[index]
    pub archived_root_group_id: Option<Uuid>,
}

impl BookGroupRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .id(self.id)
            .name(self.name)
            .parent_id(self.parent_id)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
            .archived_at(self.archived_at)
            .archived_root_group_id(self.archived_root_group_id)
    }
}

#[derive(Debug, Clone, toasty::Model)]
#[table = "books"]
pub struct BookRecord {
    #[key]
    pub id: Uuid,
    pub title: String,
    pub file_hash: String,
    pub book_type: DbBookType,
    pub file_size: DbFileSize,
    pub sync_state: DbBookSyncState,
    #[index]
    pub group_id: Option<Uuid>,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
    pub archived_at: Option<DbTimestamp>,
    #[index]
    pub archived_root_group_id: Option<Uuid>,
}

impl BookRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .id(self.id)
            .title(self.title)
            .file_hash(self.file_hash)
            .book_type(self.book_type)
            .file_size(self.file_size)
            .sync_state(self.sync_state)
            .group_id(self.group_id)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
            .archived_at(self.archived_at)
            .archived_root_group_id(self.archived_root_group_id)
    }
}

#[derive(Debug, Clone, toasty::Model)]
#[table = "book_metadata"]
pub struct BookMetadataRecord {
    #[key]
    pub book_id: Uuid,
    pub subtitle: Option<String>,
    pub authors: DbBookAuthors,
    pub publisher: Option<String>,
    pub published_date: Option<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub identifier: Option<String>,
    pub page_count: Option<DbPageCount>,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
    pub archived_at: Option<DbTimestamp>,
}

impl BookMetadataRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .book_id(self.book_id)
            .subtitle(self.subtitle)
            .authors(self.authors)
            .publisher(self.publisher)
            .published_date(self.published_date)
            .language(self.language)
            .description(self.description)
            .identifier(self.identifier)
            .page_count(self.page_count)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
            .archived_at(self.archived_at)
    }
}

#[derive(Debug, Clone, toasty::Model)]
#[table = "tag_definitions"]
pub struct TagDefinitionRecord {
    #[key]
    pub id: Uuid,
    pub name: String,
    #[index]
    pub parent_id: Option<Uuid>,
    pub color: String,
    pub value_rule: DbTagValueRule,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
}

impl TagDefinitionRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .id(self.id)
            .name(self.name)
            .parent_id(self.parent_id)
            .color(self.color)
            .value_rule(self.value_rule)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
    }
}

#[derive(Debug, Clone, toasty::Model)]
#[table = "book_tags"]
pub struct BookTagRecord {
    #[key]
    pub tag_id: Uuid,
    #[key]
    pub book_id: Uuid,
    pub value: Option<String>,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
    pub archived_at: Option<DbTimestamp>,
}

impl BookTagRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .tag_id(self.tag_id)
            .book_id(self.book_id)
            .value(self.value)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
            .archived_at(self.archived_at)
    }
}

#[derive(Debug, Clone, toasty::Model)]
#[table = "book_bookmarks"]
#[index(book_id, section_key)]
#[unique(book_id, locator)]
pub struct BookBookmarkRecord {
    #[key]
    pub id: Uuid,
    pub book_id: Uuid,
    pub section_key: String,
    pub unit_index: Option<u32>,
    pub progression: Option<f64>,
    pub locator: DbBookmarkLocator,
    pub label: Option<String>,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
}

impl BookBookmarkRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .id(self.id)
            .book_id(self.book_id)
            .section_key(self.section_key)
            .unit_index(self.unit_index)
            .progression(self.progression)
            .locator(self.locator)
            .label(self.label)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
    }
}

#[derive(Debug, Clone, toasty::Model)]
#[table = "book_spans"]
#[index(book_id, section_key)]
pub struct BookSpanRecord {
    #[key]
    pub id: Uuid,
    pub book_id: Uuid,
    pub section_key: String,
    pub unit_index: Option<u32>,
    pub progression: Option<f64>,
    pub locator: DbHighlightLocator,
    pub quote: String,
    pub style: Option<String>,
    pub color: Option<String>,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
}

impl BookSpanRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .id(self.id)
            .book_id(self.book_id)
            .section_key(self.section_key)
            .unit_index(self.unit_index)
            .progression(self.progression)
            .locator(self.locator)
            .quote(self.quote)
            .style(self.style)
            .color(self.color)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
    }
}

#[derive(Debug, Clone, toasty::Model)]
#[table = "book_span_sections"]
#[key(span_id, section_key)]
#[index(book_id, section_key)]
pub struct BookSpanSectionRecord {
    pub span_id: Uuid,
    pub book_id: Uuid,
    pub section_key: String,
}

impl BookSpanSectionRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .span_id(self.span_id)
            .book_id(self.book_id)
            .section_key(self.section_key)
    }
}

#[cfg(feature = "identity")]
#[derive(Debug, Clone, toasty::Model)]
#[table = "users"]
pub struct UserRecord {
    #[key]
    pub id: Uuid,
    #[unique]
    pub name: String,
    pub password_hash: String,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
}

#[cfg(feature = "identity")]
impl UserRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .id(self.id)
            .name(self.name)
            .password_hash(self.password_hash)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
    }
}

#[cfg(feature = "identity")]
#[derive(Debug, Clone, toasty::Model)]
#[table = "auth_sessions"]
pub struct AuthSessionRecord {
    #[key]
    pub refresh_hash: String,
    #[index]
    pub user_id: Uuid,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
}

#[cfg(feature = "identity")]
impl AuthSessionRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .refresh_hash(self.refresh_hash)
            .user_id(self.user_id)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
    }
}

#[cfg(feature = "identity")]
#[derive(Debug, Clone, toasty::Model)]
#[table = "auth_access_tokens"]
pub struct AuthAccessTokenRecord {
    #[key]
    pub access_hash: String,
    #[index]
    pub refresh_hash: String,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
}

#[cfg(feature = "identity")]
impl AuthAccessTokenRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .access_hash(self.access_hash)
            .refresh_hash(self.refresh_hash)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
    }
}

pub(in crate::infrastructure) fn book_group_to_record(group: BookGroup) -> BookGroupRecord {
    let inner = group.into_inner();
    BookGroupRecord {
        id: inner.id.as_uuid(),
        name: inner.name.into_inner(),
        parent_id: inner.parent_id.map(|id| id.as_uuid()),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        archived_at: inner.archived_at.map(DbTimestamp),
        archived_root_group_id: inner.archived_root_group_id.map(|id| id.as_uuid()),
    }
}

pub(in crate::infrastructure) fn record_to_book_group(
    record: BookGroupRecord,
) -> anyhow::Result<BookGroup> {
    Ok(BookGroup::reconstruct(
        GroupId::from_uuid(record.id),
        GroupName::parse(record.name)?,
        record.parent_id.map(GroupId::from_uuid),
        record.created_at.0,
        record.updated_at.0,
        record.archived_at.map(|ts| ts.0),
        record.archived_root_group_id.map(GroupId::from_uuid),
    )?)
}

pub(in crate::infrastructure) fn book_to_record(book: Book) -> anyhow::Result<BookRecord> {
    let inner = book.into_inner();
    Ok(BookRecord {
        id: inner.id.as_uuid(),
        title: inner.title.into_inner(),
        file_hash: inner.hash.as_hash().to_hex().to_string(),
        book_type: DbBookType(inner.book_type),
        file_size: DbFileSize::try_new(inner.file_size)?,
        sync_state: DbBookSyncState(inner.sync_state),
        group_id: inner.group_id.map(|id| id.as_uuid()),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        archived_at: inner.archived_at.map(DbTimestamp),
        archived_root_group_id: inner.archived_root_group_id.map(|id| id.as_uuid()),
    })
}

pub(in crate::infrastructure) fn record_to_book(record: BookRecord) -> anyhow::Result<Book> {
    let title = BookTitle::parse(record.title)?;
    let file_hash = blake3::Hash::from_hex(&record.file_hash)
        .map_err(|_| anyhow::anyhow!("invalid persisted book file_hash"))?;
    Ok(Book::reconstruct(
        BookId::from_uuid(record.id),
        title,
        BookHash::new(file_hash),
        record.book_type.0,
        record.file_size.0,
        record.sync_state.0,
        record.group_id.map(GroupId::from_uuid),
        record.created_at.0,
        record.updated_at.0,
        record.archived_at.map(|ts| ts.0),
        record.archived_root_group_id.map(GroupId::from_uuid),
    ))
}

pub(in crate::infrastructure) fn metadata_to_record(metadata: BookMetadata) -> BookMetadataRecord {
    let inner = metadata.into_inner();
    BookMetadataRecord {
        book_id: inner.book_id.as_uuid(),
        subtitle: inner.subtitle.map(Into::into),
        authors: DbBookAuthors(inner.authors.into_iter().map(Into::into).collect()),
        publisher: inner.publisher.map(Into::into),
        published_date: inner.published_date.map(|date| date.to_string()),
        language: inner.language.map(Into::into),
        description: inner.description.map(Into::into),
        identifier: inner.identifier.map(Into::into),
        page_count: inner.page_count.map(DbPageCount),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        archived_at: inner.archived_at.map(DbTimestamp),
    }
}

pub(in crate::infrastructure) fn record_to_metadata(
    record: BookMetadataRecord,
) -> anyhow::Result<BookMetadata> {
    let authors = if record.authors.0.is_empty() {
        Vec::new()
    } else {
        BookAuthor::parse_list(record.authors.0)?
    };
    Ok(BookMetadata::reconstruct(
        BookId::from_uuid(record.book_id),
        record.subtitle.map(BookSubtitle::parse).transpose()?,
        authors,
        record.publisher.map(BookPublisher::parse).transpose()?,
        record
            .published_date
            .as_deref()
            .map(BookPublishedDate::parse)
            .transpose()?,
        record
            .language
            .as_deref()
            .map(BookLanguage::parse)
            .transpose()?,
        record.description.map(BookDescription::parse).transpose()?,
        record
            .identifier
            .as_deref()
            .map(BookIdentifier::parse)
            .transpose()?,
        record.page_count.map(|pc| pc.0),
        record.created_at.0,
        record.updated_at.0,
        record.archived_at.map(|ts| ts.0),
    ))
}

pub(in crate::infrastructure) fn tag_def_to_record(
    definition: TagDefinition,
) -> TagDefinitionRecord {
    let inner = definition.into_inner();
    let (allows_value, value_regex) = inner.value_rule.into_inner();
    TagDefinitionRecord {
        id: inner.id.as_uuid(),
        name: inner.name.into_inner(),
        parent_id: inner.parent_id.map(|id| id.as_uuid()),
        color: inner.color.into_inner(),
        value_rule: DbTagValueRule(allows_value, value_regex),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}

pub(in crate::infrastructure) fn record_to_tag_def(
    record: TagDefinitionRecord,
) -> anyhow::Result<TagDefinition> {
    Ok(TagDefinition::reconstruct(
        TagId::from_uuid(record.id),
        TagName::parse(record.name)?,
        record.parent_id.map(TagId::from_uuid),
        TagColor::parse(record.color)?,
        TagValueRule::new(record.value_rule.0, record.value_rule.1)?,
        record.created_at.0,
        record.updated_at.0,
    )?)
}

pub(in crate::infrastructure) fn book_tag_to_record(binding: BookTag) -> BookTagRecord {
    let inner = binding.into_inner();
    BookTagRecord {
        tag_id: inner.tag_id.as_uuid(),
        book_id: inner.book_id.as_uuid(),
        value: inner.value,
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        archived_at: inner.archived_at.map(DbTimestamp),
    }
}

pub(in crate::infrastructure) fn record_to_book_tag(record: BookTagRecord) -> BookTag {
    BookTag::reconstruct(
        TagId::from_uuid(record.tag_id),
        BookId::from_uuid(record.book_id),
        record.value,
        record.created_at.0,
        record.updated_at.0,
        record.archived_at.map(|ts| ts.0),
    )
}

pub(in crate::infrastructure) fn bookmark_to_record(bookmark: Bookmark) -> BookBookmarkRecord {
    let inner = bookmark.into_inner();
    let section_key = inner.locator.section_key().as_key_str().into_owned();
    let unit_index = inner.locator.unit_index();
    BookBookmarkRecord {
        id: inner.id.as_uuid(),
        book_id: inner.book_id.as_uuid(),
        section_key,
        unit_index,
        progression: inner.progression.map(BookProgression::value),
        locator: DbBookmarkLocator((&inner.locator).into()),
        label: inner.label.map(BookmarkLabel::into_inner),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}

pub(in crate::infrastructure) fn record_to_bookmark(
    record: BookBookmarkRecord,
) -> anyhow::Result<Bookmark> {
    let locator: BookmarkLocator = record.locator.0.try_into_domain()?;
    anyhow::ensure!(
        record.section_key == locator.section_key().as_key_str(),
        "bookmark section_key mismatch"
    );
    anyhow::ensure!(
        record.unit_index == locator.unit_index(),
        "bookmark unit_index mismatch"
    );
    let progression = record.progression.map(BookProgression::new).transpose()?;
    let label = record.label.map(BookmarkLabel::parse).transpose()?;
    Ok(Bookmark::reconstruct(
        BookmarkId::from_uuid(record.id),
        BookId::from_uuid(record.book_id),
        locator,
        progression,
        label,
        record.created_at.0,
        record.updated_at.0,
    )?)
}

pub(in crate::infrastructure) fn span_to_record(span: BookSpan) -> BookSpanRecord {
    let inner = span.into_inner();
    let section_key = inner.locator.section_key().as_key_str().into_owned();
    let unit_index = inner.locator.unit_index();
    let (style, color) = match inner.appearance {
        Some(appearance) => {
            let (style, color) = appearance.into_parts();
            (
                Some(style.as_str().to_owned()),
                color.map(HighlightColor::into_inner),
            )
        }
        None => (None, None),
    };
    BookSpanRecord {
        id: inner.id.as_uuid(),
        book_id: inner.book_id.as_uuid(),
        section_key,
        unit_index,
        progression: inner.progression.map(BookProgression::value),
        locator: DbHighlightLocator((&inner.locator).into()),
        quote: inner.quote.into_inner(),
        style,
        color,
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}

pub(in crate::infrastructure) fn record_to_span(
    record: BookSpanRecord,
) -> anyhow::Result<BookSpan> {
    let locator: HighlightLocator = record.locator.0.try_into_domain()?;
    anyhow::ensure!(
        record.section_key == locator.section_key().as_key_str(),
        "book span section_key mismatch"
    );
    anyhow::ensure!(
        record.unit_index == locator.unit_index(),
        "book span unit_index mismatch"
    );
    let progression = record.progression.map(BookProgression::new).transpose()?;
    let quote = SpanQuote::parse(record.quote)?;
    let appearance = match (record.style, record.color) {
        (None, None) => None,
        (Some(style), color) => {
            let style = HighlightStyle::parse(&style)?;
            let color = color.map(HighlightColor::parse).transpose()?;
            Some(HighlightAppearance::from_parts(style, color)?)
        }
        (None, Some(_)) => anyhow::bail!("book span has color without style"),
    };
    Ok(BookSpan::reconstruct(
        BookSpanId::from_uuid(record.id),
        BookId::from_uuid(record.book_id),
        locator,
        progression,
        quote,
        appearance,
        record.created_at.0,
        record.updated_at.0,
    )?)
}

#[cfg(feature = "identity")]
pub(in crate::infrastructure) fn user_to_record(user: User) -> UserRecord {
    let inner = user.into_inner();
    UserRecord {
        id: inner.id.as_uuid(),
        name: inner.name.into_inner(),
        password_hash: inner.password_hash.into_inner(),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}

#[cfg(feature = "identity")]
pub(in crate::infrastructure) fn record_to_user(record: UserRecord) -> anyhow::Result<User> {
    Ok(User::reconstruct(
        UserId::from_uuid(record.id),
        UserName::parse(record.name)?,
        UserPasswordHash::parse(record.password_hash)?,
        record.created_at.0,
        record.updated_at.0,
    ))
}

#[cfg(feature = "identity")]
pub(in crate::infrastructure) fn session_to_record(session: AuthSession) -> AuthSessionRecord {
    let inner = session.into_inner();
    AuthSessionRecord {
        refresh_hash: inner.refresh_hash.into_inner(),
        user_id: inner.user_id.as_uuid(),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}

#[cfg(feature = "identity")]
pub(in crate::infrastructure) fn access_token_to_record(
    token: AuthAccessToken,
) -> AuthAccessTokenRecord {
    let inner = token.into_inner();
    AuthAccessTokenRecord {
        access_hash: inner.access_hash.into_inner(),
        refresh_hash: inner.refresh_hash.into_inner(),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}
