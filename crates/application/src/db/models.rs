use uuid::Uuid;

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
