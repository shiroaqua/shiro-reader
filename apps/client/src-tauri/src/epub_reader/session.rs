use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use shiro_client_engine::{BookEvictionNotice, BookEvictionReason};
use tracing::debug;

use super::{EpubSessionId, MAX_OPEN_SESSIONS, byte_source::BookByteSource, zip_index::ZipIndex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionGuardToken {
    lifecycle_epoch: u64,
    eviction_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InsertSessionError {
    LifecycleChanged,
    EvictionOccurred,
}

struct SessionPoolState {
    sessions: HashMap<EpubSessionId, Arc<EpubSession>>,
    lifecycle_epoch: u64,
    eviction_epoch: u64,
}

pub(crate) struct EpubSession {
    pub(crate) session_id: EpubSessionId,
    pub(crate) book_id: Arc<str>,
    pub(crate) source: BookByteSource,
    pub(crate) index: Arc<ZipIndex>,
    last_accessed: AtomicU64,
}

pub(crate) struct EpubSessionManager {
    state: RwLock<SessionPoolState>,
    access_clock: AtomicU64,
}

impl EpubSessionManager {
    pub fn new() -> Self {
        Self {
            state: RwLock::new(SessionPoolState {
                sessions: HashMap::new(),
                lifecycle_epoch: 0,
                eviction_epoch: 0,
            }),
            access_clock: AtomicU64::new(1),
        }
    }

    pub fn snapshot_token(&self) -> SessionGuardToken {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        SessionGuardToken {
            lifecycle_epoch: guard.lifecycle_epoch,
            eviction_epoch: guard.eviction_epoch,
        }
    }

    fn next_tick(&self) -> u64 {
        self.access_clock.fetch_add(1, Ordering::Relaxed)
    }

    pub fn try_insert(
        &self,
        expected: SessionGuardToken,
        book_id: String,
        source: BookByteSource,
        index: Arc<ZipIndex>,
    ) -> Result<Arc<EpubSession>, InsertSessionError> {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        if guard.lifecycle_epoch != expected.lifecycle_epoch {
            return Err(InsertSessionError::LifecycleChanged);
        }
        if guard.eviction_epoch != expected.eviction_epoch {
            return Err(InsertSessionError::EvictionOccurred);
        }

        let session_id = EpubSessionId::new();
        let session = Arc::new(EpubSession {
            session_id,
            book_id: Arc::from(book_id),
            source,
            index,
            last_accessed: AtomicU64::new(self.next_tick()),
        });

        while guard.sessions.len() >= MAX_OPEN_SESSIONS {
            let Some(oldest_id) = guard
                .sessions
                .iter()
                .min_by_key(|(_, entry)| entry.last_accessed.load(Ordering::Relaxed))
                .map(|(id, _)| *id)
            else {
                break;
            };
            guard.sessions.remove(&oldest_id);
        }
        guard.sessions.insert(session_id, Arc::clone(&session));
        Ok(session)
    }

    pub fn get(&self, session_id: EpubSessionId) -> Option<Arc<EpubSession>> {
        let session = {
            let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
            guard.sessions.get(&session_id).cloned()
        }?;
        session
            .last_accessed
            .store(self.next_tick(), Ordering::Relaxed);
        Some(session)
    }

    pub fn remove(&self, session_id: EpubSessionId) {
        self.state
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .remove(&session_id);
    }

    pub fn evict_notice(&self, notice: &BookEvictionNotice) {
        let evicted_ids: HashSet<String> = std::iter::once(notice.book_ids.head())
            .chain(notice.book_ids.tail().iter())
            .map(|id| id.as_uuid().to_string())
            .collect();

        debug!(
            reason = ?notice.reason,
            book_count = evicted_ids.len(),
            "evicting epub sessions from notice"
        );

        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        match notice.reason {
            BookEvictionReason::EffectivelyArchived
            | BookEvictionReason::Deleted
            | BookEvictionReason::UnsentCompacted
            | BookEvictionReason::CasRejected
            | BookEvictionReason::CheckpointRemoved => {
                guard.eviction_epoch = guard.eviction_epoch.wrapping_add(1);
                guard
                    .sessions
                    .retain(|_, session| !evicted_ids.contains(session.book_id.as_ref()));
            }
            BookEvictionReason::WorkspaceSwitched => {
                guard.lifecycle_epoch = guard.lifecycle_epoch.wrapping_add(1);
                guard.eviction_epoch = guard.eviction_epoch.wrapping_add(1);
                guard.sessions.clear();
            }
        }
    }

    pub fn evict_books(&self, book_ids: &[String]) {
        if book_ids.is_empty() {
            return;
        }
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.eviction_epoch = guard.eviction_epoch.wrapping_add(1);
        guard.sessions.retain(|_, session| {
            !book_ids
                .iter()
                .any(|id| id.as_str() == session.book_id.as_ref())
        });
    }

    pub fn clear_all(&self) {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.lifecycle_epoch = guard.lifecycle_epoch.wrapping_add(1);
        guard.sessions.clear();
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use super::*;

    const EMPTY_ZIP_EOCD: [u8; 22] = [
        0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];

    async fn empty_zip_index() -> (BookByteSource, Arc<ZipIndex>) {
        let source = BookByteSource::Memory(Bytes::from_static(&EMPTY_ZIP_EOCD));
        let index = ZipIndex::parse(&source).await.expect("parse empty zip");
        (source, Arc::new(index))
    }

    #[tokio::test]
    async fn try_insert_validates_lifecycle_and_eviction_epochs() {
        let manager = EpubSessionManager::new();
        let (source, index) = empty_zip_index().await;

        let fresh = manager.snapshot_token();
        let inserted = manager
            .try_insert(fresh, "b1".to_owned(), source.clone(), Arc::clone(&index))
            .expect("fresh token inserts");
        assert!(manager.get(inserted.session_id).is_some());

        let before_clear = manager.snapshot_token();
        manager.clear_all();
        assert!(manager.get(inserted.session_id).is_none());
        assert_eq!(
            manager
                .try_insert(
                    before_clear,
                    "b1".to_owned(),
                    source.clone(),
                    Arc::clone(&index),
                )
                .err(),
            Some(InsertSessionError::LifecycleChanged)
        );
        assert_eq!(
            manager
                .state
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .sessions
                .len(),
            0
        );

        let before_evict = manager.snapshot_token();
        manager.evict_books(&["b1".to_owned()]);
        assert_eq!(
            manager
                .try_insert(before_evict, "b1".to_owned(), source, index)
                .err(),
            Some(InsertSessionError::EvictionOccurred)
        );
        assert_eq!(
            manager
                .state
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .sessions
                .len(),
            0
        );
    }

    #[tokio::test]
    async fn evict_notice_releases_target_sessions_for_book_scoped_reasons() {
        use shiro_domain::{BookId, NonEmptyVec};
        use uuid::Uuid;

        let manager = EpubSessionManager::new();
        let (source, index) = empty_zip_index().await;

        for reason in [
            BookEvictionReason::EffectivelyArchived,
            BookEvictionReason::Deleted,
            BookEvictionReason::UnsentCompacted,
            BookEvictionReason::CasRejected,
            BookEvictionReason::CheckpointRemoved,
        ] {
            let target_id = BookId::from_uuid(Uuid::now_v7());
            let survivor_id = BookId::from_uuid(Uuid::now_v7());
            let target_key = target_id.as_uuid().to_string();
            let survivor_key = survivor_id.as_uuid().to_string();

            let token = manager.snapshot_token();
            let target_session = manager
                .try_insert(
                    token,
                    target_key.clone(),
                    source.clone(),
                    Arc::clone(&index),
                )
                .expect("insert target session");
            let survivor_session = manager
                .try_insert(
                    token,
                    survivor_key.clone(),
                    source.clone(),
                    Arc::clone(&index),
                )
                .expect("insert survivor session");

            let before_evict = manager.snapshot_token();
            let notice = BookEvictionNotice {
                book_ids: NonEmptyVec::singleton(target_id),
                reason,
            };
            manager.evict_notice(&notice);

            assert!(
                manager.get(target_session.session_id).is_none(),
                "expected target session evicted for {reason:?}"
            );
            assert!(
                manager.get(survivor_session.session_id).is_some(),
                "expected unrelated session preserved for {reason:?}"
            );
            assert_eq!(
                manager
                    .try_insert(
                        before_evict,
                        target_key,
                        source.clone(),
                        Arc::clone(&index),
                    )
                    .err(),
                Some(InsertSessionError::EvictionOccurred)
            );
            manager.remove(survivor_session.session_id);
        }
    }

    #[tokio::test]
    async fn evict_notice_handles_multi_book_and_workspace_switch() {
        use shiro_domain::{BookId, NonEmptyVec};
        use uuid::Uuid;

        let manager = EpubSessionManager::new();
        let (source, index) = empty_zip_index().await;

        let id1 = BookId::from_uuid(Uuid::now_v7());
        let id2 = BookId::from_uuid(Uuid::now_v7());
        let id3 = BookId::from_uuid(Uuid::now_v7());

        let token = manager.snapshot_token();
        let s1 = manager
            .try_insert(
                token,
                id1.as_uuid().to_string(),
                source.clone(),
                Arc::clone(&index),
            )
            .expect("insert s1");
        let s2 = manager
            .try_insert(
                token,
                id2.as_uuid().to_string(),
                source.clone(),
                Arc::clone(&index),
            )
            .expect("insert s2");
        let s3 = manager
            .try_insert(
                token,
                id3.as_uuid().to_string(),
                source.clone(),
                Arc::clone(&index),
            )
            .expect("insert s3");

        manager.evict_notice(&BookEvictionNotice {
            book_ids: NonEmptyVec::new(id1, vec![id2]),
            reason: BookEvictionReason::CheckpointRemoved,
        });
        assert!(manager.get(s1.session_id).is_none());
        assert!(manager.get(s2.session_id).is_none());
        assert!(manager.get(s3.session_id).is_some());

        let before_switch = manager.snapshot_token();
        manager.evict_notice(&BookEvictionNotice {
            book_ids: NonEmptyVec::singleton(id3),
            reason: BookEvictionReason::WorkspaceSwitched,
        });
        assert!(manager.get(s3.session_id).is_none());
        assert_eq!(
            manager
                .try_insert(before_switch, id3.as_uuid().to_string(), source, index)
                .err(),
            Some(InsertSessionError::LifecycleChanged)
        );
    }
}
