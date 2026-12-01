pub use shiro_application::db::models::*;

use shiro_domain::library::{
    book::{
        entity::{Book, BookMetadata, Bookmark},
        locator::{BookProgression, BookmarkLocator, HighlightLocator},
        value_objects::{
            BookAuthor, BookDescription, BookHash, BookId, BookIdentifier, BookLanguage,
            BookPublishedDate, BookPublisher, BookSubtitle, BookTitle, BookmarkId, BookmarkLabel,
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
        value_objects::{TagColor, TagId, TagName, TagValueRule},
    },
};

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

pub(crate) fn book_to_record(book: Book) -> BookRecord {
    let inner = book.into_inner();
    BookRecord {
        id: inner.id.as_uuid(),
        title: inner.title.into_inner(),
        hash: DbBookHash(*inner.hash.as_hash()),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        deleted_at: inner.deleted_at.map(DbTimestamp),
    }
}

pub(crate) fn record_to_book(record: BookRecord) -> anyhow::Result<Book> {
    let title = BookTitle::parse(record.title)?;
    Ok(Book::reconstruct(
        BookId::from_uuid(record.id),
        title,
        BookHash::new(record.hash.0),
        record.created_at.0,
        record.updated_at.0,
        record.deleted_at.map(|ts| ts.0),
    ))
}

pub(crate) fn metadata_to_record(metadata: BookMetadata) -> BookMetadataRecord {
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
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        deleted_at: inner.deleted_at.map(DbTimestamp),
    }
}

pub(crate) fn record_to_metadata(record: BookMetadataRecord) -> anyhow::Result<BookMetadata> {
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
        record.created_at.0,
        record.updated_at.0,
        record.deleted_at.map(|ts| ts.0),
    ))
}

pub(crate) fn tag_def_to_record(definition: TagDefinition) -> TagDefinitionRecord {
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

pub(crate) fn record_to_tag_def(record: TagDefinitionRecord) -> anyhow::Result<TagDefinition> {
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

pub(crate) fn book_tag_to_record(binding: BookTag) -> BookTagRecord {
    let inner = binding.into_inner();
    BookTagRecord {
        tag_id: inner.tag_id.as_uuid(),
        book_id: inner.book_id.as_uuid(),
        value: inner.value,
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
        deleted_at: inner.deleted_at.map(DbTimestamp),
    }
}

pub(crate) fn record_to_book_tag(record: BookTagRecord) -> BookTag {
    BookTag::reconstruct(
        TagId::from_uuid(record.tag_id),
        BookId::from_uuid(record.book_id),
        record.value,
        record.created_at.0,
        record.updated_at.0,
        record.deleted_at.map(|ts| ts.0),
    )
}

pub(crate) fn bookmark_to_record(bookmark: Bookmark) -> BookBookmarkRecord {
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

pub(crate) fn record_to_bookmark(record: BookBookmarkRecord) -> anyhow::Result<Bookmark> {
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

pub(crate) fn span_to_record(span: BookSpan) -> BookSpanRecord {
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

pub(crate) fn record_to_span(record: BookSpanRecord) -> anyhow::Result<BookSpan> {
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
pub(crate) fn user_to_record(user: User) -> UserRecord {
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
pub(crate) fn record_to_user(record: UserRecord) -> anyhow::Result<User> {
    Ok(User::reconstruct(
        UserId::from_uuid(record.id),
        UserName::parse(record.name)?,
        UserPasswordHash::parse(record.password_hash)?,
        record.created_at.0,
        record.updated_at.0,
    ))
}

#[cfg(feature = "identity")]
pub(crate) fn session_to_record(session: AuthSession) -> AuthSessionRecord {
    let inner = session.into_inner();
    AuthSessionRecord {
        refresh_hash: inner.refresh_hash.into_inner(),
        user_id: inner.user_id.as_uuid(),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}

#[cfg(feature = "identity")]
pub(crate) fn access_token_to_record(token: AuthAccessToken) -> AuthAccessTokenRecord {
    let inner = token.into_inner();
    AuthAccessTokenRecord {
        access_hash: inner.access_hash.into_inner(),
        refresh_hash: inner.refresh_hash.into_inner(),
        created_at: DbTimestamp(inner.created_at),
        updated_at: DbTimestamp(inner.updated_at),
    }
}
