use shiro_domain::library::{
    book::{
        entity::{Book, BookMetadata, Bookmark},
        locator::{BookProgression, BookmarkLocator, HighlightLocator},
        value_objects::{
            BookDescription, BookId, BookIdentifier, BookLanguage, BookPublishedDate,
            BookPublisher, BookSubtitle, BookTitle, BookmarkId, BookmarkLabel,
        },
    },
    span::{
        entity::BookSpan,
        value_objects::{
            BookSpanId, HighlightAppearance, HighlightColor, HighlightStyle, SpanQuote,
        },
    },
    tag::{
        entity::{BookTag, TagDefinition},
        value_objects::{TagColor, TagId, TagName},
    },
};
use uuid::Uuid;

#[cfg(feature = "identity")]
use shiro_domain::identity::{
    session::{AuthAccessToken, AuthSession},
    user::{
        entity::User,
        value_objects::{UserId, UserName, UserPasswordHash},
    },
};

use super::scalars::{
    DbBookAuthors, DbBookHash, DbBookmarkLocator, DbHighlightLocator, DbTagValueRule, DbTimestamp,
};

#[derive(Debug, Clone, toasty::Model)]
#[table = "books"]
pub struct BookRecord {
    #[key]
    pub id: Uuid,
    #[unique]
    pub title: String,
    pub hash: DbBookHash,
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
    pub deleted_at: Option<DbTimestamp>,
}

impl BookRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .id(self.id)
            .title(self.title)
            .hash(self.hash)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
            .deleted_at(self.deleted_at)
    }
}

impl From<Book> for BookRecord {
    fn from(book: Book) -> Self {
        let inner = book.into_inner();
        Self {
            id: inner.id.as_uuid(),
            title: inner.title.into_inner(),
            hash: DbBookHash(inner.hash),
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
            deleted_at: inner.deleted_at.map(DbTimestamp),
        }
    }
}

impl TryFrom<BookRecord> for Book {
    type Error = anyhow::Error;

    fn try_from(record: BookRecord) -> Result<Self, Self::Error> {
        let title = BookTitle::parse(record.title)?;
        Ok(Book::reconstruct(
            BookId::from_uuid(record.id),
            title,
            record.hash.into(),
            record.created_at.into(),
            record.updated_at.into(),
            record.deleted_at.map(Into::into),
        ))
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
    pub created_at: DbTimestamp,
    pub updated_at: DbTimestamp,
    pub deleted_at: Option<DbTimestamp>,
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
            .created_at(self.created_at)
            .updated_at(self.updated_at)
            .deleted_at(self.deleted_at)
    }
}

impl From<BookMetadata> for BookMetadataRecord {
    fn from(metadata: BookMetadata) -> Self {
        let inner = metadata.into_inner();
        Self {
            book_id: inner.book_id.as_uuid(),
            subtitle: inner.subtitle.map(Into::into),
            authors: DbBookAuthors(inner.authors),
            publisher: inner.publisher.map(Into::into),
            published_date: inner.published_date.map(|date| date.to_string()),
            language: inner.language.map(Into::into),
            description: inner.description.map(Into::into),
            identifier: inner.identifier.map(Into::into),
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
            deleted_at: inner.deleted_at.map(DbTimestamp),
        }
    }
}

impl TryFrom<BookMetadataRecord> for BookMetadata {
    type Error = anyhow::Error;

