//! Client outbox causal dependency edge kind and four-state ADT (`Rule D-2(1)-(2)`).

use std::num::NonZeroUsize;

use serde::{Deserialize, Serialize};
use shiro_domain::{ContentHash, NonEmptyVec};

use crate::PushBatchId;

/// Directed causal dependency edge kind in `outbox_deps` (`Rule D-2(1)`, `VETO-1.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DepKind {
    /// Recorded in `CommandEnvelope.precondition_cmd_ids`; participates in cascading rejection and `occurred_at` lower bound.
    HardPrecondition,
    /// Local client-only ordering barrier; removed without cascading eviction when the parent is rejected with `State ③`.
    OrderingBarrier,
}

/// Client outbox node four-state ADT (`Rule D-2(2)`, `VETO-1.1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboxStatus {
    /// Blocked waiting for one or more required CAS content blobs to be uploaded.
    BlockedOnAsset { pending_blobs: NonEmptyVec<ContentHash> },
    /// Blocked waiting for a strictly positive number of unmet causal parent commands.
    BlockedOnCausal { unmet_parent_count: NonZeroUsize },
    /// Ready for transmission; `ever_sent` tracks whether the envelope has ever left the device (`Rule G-6(1)`).
    Queued { ever_sent: bool },
    /// Currently in flight as part of the identified push batch.
    InFlight { push_batch_id: PushBatchId },
}
