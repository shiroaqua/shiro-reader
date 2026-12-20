//! 8 reactive `RegionStore` discriminants (`§1.4.4`: 5 `KeyedDiff` + 3 `Snapshot`), pure dirty-region
//! mappers, and client notification events.

use domain::BookId;
use protocol::{DeviceBookProgressDto, LibraryCommand, NonEmptyVec};
use serde::{Deserialize, Serialize};
use sync_kernel::{Footprint, StateSliceId};

use crate::db::ConflictInboxItemView;

/// §1.4.4: 8 `RegionStore`s (5 `KeyedDiff` + 3 `Snapshot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "region", content = "book_id", rename_all = "snake_case")]
pub enum RegionKind {
    // 5 KeyedDiff regions
    Bookshelf,
    ArchivedBooks,
    BookTagIndex,
    Bookmarks(BookId),
    BookSpans(BookId),
    // 3 Snapshot regions
    GroupTree,
    TagTree,
    BookDetail(BookId),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossDeviceProgressPrompt {
    pub book_id: BookId,
    pub newer_remote_devices: NonEmptyVec<DeviceBookProgressDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
pub enum ClientNotificationEvent {
    ConflictInboxUpdated(Vec<ConflictInboxItemView>),
    CrossDeviceProgress(CrossDeviceProgressPrompt),
    CasTransferProgress { total_pending: usize, completed: usize },
}

/// Pure mapping from a sync/write [`Footprint`] to the affected [`RegionKind`] entries.
#[must_use]
pub fn map_footprint_to_regions(footprint: &Footprint) -> Vec<RegionKind> {
    let mut out = Vec::new();
    for slice in &footprint.slices {
        match *slice {
            StateSliceId::GroupTree => {
                push_unique(&mut out, RegionKind::GroupTree);
                push_unique(&mut out, RegionKind::Bookshelf);
                push_unique(&mut out, RegionKind::ArchivedBooks);
            }
            StateSliceId::TagTree => {
                push_unique(&mut out, RegionKind::TagTree);
                push_unique(&mut out, RegionKind::BookTagIndex);
            }
            StateSliceId::BookSlice(book_id) => {
                push_unique(&mut out, RegionKind::Bookshelf);
                push_unique(&mut out, RegionKind::ArchivedBooks);
                push_unique(&mut out, RegionKind::BookTagIndex);
                push_unique(&mut out, RegionKind::Bookmarks(book_id));
                push_unique(&mut out, RegionKind::BookSpans(book_id));
                push_unique(&mut out, RegionKind::BookDetail(book_id));
            }
        }
    }
    out
}

/// Pure command-level mapping for local optimistic writes, narrowing annotation mutations
/// to their exact region while preserving bystander `BookDetail(_)` invalidations derived
/// from `affected_footprint` (e.g., `Rule G-7(2)` sibling title-collision splits).
#[must_use]
pub fn map_local_commands_to_regions(
    commands: &[LibraryCommand],
    affected_footprint: &Footprint,
) -> Vec<RegionKind> {
    let mut regions = Vec::new();
    let footprint_regions = map_footprint_to_regions(affected_footprint);
    for cmd in commands {
        match cmd {
            LibraryCommand::AddBook { book_id, group_id, .. } => {
                push_unique(&mut regions, RegionKind::Bookshelf);
                push_unique(&mut regions, RegionKind::ArchivedBooks);
                push_unique(&mut regions, RegionKind::BookDetail(*book_id));
                if group_id.is_some() {
                    push_unique(&mut regions, RegionKind::GroupTree);
                }
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::SetBookTitle { book_id, .. } => {
                push_unique(&mut regions, RegionKind::Bookshelf);
                push_unique(&mut regions, RegionKind::ArchivedBooks);
                push_unique(&mut regions, RegionKind::BookDetail(*book_id));
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::SetBookMetadata { book_id, .. } => {
                // `SetBookMetadata` advances `Book.updated_at`, affecting bookshelf/archived cards.
                push_unique(&mut regions, RegionKind::Bookshelf);
                push_unique(&mut regions, RegionKind::ArchivedBooks);
                push_unique(&mut regions, RegionKind::BookDetail(*book_id));
            }
            LibraryCommand::MoveBook { book_id, .. } => {
                push_unique(&mut regions, RegionKind::Bookshelf);
                push_unique(&mut regions, RegionKind::ArchivedBooks);
                push_unique(&mut regions, RegionKind::GroupTree);
                push_unique(&mut regions, RegionKind::BookDetail(*book_id));
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::ArchiveBook { book_id, .. } => {
                push_unique(&mut regions, RegionKind::Bookshelf);
                push_unique(&mut regions, RegionKind::ArchivedBooks);
                push_unique(&mut regions, RegionKind::BookDetail(*book_id));
            }
            LibraryCommand::DeleteBook { book_id } => {
                push_unique(&mut regions, RegionKind::Bookshelf);
                push_unique(&mut regions, RegionKind::ArchivedBooks);
                push_unique(&mut regions, RegionKind::GroupTree);
                push_unique(&mut regions, RegionKind::BookTagIndex);
                push_unique(&mut regions, RegionKind::BookDetail(*book_id));
                push_unique(&mut regions, RegionKind::Bookmarks(*book_id));
                push_unique(&mut regions, RegionKind::BookSpans(*book_id));
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::CreateGroup { .. }
            | LibraryCommand::RenameGroup { .. }
            | LibraryCommand::ArchiveGroup { .. }
            | LibraryCommand::MoveGroup { .. }
            | LibraryCommand::DeleteGroup { .. } => {
                push_unique(&mut regions, RegionKind::GroupTree);
                push_unique(&mut regions, RegionKind::Bookshelf);
                push_unique(&mut regions, RegionKind::ArchivedBooks);
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::CreateTag { .. }
            | LibraryCommand::MoveTag { .. }
            | LibraryCommand::RenameTag { .. }
            | LibraryCommand::RecolorTag { .. } => {
                push_unique(&mut regions, RegionKind::TagTree);
            }
            LibraryCommand::DeleteTag { .. } => {
                push_unique(&mut regions, RegionKind::TagTree);
                push_unique(&mut regions, RegionKind::BookTagIndex);
                push_footprint_book_details(&mut regions, &footprint_regions);
            }
            LibraryCommand::AttachBookTag { book_id, .. }
            | LibraryCommand::DetachBookTag { book_id, .. } => {
                push_unique(&mut regions, RegionKind::BookTagIndex);
                push_unique(&mut regions, RegionKind::BookDetail(*book_id));
            }
            LibraryCommand::AddBookmark { book_id, .. }
            | LibraryCommand::UpdateBookmarkLabel { book_id, .. }
            | LibraryCommand::DeleteBookmark { book_id, .. } => {
                push_unique(&mut regions, RegionKind::Bookmarks(*book_id));
            }
            LibraryCommand::AddBookSpan { book_id, .. }
            | LibraryCommand::RestyleBookSpan { book_id, .. }
            | LibraryCommand::DeleteBookSpan { book_id, .. } => {
                push_unique(&mut regions, RegionKind::BookSpans(*book_id));
            }
        }
    }
    regions
}

fn push_unique(out: &mut Vec<RegionKind>, kind: RegionKind) {
    if !out.contains(&kind) {
        out.push(kind);
    }
}

fn push_footprint_book_details(out: &mut Vec<RegionKind>, footprint_regions: &[RegionKind]) {
    for &kind in footprint_regions {
        if matches!(kind, RegionKind::BookDetail(_)) {
            push_unique(out, kind);
        }
    }
}
