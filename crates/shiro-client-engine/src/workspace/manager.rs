//! Isolated client workspace identity ADT and single-owner lifecycle manager (`§1.4.1`, `Rule G-10(3)`).

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use shiro_domain::{BookId, ServerId, UserId};
use shiro_sqlite_models::{
    DrainedSqlitePath, SqliteDriverConfig, WalCheckpointReport, run_wal_checkpoint,
};
use shiro_telemetry::ClientLsmStore;

use crate::{
    ClientEngineError,
    db::{ClientReadPool, ClientWriteDb},
};

fn bound_root_dir(workspaces_root: &Path, server_id: ServerId, user_id: UserId) -> PathBuf {
    workspaces_root.join(format!("{}_{}", server_id.as_uuid(), user_id.as_uuid()))
}

fn io_err(stage: &'static str, source: std::io::Error) -> ClientEngineError {
    ClientEngineError::Io { stage, source }
}

fn ensure_workspace_dirs(state: &WorkspaceState) -> Result<(), ClientEngineError> {
    std::fs::create_dir_all(state.root_dir()).map_err(|e| io_err("workspace.create_root_dir", e))?;
    std::fs::create_dir_all(state.telemetry_lsm_dir())
        .map_err(|e| io_err("workspace.create_telemetry_dir", e))
}

async fn verify_or_bind_server_id(
    write_db: &mut ClientWriteDb,
    server_id: ServerId,
) -> Result<(), ClientEngineError> {
    let mut tx = write_db.begin_sync_write_tx().await?;
    let mut meta = tx.base_read().load_sync_meta().await?;
    match meta.server_id {
        Some(existing) if existing != server_id => {
            tx.rollback().await?;
            Err(ClientEngineError::ServerIdMismatch {
                expected: existing,
                actual: server_id,
            })
        }
        Some(_) => tx.commit().await.map_err(ClientEngineError::from),
        None => {
            meta.server_id = Some(server_id);
            tx.base_write().update_sync_meta(&meta).await?;
            tx.commit().await.map_err(ClientEngineError::from)
        }
    }
}

async fn open_with_state(
    state: WorkspaceState,
    driver_cfg: &SqliteDriverConfig,
) -> Result<WorkspaceHandle, ClientEngineError> {
    ensure_workspace_dirs(&state)?;
    let db_path = state.relational_db_path();
    let mut write_db = ClientWriteDb::open(&db_path, driver_cfg).await?;
    let drain = write_db.drain_barrier();
    let read_pool = ClientReadPool::open(&db_path, driver_cfg, drain).await?;
    if let WorkspaceState::BoundRemote { server_id, .. } = &state {
        verify_or_bind_server_id(&mut write_db, *server_id).await?;
    }
    let lsm_store = ClientLsmStore::open(&state.telemetry_lsm_dir())?;
    Ok(WorkspaceHandle {
        state,
        write_db,
        read_pool,
        lsm_store,
    })
}

/// §1.4.1 + VETO-1.1: Physically isolated workspace identity anchored by `server_id` (never by mutable endpoint URL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceState {
    UnboundLocal {
        root_dir: PathBuf,
    },
    BoundRemote {
        server_id: ServerId,
        user_id: UserId,
        root_dir: PathBuf,
    },
}

