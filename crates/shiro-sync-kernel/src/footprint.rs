use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;

use shiro_domain::{BookId, BookTitle, CanonicalStem, GroupId};
use shiro_protocol::LibraryCommand;

use crate::FootprintTopologyLookup;

/// Rule D-4(1): Pairwise-orthogonal atomic state slice identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateSliceId {
    GroupTree,
    TagTree,
    BookSlice(BookId),
}

/// Dynamically computed set of touched state slices
/// (Rule D-4(2): never statically cached at enqueue time).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Footprint {
    pub slices: BTreeSet<StateSliceId>,
}

/// Rule D-4(2): Dynamically computes the touched state-slice `Footprint`
/// (including cascading expansion) against the current active topology.
pub fn compute_footprint(
    command: &LibraryCommand,
    topology: &impl FootprintTopologyLookup,
) -> Footprint {
    let mut slices = BTreeSet::new();
    match command {
        LibraryCommand::SetBookMetadata { book_id, .. }
        | LibraryCommand::ArchiveBook { book_id, .. }
        | LibraryCommand::AddBookmark { book_id, .. }
        | LibraryCommand::UpdateBookmarkLabel { book_id, .. }
        | LibraryCommand::DeleteBookmark { book_id, .. }
        | LibraryCommand::AddBookSpan { book_id, .. }
        | LibraryCommand::RestyleBookSpan { book_id, .. }
        | LibraryCommand::DeleteBookSpan { book_id, .. } => {
            slices.insert(StateSliceId::BookSlice(*book_id));
        }
        LibraryCommand::DeleteBook { book_id } => {
            slices.insert(StateSliceId::BookSlice(*book_id));
            slices.insert(StateSliceId::GroupTree);
        }
        LibraryCommand::AttachBookTag { book_id, .. }
        | LibraryCommand::DetachBookTag { book_id, .. } => {
            slices.insert(StateSliceId::BookSlice(*book_id));
            slices.insert(StateSliceId::TagTree);
        }
        LibraryCommand::CreateGroup { .. }
        | LibraryCommand::RenameGroup { .. }
        | LibraryCommand::ArchiveGroup { .. }
        | LibraryCommand::MoveGroup { .. } => {
            slices.insert(StateSliceId::GroupTree);
        }
        LibraryCommand::CreateTag { .. }
        | LibraryCommand::RenameTag { .. }
        | LibraryCommand::RecolorTag { .. }
        | LibraryCommand::MoveTag { .. } => {
            slices.insert(StateSliceId::TagTree);
        }
        LibraryCommand::DeleteGroup { group_id } => {
            slices.insert(StateSliceId::GroupTree);
            for (book_id, _) in topology.live_books_in_group(Some(*group_id)) {
                slices.insert(StateSliceId::BookSlice(book_id));
            }
        }
        LibraryCommand::DeleteTag { tag_id } => {
            slices.insert(StateSliceId::TagTree);
            for book_id in topology.live_book_ids_with_tag(*tag_id) {
                slices.insert(StateSliceId::BookSlice(book_id));
            }
        }
        LibraryCommand::AddBook { book_id, title, group_id, .. } => {
            slices.insert(StateSliceId::BookSlice(*book_id));
            slices.insert(StateSliceId::GroupTree);
            expand_book_stem_chain(&mut slices, topology, *group_id, title, *book_id);
        }
        LibraryCommand::SetBookTitle { book_id, title } => {
            slices.insert(StateSliceId::BookSlice(*book_id));
            slices.insert(StateSliceId::GroupTree);
            if let Some((cur_group, _)) = topology.book_group_and_title(*book_id) {
                expand_book_stem_chain(&mut slices, topology, cur_group, title, *book_id);
            }
        }
        LibraryCommand::MoveBook { book_id, group_id } => {
            slices.insert(StateSliceId::BookSlice(*book_id));
            slices.insert(StateSliceId::GroupTree);
            if let Some((_, cur_title)) = topology.book_group_and_title(*book_id) {
                expand_book_stem_chain(&mut slices, topology, *group_id, &cur_title, *book_id);
            }
        }
    }
    Footprint { slices }
}

fn expand_book_stem_chain(
    slices: &mut BTreeSet<StateSliceId>,
    topology: &impl FootprintTopologyLookup,
    group_id: Option<GroupId>,
    requested_title: &BookTitle,
    exclude_book: BookId,
) {
    let stem = CanonicalStem::parse_from_name(requested_title.as_str());
    let mut occupied: BTreeMap<String, Vec<BookId>> = BTreeMap::new();
    for (book_id, title) in topology.live_books_in_group(group_id) {
        if book_id != exclude_book {
            occupied.entry(title.as_str().to_owned()).or_default().push(book_id);
        }
    }
    let mut visited = BTreeSet::new();
    probe_stem_chain(&occupied, &mut visited, slices, stem.base(), None);
    if let Some(start_k) = stem.suffix() {
        probe_stem_chain(&occupied, &mut visited, slices, stem.base(), Some(start_k));
    }
    if requested_title.as_str() != format_slot(stem.base(), stem.suffix()) {
        probe_stem_chain(&occupied, &mut visited, slices, requested_title.as_str(), None);
    }
}

fn probe_stem_chain(
    occupied: &BTreeMap<String, Vec<BookId>>,
    visited: &mut BTreeSet<String>,
    slices: &mut BTreeSet<StateSliceId>,
    start_base: &str,
    start_k: Option<NonZeroU64>,
) {
    let mut cur_base = start_base.to_owned();
    let mut cur_k = start_k;
    loop {
        let candidate = format_slot(&cur_base, cur_k);
        if !visited.insert(candidate.clone()) {
            break;
        }
        let Some(book_ids) = occupied.get(&candidate) else {
            break;
        };
        for &other_id in book_ids {
            slices.insert(StateSliceId::BookSlice(other_id));
        }
        cur_k = match cur_k {
            None => NonZeroU64::new(1),
            Some(k) => match k.checked_add(1) {
                Some(next) => Some(next),
                None => {
                    cur_base = candidate;
                    NonZeroU64::new(1)
                }
            },
        };
    }
}

fn format_slot(base: &str, suffix: Option<NonZeroU64>) -> String {
    match suffix {
        None => base.to_owned(),
        Some(k) => format!("{base} ({k})"),
    }
}
