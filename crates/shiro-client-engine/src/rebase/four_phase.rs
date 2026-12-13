//! Four-phase sentinel primary-key differential writeback plan (`Rule D-5(3)(c)`, `VETO-3.3`, `VETO-6.4`).
//!
//! Avoids whole-table `delete + create_many` on `GroupTree` / `TagTree` by planning:
//! 1. Atomic sentinel staging and foreign-key unbinding via `shiro_domain::temp_sentinel_name`
//!    (including passive `SliceMutation::rename_books_title_only` bystander live books);
//! 2. Child-before-parent and leaf-to-root (descending depth) primary-key deletions;
//! 3. Parent-before-child and root-to-leaf (ascending depth) chunked `create_many` insertions
//!    bounded by `ValidatedRuntimeConfig::relational_batch_chunk_size`;
//! 4. Final-state updates (`group_id`/`parent_id`/`title`/`name`, bystander title-only renames,
//!    `attr_hlc`, `tombstones`, and derived `book_span_sections`).

use std::num::NonZeroUsize;

use shiro_domain::{BookId, BookTitle, EntityRef, GroupId, TagId, temp_sentinel_name};
use shiro_protocol::ValidatedRuntimeConfig;
use shiro_sync_kernel::{DomainSliceSnapshot, SliceMutation};

/// Phase ① sentinel staging entry generated exclusively via `shiro_domain::temp_sentinel_name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentinelStagedRow {
    pub entity: EntityRef,
    pub sentinel_name: String,
}

/// Deterministic four-phase differential writeback plan shared by `base_*` and `work_*` mutations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FourPhaseWritePlan {
    pub phase1_sentinel_unbinds: Vec<SentinelStagedRow>,
    pub phase2_leaf_to_root_group_deletes: Vec<Vec<GroupId>>,
    pub phase2_leaf_to_root_tag_deletes: Vec<Vec<TagId>>,
    pub phase3_root_to_leaf_group_inserts: Vec<Vec<GroupId>>,
    pub phase3_root_to_leaf_tag_inserts: Vec<Vec<TagId>>,
    pub phase4_bystander_title_only_renames: Vec<(BookId, BookTitle)>,
    pub chunk_size: Option<NonZeroUsize>,
}

impl FourPhaseWritePlan {
    /// Builds the four-phase writeback plan from the pre-mutation slice snapshot and `SliceMutation`,
    /// bounded by `cfg.relational_batch_chunk_size()`.
    pub fn build_for_mutation(
        before: &DomainSliceSnapshot,
        mutation: &SliceMutation,
        cfg: &ValidatedRuntimeConfig,
    ) -> Self {
        let _ = (
            before,
            mutation,
            cfg.relational_batch_chunk_size(),
            temp_sentinel_name,
        );
        todo!()
    }
}