impl WorkspaceState {
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        match self {
            Self::UnboundLocal { root_dir } | Self::BoundRemote { root_dir, .. } => root_dir,
        }
    }

    #[must_use]
    pub fn relational_db_path(&self) -> PathBuf {
        self.root_dir().join("client.db")
    }

    #[must_use]
    pub fn telemetry_lsm_dir(&self) -> PathBuf {
        self.root_dir().join("telemetry")
    }

    #[must_use]
    pub const fn bound_identity(&self) -> Option<(ServerId, UserId)> {
        match self {
            Self::UnboundLocal { .. } => None,
            Self::BoundRemote {
                server_id,
                user_id,
                ..
            } => Some((*server_id, *user_id)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceClonePlan {
    pub source_root: PathBuf,
    pub target_server_id: ServerId,
    pub target_user_id: UserId,
    pub book_count: usize,
}

/// Single-owner active workspace bundle (strictly unique ownership; never duplicable).
pub struct WorkspaceHandle {
    state: WorkspaceState,
    write_db: ClientWriteDb,
    read_pool: ClientReadPool,
    lsm_store: ClientLsmStore,
}

impl WorkspaceHandle {
    pub async fn open_local(
        workspaces_root: &Path,
        driver_cfg: &SqliteDriverConfig,
    ) -> Result<Self, ClientEngineError> {
        let state = WorkspaceState::UnboundLocal {
            root_dir: workspaces_root.join("local"),
        };
        open_with_state(state, driver_cfg).await
    }

    pub async fn open_bound(
        workspaces_root: &Path,
        server_id: ServerId,
        user_id: UserId,
        driver_cfg: &SqliteDriverConfig,
    ) -> Result<Self, ClientEngineError> {
        let state = WorkspaceState::BoundRemote {
            server_id,
            user_id,
            root_dir: bound_root_dir(workspaces_root, server_id, user_id),
        };
        open_with_state(state, driver_cfg).await
    }

    #[must_use]
    pub fn state(&self) -> &WorkspaceState {
        &self.state
    }

    #[must_use]
    pub fn read_pool(&self) -> &ClientReadPool {
        &self.read_pool
    }

    pub fn write_db_mut(&mut self) -> &mut ClientWriteDb {
        &mut self.write_db
    }

    #[must_use]
    pub fn lsm_store(&self) -> &ClientLsmStore {
        &self.lsm_store
    }

    pub fn lsm_store_mut(&mut self) -> &mut ClientLsmStore {
        &mut self.lsm_store
    }

    pub fn split_handles_mut(
        &mut self,
    ) -> (
        &WorkspaceState,
        &mut ClientWriteDb,
        &ClientReadPool,
        &mut ClientLsmStore,
    ) {
        (
            &self.state,
            &mut self.write_db,
            &self.read_pool,
            &mut self.lsm_store,
        )
    }

    /// Rule G-10(3) + VETO-2.6: Drains LSM & SQLite pool/write handles, awaits barrier == 0, runs WAL checkpoint.
    pub async fn close_and_checkpoint(self) -> Result<WalCheckpointReport, ClientEngineError> {
        let Self { write_db, read_pool, lsm_store, .. } = self;
        lsm_store.close_and_drain()?;
        drop(read_pool);
        let (db_path, drain) = write_db.into_drain_barrier();
        let drained = DrainedSqlitePath::wait_drained(db_path, drain).await;
        run_wal_checkpoint(drained).await.map_err(ClientEngineError::from)
    }

    /// §1.4.1: Drains and upgrades a non-empty Local Workspace in place into `workspaces/<server_id>_<user_id>/`.
    pub async fn upgrade_local_to_bound(
        self,
        workspaces_root: &Path,
        server_id: ServerId,
        user_id: UserId,
        driver_cfg: &SqliteDriverConfig,
    ) -> Result<Self, ClientEngineError> {
        let local_dir = match &self.state {
            WorkspaceState::UnboundLocal { root_dir } => root_dir.clone(),
            WorkspaceState::BoundRemote { server_id: existing, .. } if *existing != server_id => {
                return Err(ClientEngineError::ServerIdMismatch { expected: *existing, actual: server_id });
            }
            WorkspaceState::BoundRemote { .. } => {
                return Err(io_err("workspace.upgrade_already_bound", std::io::Error::new(
                    std::io::ErrorKind::InvalidInput, "cannot upgrade an already-bound workspace",
                )));
            }
        };
        let target_dir = bound_root_dir(workspaces_root, server_id, user_id);
        if target_dir.exists() {
            return Err(io_err("workspace.upgrade_target_exists", std::io::Error::new(
                std::io::ErrorKind::AlreadyExists, "target bound workspace directory already exists",
            )));
        }
        self.close_and_checkpoint().await?;
        std::fs::create_dir_all(workspaces_root).map_err(|e| io_err("workspace.create_workspaces_root", e))?;
        std::fs::rename(&local_dir, &target_dir).map_err(|e| io_err("workspace.rename_local_to_bound", e))?;
        Self::open_bound(workspaces_root, server_id, user_id, driver_cfg).await
    }

    pub async fn plan_full_library_clone_repush(
        &self,
        target_server_id: ServerId,
        target_user_id: UserId,
    ) -> Result<WorkspaceClonePlan, ClientEngineError> {
        let mut handle = self.read_pool.checkout();
        let mut rtx = handle.begin_read_tx().await?;
        let active = rtx.select_bookshelf_cards(false).await?;
        let archived = rtx.select_bookshelf_cards(true).await?;
        rtx.finish().await?;
        let book_ids: BTreeSet<BookId> = active.into_iter().chain(archived).map(|c| c.id).collect();
        Ok(WorkspaceClonePlan {
            source_root: self.state.root_dir().to_path_buf(),
            target_server_id,
            target_user_id,
            book_count: book_ids.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroUsize, time::Duration};
    use shiro_domain::{ArchiveState, BookSnapshot, BookTitle, BookType, ContentHash, FileSize, PageCount, Timestamp};
    use shiro_protocol::{NonZeroDuration, ValidatedRuntimeConfig};
    use shiro_sync_kernel::{DomainSliceSnapshot, HlcDelta, SliceMutation, StateTransitionEffect, TombstoneDelta};
    use super::*;

    fn sample_book(id: u128, seed: u8, name: &str, archive_state: ArchiveState) -> Result<BookSnapshot, Box<dyn std::error::Error>> {
        let ts = Timestamp::from_millis(1_000);
        Ok(BookSnapshot {
            id: BookId::from_uuid(uuid::Uuid::from_u128(id)), group_id: None, file_hash: ContentHash::from_bytes([seed; 32]),
            book_type: BookType::Epub, file_size: FileSize::try_new(512)?, page_count: PageCount::new(10),
            title: BookTitle::parse(name.to_owned())?, archive_state, created_at: ts, updated_at: ts,
        })
    }

    #[tokio::test]
    async fn workspace_lifecycle_upgrade_clone_plan_and_drain_barrier() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let ws_root = dir.path().join("workspaces");
        let dcfg = SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_secs(2))?,
            read_pool_max_connections: NonZeroUsize::new(2).ok_or("pool size")?,
        };
        let rcfg = ValidatedRuntimeConfig::recommended_defaults(NonZeroUsize::new(16).ok_or("cols")?)?;
        let (srv_a, srv_b) = (ServerId::from_uuid(uuid::Uuid::from_u128(1)), ServerId::from_uuid(uuid::Uuid::from_u128(2)));
        let user_1 = UserId::from_uuid(uuid::Uuid::from_u128(10));

        let mut local = WorkspaceHandle::open_local(&ws_root, &dcfg).await?;
        let archived = ArchiveState::Archived { archived_at: Timestamp::from_millis(2_000) };
        let seed = SliceMutation {
            upsert_books: vec![sample_book(1, 1, "ActiveBook", ArchiveState::Active)?, sample_book(2, 2, "ArchivedBook", archived)?],
            ..Default::default()
        };
        let eff = StateTransitionEffect { slice_delta: Some(seed), hlc_delta: HlcDelta::default(), tombstone_delta: TombstoneDelta::default() };
        let mut tx = local.write_db_mut().begin_local_write_tx().await?;
        tx.work_write().apply_work_slice_mutation_four_phase(&DomainSliceSnapshot::default(), &eff, &rcfg).await?;
        tx.commit().await?;
        assert_eq!(local.plan_full_library_clone_repush(srv_b, user_1).await?.book_count, 2);

        let bound = local.upgrade_local_to_bound(&ws_root, srv_a, user_1, &dcfg).await?;
        assert!(!ws_root.join("local").join("client.db").exists());
        assert_eq!(bound.state().root_dir(), ws_root.join(format!("{}_{}", srv_a.as_uuid(), user_1.as_uuid())));
        assert_eq!(bound.plan_full_library_clone_repush(srv_b, user_1).await?.book_count, 2);

        let pool_clone = bound.read_pool().clone();
        let ((tx_ready, rx_ready), (tx_drop, rx_drop)) = (tokio::sync::oneshot::channel(), tokio::sync::oneshot::channel());
        let reader = tokio::spawn(async move {
            let mut rh = pool_clone.checkout();
            let rtx = rh.begin_read_tx().await?;
            tx_ready.send(()).map_err(|()| "ready")?;
            rx_drop.await?;
            rtx.finish().await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });
        rx_ready.await?;
        let close_task = tokio::spawn(async move { bound.close_and_checkpoint().await });
        tokio::task::yield_now().await;
        tx_drop.send(()).map_err(|()| "drop")?;
        reader.await?.map_err(|e| e.to_string())?;
        assert_eq!(close_task.await??.busy, 0);

        let same_bound = WorkspaceHandle::open_bound(&ws_root, srv_a, user_1, &dcfg).await?;
        assert!(same_bound.upgrade_local_to_bound(&ws_root, srv_a, user_1, &dcfg).await.is_err());

        let mut reopened = WorkspaceHandle::open_bound(&ws_root, srv_a, user_1, &dcfg).await?;
        let mut stx = reopened.write_db_mut().begin_sync_write_tx().await?;
        let mut meta = stx.base_read().load_sync_meta().await?;
        assert_eq!(meta.server_id, Some(srv_a));
        meta.server_id = Some(srv_b);
        stx.base_write().update_sync_meta(&meta).await?;
        stx.commit().await?;
        assert!(matches!(reopened.upgrade_local_to_bound(&ws_root, srv_b, user_1, &dcfg).await, Err(ClientEngineError::ServerIdMismatch { expected, actual }) if expected == srv_a && actual == srv_b));
        assert!(matches!(WorkspaceHandle::open_bound(&ws_root, srv_a, user_1, &dcfg).await, Err(ClientEngineError::ServerIdMismatch { expected, actual }) if expected == srv_b && actual == srv_a));
        Ok(())
    }
}
