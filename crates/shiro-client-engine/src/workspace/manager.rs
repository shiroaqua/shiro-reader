//! Isolated client workspace identity ADT and single-owner lifecycle manager (`§1.4.1`, `Rule G-10(3)`).

use std::path::{Path, PathBuf};

use shiro_domain::{ServerId, UserId};
use shiro_sqlite_models::{SqliteDriverConfig, WalCheckpointReport};
use shiro_telemetry::ClientLsmStore;

use crate::{
    ClientEngineError,
    db::{ClientReadPool, ClientWriteDb},
};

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
        let _ = (workspaces_root, driver_cfg);
        todo!()
    }

    pub async fn open_bound(
        workspaces_root: &Path,
        server_id: ServerId,
        user_id: UserId,
        driver_cfg: &SqliteDriverConfig,
    ) -> Result<Self, ClientEngineError> {
        let _ = (workspaces_root, server_id, user_id, driver_cfg);
        todo!()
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
        let Self {
            state,
            write_db,
            read_pool,
            lsm_store,
        } = self;
        let _ = (state, write_db, read_pool, lsm_store);
        todo!()
    }

    /// §1.4.1: Drains and upgrades a non-empty Local Workspace in place into `workspaces/<server_id>_<user_id>/`.
    pub async fn upgrade_local_to_bound(
        self,
        workspaces_root: &Path,
        server_id: ServerId,
        user_id: UserId,
        driver_cfg: &SqliteDriverConfig,
    ) -> Result<Self, ClientEngineError> {
        let _ = (self, workspaces_root, server_id, user_id, driver_cfg);
        todo!()
    }

    pub async fn plan_full_library_clone_repush(
        &self,
        target_server_id: ServerId,
        target_user_id: UserId,
    ) -> Result<WorkspaceClonePlan, ClientEngineError> {
        let _ = (self, target_server_id, target_user_id);
        todo!()
    }
}
