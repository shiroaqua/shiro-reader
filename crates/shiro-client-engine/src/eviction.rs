//! Bounded channel eviction notifications for opened books (`Rule G-9(3)` / `§1.4.4`).

use std::num::NonZeroUsize;

use shiro_domain::{BookId, NonEmptyVec};
use tokio::sync::mpsc;

use crate::ClientEngineError;

/// Reason why one or more opened books must be evicted from active reader sessions
/// (`Rule G-9(3)` / `§1.4.4` / `workspace_contracts.md §4.8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookEvictionReason {
    EffectivelyArchived,
    Deleted,
    UnsentCompacted,
    CasRejected,
    CheckpointRemoved,
    WorkspaceSwitched,
}

/// Eviction payload delivered over a bounded channel when opened books become invalid
/// or effectively archived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookEvictionNotice {
    pub book_ids: NonEmptyVec<BookId>,
    pub reason: BookEvictionReason,
}

/// Concrete bounded channel handle replacing legacy trait-object eviction callbacks (`VETO-2.5` / `VETO-4.4`).
#[derive(Debug, Clone)]
pub struct BookEvictionHandler {
    tx: mpsc::Sender<BookEvictionNotice>,
}

/// Receiver counterpart paired with [`BookEvictionHandler`].
#[derive(Debug)]
pub struct BookEvictionReceiver {
    rx: mpsc::Receiver<BookEvictionNotice>,
}

impl BookEvictionHandler {
    /// Creates a bounded eviction notification channel with the given non-zero capacity.
    #[must_use]
    pub fn bounded_channel(capacity: NonZeroUsize) -> (Self, BookEvictionReceiver) {
        let (tx, rx) = mpsc::channel(capacity.get());
        (Self { tx }, BookEvictionReceiver { rx })
    }

    /// Sends a book eviction notice asynchronously with backpressure.
    pub async fn notify(&self, notice: BookEvictionNotice) -> Result<(), ClientEngineError> {
        self.tx.send(notice).await.map_err(|_| {
            ClientEngineError::ActorChannelClosed {
                actor: "book_eviction_handler",
            }
        })
    }

    /// Attempts to enqueue a book eviction notice without awaiting.
    pub fn try_notify(&self, notice: BookEvictionNotice) -> Result<(), ClientEngineError> {
        match self.tx.try_send(notice) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_) | mpsc::error::TrySendError::Closed(_)) => {
                Err(ClientEngineError::ActorChannelClosed {
                    actor: "book_eviction_handler",
                })
            }
        }
    }
}

impl BookEvictionReceiver {
    /// Receives the next book eviction notice, or `None` once all senders are dropped.
    pub async fn recv(&mut self) -> Option<BookEvictionNotice> {
        self.rx.recv().await
    }
}
