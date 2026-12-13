//! Four-phase sentinel primary-key writeback planning for `Server Projection DB`.
//!
//! Translates an authoritative [`SliceMutation`] into chunked, FK-safe write phases using
//! [`shiro_domain::temp_sentinel_name`] without duplicating reserved prefix literals.

use shiro_domain::{BookId, EntityRef, GroupId, TagId, temp_sentinel_name};
use shiro_protocol::ValidatedRuntimeConfig;
use shiro_sync_kernel::{DomainSliceSnapshot, SliceMutation};

/// Deterministic four-phase writeback plan for applying a [`SliceMutation`] to `proj_models::*`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ServerFourPhasePlan {
    pub sentinel_renames: Vec<(EntityRef, String)>,
    pub leaf_to_root_group_deletes: Vec<Vec<GroupId>>,
    pub leaf_to_root_tag_deletes: Vec<Vec<TagId>>,
    pub root_to_leaf_group_inserts: Vec<Vec<GroupId>>,
    pub root_to_leaf_tag_inserts: Vec<Vec<TagId>>,
    pub affected_live_catalog_book_ids: Vec<BookId>,
}

impl ServerFourPhasePlan {
    /// Plans chunked sentinel renames, leaf-to-root deletes, and root-to-leaf inserts bounded by
    /// [`ValidatedRuntimeConfig::relational_batch_chunk_size`].
    pub(crate) fn plan(
        before: &DomainSliceSnapshot,
        mutation: &SliceMutation,
        cfg: &ValidatedRuntimeConfig,
    ) -> Self {
        let _ = (before, mutation, cfg, temp_sentinel_name);
        todo!()
    }
}
