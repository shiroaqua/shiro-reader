//! Client WebSocket four-phase sync FSM, catch-up path, and dual-mode keepalive states (`§1.2.2`, `Rule D-8`, `Rule D-9(3)`).

use serde::{Deserialize, Serialize};
use shiro_domain::{BookId, ChainHash, CommandId, NonEmptySet};
use shiro_protocol::{NonZeroServerSeq, ServerSeq, TimelineCursor};
use tokio::time::Instant;

/// §1.2.2 + Rule D-8: WS catch-up path ADT (exact match to `workspace_contracts.md §4.4(a)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatchUpPath {
    PathAIncremental {
        after_cursor: TimelineCursor,
    },
    PathBPrefixCheckpoint {
        checkpoint_seq: NonZeroServerSeq,
        checkpoint_event_id: CommandId,
        checkpoint_chain_hash: ChainHash,
        tail_from_seq: NonZeroServerSeq,
    },
}

/// Rule D-9(3) + VETO-1.1: Dual-mode adaptive keepalive with `NonEmptySet` active books.
#[derive(Debug, Clone)]
pub enum KeepaliveMode {
    IdleUi {
        next_ping_deadline: Instant,
    },
    ActiveReading {
        open_books: NonEmptySet<BookId>,
        next_pulse_deadline: Instant,
    },
}

/// §1.2.2 + VETO-1.1: Four-phase WS sync finite state machine.
#[derive(Debug)]
pub enum WsSyncPhase {
    Authenticating,
    CatchingUp { path: CatchUpPath },
    LocalRebasing { target_seq: ServerSeq },
    FullDuplexSync { keepalive: KeepaliveMode },
}

/// Serializable connection status snapshot broadcast over a bounded `watch` channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SyncConnectionSnapshot {
    OfflineLocalOnly,
    Connecting,
    Authenticating,
    CatchingUp { target_seq: Option<ServerSeq> },
    LocalRebasing { target_seq: ServerSeq },
    OnlineFullDuplex { active_reading: bool, clock_drift_paused: bool },
}
