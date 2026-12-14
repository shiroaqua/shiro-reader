// crates/shiro-sync-kernel/tests/common/mod.rs
#![cfg(test)]
#![allow(dead_code)]

use std::collections::BTreeMap;
use shiro_domain::{
    BookId, BookTitle, BookType, BookmarkId, BookmarkLocator, CommandId, ContentHash, DeviceId,
    EpubRangeCfi, EpubResourcePath, FileSize, GroupId, GroupName, HighlightAppearance,
    HighlightColor, HighlightLocator, PdfDestination, SpanId, TagColor, TagId, TagName,
    TagValue, Timestamp,
};
use shiro_protocol::{CommandEnvelope, Hlc, LibraryCommand};
use shiro_sync_kernel::{
    AdjudicationOutcome, AttrHlcMap, CasLookup, DomainSliceSnapshot, TombstoneSet, apply_command,
};
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub struct InMemoryCas(pub BTreeMap<ContentHash, (BookType, FileSize)>);

impl InMemoryCas {
    pub fn with_entry(mut self, h: ContentHash, bt: BookType, sz: FileSize) -> Self {
        self.0.insert(h, (bt, sz));
        self
    }
}

impl CasLookup for InMemoryCas {
    fn lookup(&self, hash: ContentHash) -> Option<(BookType, FileSize)> {
        self.0.get(&hash).copied()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct KernelWorld {
    pub snapshot: DomainSliceSnapshot,
    pub attr_hlc: AttrHlcMap,
    pub tombstones: TombstoneSet,
}

impl KernelWorld {
    pub fn apply_and_fold(&mut self, cas: &InMemoryCas, envelope: &CommandEnvelope) -> AdjudicationOutcome {
        let outcome = apply_command(&self.snapshot, &self.attr_hlc, &self.tombstones, cas, envelope);
        match &outcome {
            AdjudicationOutcome::OrthogonalMerge(eff)
            | AdjudicationOutcome::SemanticReconciliation { effect: Some(eff), .. } => {
                if let Some(m) = &eff.slice_delta {
                    self.snapshot.apply_mutation(m);
                }
                self.attr_hlc.apply_delta(&eff.hlc_delta);
                self.tombstones.apply_delta(&eff.tombstone_delta);
            }
            AdjudicationOutcome::SemanticReconciliation { effect: None, .. }
            | AdjudicationOutcome::HardRejection(_) => {}
        }
        outcome
    }

    pub fn replay_sequence(&self, cas: &InMemoryCas, envs: &[CommandEnvelope]) -> Self {
        let mut w = self.clone();
        for e in envs {
            let _ = w.apply_and_fold(cas, e);
        }
        w
    }
}

pub fn cmd_id(n: u128) -> CommandId { CommandId::from_uuid(Uuid::from_u128(n)) }
pub fn book_id(n: u128) -> BookId { BookId::from_uuid(Uuid::from_u128(n)) }
pub fn group_id(n: u128) -> GroupId { GroupId::from_uuid(Uuid::from_u128(n)) }
pub fn tag_id(n: u128) -> TagId { TagId::from_uuid(Uuid::from_u128(n)) }
pub fn bookmark_id(n: u128) -> BookmarkId { BookmarkId::from_uuid(Uuid::from_u128(n)) }
pub fn span_id(n: u128) -> SpanId { SpanId::from_uuid(Uuid::from_u128(n)) }
pub fn dev(n: u128) -> DeviceId { DeviceId::from_u128(n) }
pub fn hlc(wall: u64, logical: u16, node: u128) -> Hlc { Hlc::new(wall, logical, dev(node)) }
pub fn ts(ms: i64) -> Timestamp { Timestamp::from_millis(ms) }
pub fn hash(seed: u8) -> ContentHash { ContentHash::from_bytes([seed; 32]) }
pub fn fsize(bytes: u64) -> FileSize { FileSize::try_new(bytes).unwrap() }
pub fn title(s: &str) -> BookTitle { BookTitle::parse(s.to_string()).unwrap() }
pub fn gname(s: &str) -> GroupName { GroupName::parse(s.to_string()).unwrap() }
pub fn tname(s: &str) -> TagName { TagName::parse(s.to_string()).unwrap() }
pub fn tcolor(s: &str) -> TagColor { TagColor::parse(s.to_string()).unwrap() }
pub fn tval(s: &str) -> TagValue { TagValue::parse(s.to_string()).unwrap() }

pub fn env(seq: u128, occurred_ms: i64, h: Hlc, command: LibraryCommand) -> CommandEnvelope {
    CommandEnvelope {
        command_id: cmd_id(seq),
        precondition_cmd_ids: Vec::new(),
        occurred_at: ts(occurred_ms),
        hlc: h,
        command,
    }
}

pub fn pdf_bookmark_locator(page: u32) -> BookmarkLocator {
    BookmarkLocator::Pdf { destination: PdfDestination::PageOnly { page_index: page } }
}

pub fn epub_highlight_locator(path: &str, range_cfi: &str) -> HighlightLocator {
    HighlightLocator::Epub {
        resource_path: EpubResourcePath::parse(path.to_string()).unwrap(),
        range_cfi: EpubRangeCfi::parse(range_cfi.to_string()).unwrap(),
    }
}

pub fn highlight_appearance(color_hex: &str) -> HighlightAppearance {
    HighlightAppearance::Highlight { color: HighlightColor::parse(color_hex.to_string()).unwrap() }
}

pub fn all_permutations<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut out = Vec::new();
    for i in 0..items.len() {
        let mut rest = items.to_vec();
        let picked = rest.remove(i);
        for mut tail in all_permutations(&rest) {
            let mut perm = Vec::with_capacity(items.len());
            perm.push(picked.clone());
            perm.append(&mut tail);
            out.push(perm);
        }
    }
    out
}