    fn try_from(record: BookMetadataRecord) -> Result<Self, Self::Error> {
        Ok(BookMetadata::reconstruct(
            BookId::from_uuid(record.book_id),
            record.subtitle.map(BookSubtitle::parse).transpose()?,
            record.authors.into(),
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
            record.created_at.into(),
            record.updated_at.into(),
            record.deleted_at.map(Into::into),
        ))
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

impl From<TagDefinition> for TagDefinitionRecord {
    fn from(definition: TagDefinition) -> Self {
        let inner = definition.into_inner();
        Self {
            id: inner.id.as_uuid(),
            name: inner.name.into_inner(),
            parent_id: inner.parent_id.map(|id| id.as_uuid()),
            color: inner.color.into_inner(),
            value_rule: DbTagValueRule(inner.value_rule),
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
        }
    }
}

impl TryFrom<TagDefinitionRecord> for TagDefinition {
    type Error = anyhow::Error;

    fn try_from(record: TagDefinitionRecord) -> Result<Self, Self::Error> {
        Ok(TagDefinition::reconstruct(
            TagId::from_uuid(record.id),
            TagName::parse(record.name)?,
            record.parent_id.map(TagId::from_uuid),
            TagColor::parse(record.color)?,
            record.value_rule.into(),
            record.created_at.into(),
            record.updated_at.into(),
        )?)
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
    pub deleted_at: Option<DbTimestamp>,
}

impl BookTagRecord {
    pub fn into_create(self) -> <Self as toasty::codegen_support::Model>::Create {
        Self::create()
            .tag_id(self.tag_id)
            .book_id(self.book_id)
            .value(self.value)
            .created_at(self.created_at)
            .updated_at(self.updated_at)
            .deleted_at(self.deleted_at)
    }
}

impl From<BookTag> for BookTagRecord {
    fn from(binding: BookTag) -> Self {
        let inner = binding.into_inner();
        Self {
            tag_id: inner.tag_id.as_uuid(),
            book_id: inner.book_id.as_uuid(),
            value: inner.value,
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
            deleted_at: inner.deleted_at.map(DbTimestamp),
        }
    }
}

impl From<BookTagRecord> for BookTag {
    fn from(record: BookTagRecord) -> Self {
        BookTag::reconstruct(
            TagId::from_uuid(record.tag_id),
            BookId::from_uuid(record.book_id),
            record.value,
            record.created_at.into(),
            record.updated_at.into(),
            record.deleted_at.map(Into::into),
        )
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

impl From<Bookmark> for BookBookmarkRecord {
    fn from(bookmark: Bookmark) -> Self {
        let inner = bookmark.into_inner();
        let section_key = inner.locator.section_key().as_key_str().into_owned();
        let unit_index = inner.locator.unit_index();
        Self {
            id: inner.id.as_uuid(),
            book_id: inner.book_id.as_uuid(),
            section_key,
            unit_index,
            progression: inner.progression.map(BookProgression::value),
            locator: DbBookmarkLocator(inner.locator),
            label: inner.label.map(BookmarkLabel::into_inner),
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
        }
    }
}

impl TryFrom<BookBookmarkRecord> for Bookmark {
    type Error = anyhow::Error;

    fn try_from(record: BookBookmarkRecord) -> Result<Self, Self::Error> {
        let locator: BookmarkLocator = record.locator.into();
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
            record.created_at.into(),
            record.updated_at.into(),
        )?)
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

impl From<BookSpan> for BookSpanRecord {
    fn from(span: BookSpan) -> Self {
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
        Self {
            id: inner.id.as_uuid(),
            book_id: inner.book_id.as_uuid(),
            section_key,
            unit_index,
            progression: inner.progression.map(BookProgression::value),
            locator: DbHighlightLocator(inner.locator),
            quote: inner.quote.into_inner(),
            style,
            color,
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
        }
    }
}

impl TryFrom<BookSpanRecord> for BookSpan {
    type Error = anyhow::Error;

    fn try_from(record: BookSpanRecord) -> Result<Self, Self::Error> {
        let locator: HighlightLocator = record.locator.into();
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
            record.created_at.into(),
            record.updated_at.into(),
        )?)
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
impl From<User> for UserRecord {
    fn from(user: User) -> Self {
        let inner = user.into_inner();
        Self {
            id: inner.id.as_uuid(),
            name: inner.name.into_inner(),
            password_hash: inner.password_hash.into_inner(),
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
        }
    }
}

#[cfg(feature = "identity")]
impl TryFrom<UserRecord> for User {
    type Error = anyhow::Error;

    fn try_from(record: UserRecord) -> Result<Self, Self::Error> {
        Ok(User::reconstruct(
            UserId::from_uuid(record.id),
            UserName::parse(record.name)?,
            UserPasswordHash::parse(record.password_hash)?,
            record.created_at.into(),
            record.updated_at.into(),
        ))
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
impl From<AuthSession> for AuthSessionRecord {
    fn from(session: AuthSession) -> Self {
        let inner = session.into_inner();
        Self {
            refresh_hash: inner.refresh_hash.into_inner(),
            user_id: inner.user_id.as_uuid(),
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
        }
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

#[cfg(feature = "identity")]
impl From<AuthAccessToken> for AuthAccessTokenRecord {
    fn from(token: AuthAccessToken) -> Self {
        let inner = token.into_inner();
        Self {
            access_hash: inner.access_hash.into_inner(),
            refresh_hash: inner.refresh_hash.into_inner(),
            created_at: DbTimestamp(inner.created_at),
            updated_at: DbTimestamp(inner.updated_at),
        }
    }
}
