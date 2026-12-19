//! 14-class atomic library command ADT and self-contained [`CommandEnvelope`].
//!
//! Aligns with `§1.3.3`, `Rule G-6(1)`, `Rule D-1(1)-(2)`, and the 14 atomic
//! command families across the four library business domains.

use serde::{Deserialize, Serialize};
use domain::{
    BookAuthor, BookDescription, BookId, BookIdentifier, BookLanguage, BookProgression,
    BookPublishedDate, BookPublisher, BookSubtitle, BookTitle, BookType, BookmarkId,
    BookmarkLabel, BookmarkLocator, ContentHash, FileSize, GroupId, GroupName,
    HighlightAppearance, HighlightLocator, PageCount, SpanId, SpanQuote, TagColor, TagId,
    TagName, TagValue, TagValueRule, Timestamp,
};

use crate::macros::define_uuid_id;
use crate::{Hlc, ProtocolError};

define_uuid_id!(CommandId);

/// `Rule D-1(1)`: 7 orthogonal single-field metadata patches for a book.
///
/// The `Authors` list is replaced atomically as a single field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "field", content = "value", rename_all = "snake_case")]
pub enum BookMetadataFieldPatch {
    /// Update or clear the book subtitle.
    Subtitle(Option<BookSubtitle>),
    /// Atomically replace the ordered list of book authors.
    Authors(Vec<BookAuthor>),
    /// Update or clear the book publisher.
    Publisher(Option<BookPublisher>),
    /// Update or clear the book published date.
    PublishedDate(Option<BookPublishedDate>),
    /// Update or clear the book language.
    Language(Option<BookLanguage>),
    /// Update or clear the book description.
    Description(Option<BookDescription>),
    /// Update or clear the book external identifier.
    Identifier(Option<BookIdentifier>),
}

/// System-wide 14-class (24-variant) atomic library commands across four domains.
///
/// `Rule D-1(2)`: [`TagValueRule`] is immutable once set in [`LibraryCommand::CreateTag`];
/// no command variant exists to mutate an existing tag's value rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum LibraryCommand {
    // --- Book & Metadata domain (Rule D-1 / D-10, classes 1..6) ---
    /// `[1]` Add a book (`file_hash`, `book_type`, `file_size`, and `page_count` are immutable once created).
    AddBook {
        book_id: BookId,
        file_hash: ContentHash,
        book_type: BookType,
        file_size: FileSize,
        page_count: PageCount,
        title: BookTitle,
        group_id: Option<GroupId>,
    },
    /// `[2]` Set a book's title.
    SetBookTitle {
        book_id: BookId,
        title: BookTitle,
    },
    /// `[3]` Patch a single orthogonal book metadata field.
    SetBookMetadata {
        book_id: BookId,
        patch: BookMetadataFieldPatch,
    },
    /// `[4]` Move a book to a target group or the root level.
    MoveBook {
        book_id: BookId,
        group_id: Option<GroupId>,
    },
    /// `[5]` Toggle a book's pure-visibility archive state (`Rule G-9`).
    ArchiveBook {
        book_id: BookId,
        archived: bool,
    },
    /// `[6]` Permanently delete a book.
    DeleteBook {
        book_id: BookId,
    },

    // --- Group Tree domain (Rule G-8 / D-11, classes 7..9) ---
    /// `[7a]` Create a group.
    CreateGroup {
        group_id: GroupId,
        name: GroupName,
        parent_id: Option<GroupId>,
    },
    /// `[7b]` Rename a group.
    RenameGroup {
        group_id: GroupId,
        name: GroupName,
    },
    /// `[7c]` Toggle a group's pure-visibility archive state.
    ArchiveGroup {
        group_id: GroupId,
        archived: bool,
    },
    /// `[8]` Move a group within the group tree (or to root).
    MoveGroup {
        group_id: GroupId,
        parent_id: Option<GroupId>,
    },
    /// `[9]` Delete a group.
    DeleteGroup {
        group_id: GroupId,
    },

    // --- Tag Tree & Binding domain (Rule D-1 / D-12, classes 10..12) ---
    /// `[10a]` Create a tag with an immutable [`TagValueRule`].
    CreateTag {
        tag_id: TagId,
        name: TagName,
        parent_id: Option<TagId>,
        color: TagColor,
        value_rule: TagValueRule,
    },
    /// `[10b]` Rename a tag.
    RenameTag {
        tag_id: TagId,
        name: TagName,
    },
    /// `[10c]` Change a tag's color.
    RecolorTag {
        tag_id: TagId,
        color: TagColor,
    },
    /// `[11a]` Move a tag within the tag tree (or to root).
    MoveTag {
        tag_id: TagId,
        parent_id: Option<TagId>,
    },
    /// `[11b]` Delete a tag.
    DeleteTag {
        tag_id: TagId,
    },
    /// `[12a]` Attach a tag (with optional typed value) to a book.
    AttachBookTag {
        book_id: BookId,
        tag_id: TagId,
        value: Option<TagValue>,
    },
    /// `[12b]` Detach a tag from a book.
    DetachBookTag {
        book_id: BookId,
        tag_id: TagId,
    },

    // --- Annotations domain (Rule D-13, classes 13..14) ---
    /// `[13a]` Add a bookmark identified by an independent UUIDv7.
    AddBookmark {
        bookmark_id: BookmarkId,
        book_id: BookId,
        locator: BookmarkLocator,
        progression: Option<BookProgression>,
        label: Option<BookmarkLabel>,
    },
    /// `[13b]` Add a highlight/note span identified by an independent UUIDv7.
    AddBookSpan {
        span_id: SpanId,
        book_id: BookId,
        locator: HighlightLocator,
        progression: Option<BookProgression>,
        quote: SpanQuote,
        appearance: HighlightAppearance,
    },
    /// `[14a]` Update or clear a bookmark's label.
    UpdateBookmarkLabel {
        book_id: BookId,
        bookmark_id: BookmarkId,
        label: Option<BookmarkLabel>,
    },
    /// `[14b]` Restyle a highlight/note span's appearance.
    RestyleBookSpan {
        book_id: BookId,
        span_id: SpanId,
        appearance: HighlightAppearance,
    },
    /// `[14c]` Delete a bookmark (Delete-Wins tombstone absorption).
    DeleteBookmark {
        book_id: BookId,
        bookmark_id: BookmarkId,
    },
    /// `[14d]` Delete a highlight/note span (Delete-Wins tombstone absorption).
    DeleteBookSpan {
        book_id: BookId,
        span_id: SpanId,
    },
}

/// `§1.3.3` + `Rule G-6(1)`: Self-contained synchronization command envelope.
///
/// Immutable across all peers once `ever_sent == true`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandEnvelope {
    /// Unique identifier of this command.
    pub command_id: CommandId,
    /// Strictly contains `DepKind::HardPrecondition` predecessor IDs only
    /// (never `DepKind::OrderingBarrier`).
    pub precondition_cmd_ids: Vec<CommandId>,
    /// Pure business timestamp.
    pub occurred_at: Timestamp,
    /// Total-order Hybrid Logical Clock timestamp.
    pub hlc: Hlc,
    /// Atomic library command payload.
    pub command: LibraryCommand,
}

impl CommandEnvelope {
    /// Deterministic canonical byte encoding for `Rule G-5(1)` timeline chain hashing
    /// and persistent attestation.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, ProtocolError> {
        serde_json::to_vec(self).map_err(ProtocolError::from)
    }
}
