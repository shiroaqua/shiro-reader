#[cfg(test)]
mod tests {
    use std::{num::{NonZeroU32, NonZeroUsize}, sync::Arc, time::Duration};
    use shiro_crypto::{Argon2Params, hash_password, verify_password};
    use shiro_domain::{ContentHash, DeviceId, ServerId, SessionId, Timestamp, UserId, UserName};
    use shiro_protocol::NonZeroDuration;
    use shiro_sqlite_models::{
        ConnectionDrainBarrier, DrainedSqlitePath, SqliteDriverConfig, run_wal_checkpoint,
    };
    use tempfile::TempDir;
    use uuid::Uuid;
    use crate::db::identity_db::{AuthSessionView, IdentityReadPool, IdentityWriteDb};

    fn u(n: u128) -> Uuid { Uuid::from_u128(0x0192_0000_0000_7000_8000_0000_0000_0000u128 | n) }

    #[tokio::test]
    async fn identity_db_server_id_anchor_argon2_user_session_rotation_revocation_and_drain() {
        let tmp = TempDir::new().unwrap();
        let db_path = tmp.path().join("identity.db");
        let cfg = SqliteDriverConfig {
            busy_timeout: NonZeroDuration::try_new(Duration::from_millis(2_000)).unwrap(),
            read_pool_max_connections: NonZeroUsize::new(2).unwrap(),
        };
        let argon2 = Argon2Params {
            memory_kib: NonZeroU32::new(1024).unwrap(),
            iterations: NonZeroU32::new(1).unwrap(),
            parallelism: NonZeroU32::new(1).unwrap(),
        };

        let mut wdb = IdentityWriteDb::open(&db_path, &cfg).await.unwrap();
        let cand1 = ServerId::from_uuid(u(1));
        let cand2 = ServerId::from_uuid(u(2));
        let now = Timestamp::from_millis(1_700_000_000_000);

        // First ensure_server_id creates singleton; second call MUST return original ServerId!
        let sys1 = {
            let mut tx = wdb.begin_identity_tx().await.unwrap();
            let v = tx.ensure_server_id(cand1, now).await.unwrap();
            tx.commit().await.unwrap();
            v
        };
        assert_eq!(sys1.server_id, cand1);
        let sys2 = {
            let mut tx = wdb.begin_identity_tx().await.unwrap();
            let v = tx.ensure_server_id(cand2, Timestamp::from_millis(1_700_000_001_000)).await.unwrap();
            tx.commit().await.unwrap();
            v
        };
        assert_eq!(sys2.server_id, cand1);

        // Insert Argon2id user & AuthSession, then rotate refresh token hash and revoke session.
        let uid = UserId::from_uuid(u(10));
        let uname = UserName::parse("alice".into()).unwrap();
        let phc = hash_password("correct-horse-battery-staple", &argon2).unwrap();
        let sid = SessionId::from_uuid(u(20));
        let did = DeviceId::from_uuid(u(21));
        let h_old = ContentHash::from_bytes([0xAA; 32]);
        let h_new = ContentHash::from_bytes([0xBB; 32]);

        {
            let mut tx = wdb.begin_identity_tx().await.unwrap();
            tx.insert_user(uid, &uname, &phc, now).await.unwrap();
            tx.create_session(&AuthSessionView {
                session_id: sid, user_id: uid, device_id: did,
                refresh_token_hash: h_old,
                expires_at: Timestamp::from_millis(1_700_086_400_000),
                revoked_at: None,
            }, now).await.unwrap();
            tx.commit().await.unwrap();
        }

        // Verify IdentityWriteTx::rollback atomically discards inserted user & session.
        let uid_rb = UserId::from_uuid(u(30));
        let uname_rb = UserName::parse("rolled_back_user".into()).unwrap();
        let sid_rb = SessionId::from_uuid(u(31));
        let h_rb = ContentHash::from_bytes([0xCC; 32]);
        {
            let mut tx = wdb.begin_identity_tx().await.unwrap();
            tx.insert_user(uid_rb, &uname_rb, &phc, now).await.unwrap();
            tx.create_session(&AuthSessionView {
                session_id: sid_rb, user_id: uid_rb, device_id: did,
                refresh_token_hash: h_rb,
                expires_at: Timestamp::from_millis(1_700_086_400_000),
                revoked_at: None,
            }, now).await.unwrap();
            tx.rollback().await.unwrap();
        }

        let ro_barrier = ConnectionDrainBarrier::new();
        let rpool = IdentityReadPool::open(&db_path, &cfg, Arc::clone(&ro_barrier)).await.unwrap();
        {
            let mut rh = rpool.checkout();
            let mut rtx = rh.begin_read_tx().await.unwrap();
            assert_eq!(rtx.find_system_identity().await.unwrap().unwrap().server_id, cand1);
            let uview = rtx.find_user_by_username(&uname).await.unwrap().unwrap();
            assert_eq!(uview.user_id, uid);
            verify_password("correct-horse-battery-staple", &uview.password_hash).unwrap();
            assert!(verify_password("wrong-password", &uview.password_hash).is_err());
            assert_eq!(rtx.find_session_by_refresh_hash(h_old).await.unwrap().unwrap().session_id, sid);
            assert!(rtx.find_user_by_username(&uname_rb).await.unwrap().is_none(), "rolled-back user must not persist");
            assert!(rtx.find_session_by_refresh_hash(h_rb).await.unwrap().is_none(), "rolled-back session must not persist");
            rtx.finish().await.unwrap();
        }

        // Rotate refresh hash and revoke session.
        {
            let mut tx = wdb.begin_identity_tx().await.unwrap();
            tx.rotate_session_refresh(sid, h_new, Timestamp::from_millis(1_700_172_800_000)).await.unwrap();
            assert!(tx.revoke_session(sid, Timestamp::from_millis(1_700_000_500_000)).await.unwrap());
            tx.commit().await.unwrap();
        }
        {
            let mut rh = rpool.checkout();
            let mut rtx = rh.begin_read_tx().await.unwrap();
            assert!(rtx.find_session_by_refresh_hash(h_old).await.unwrap().is_none());
            let sess = rtx.find_session_by_refresh_hash(h_new).await.unwrap().unwrap();
            assert_eq!(sess.revoked_at, Some(Timestamp::from_millis(1_700_000_500_000)));
            rtx.finish().await.unwrap();
        }

        drop(rpool);
        ro_barrier.wait_zero().await;
        let (path, w_barrier) = wdb.into_drain_barrier();
        let drained = DrainedSqlitePath::wait_drained(path, w_barrier).await;
        let report = run_wal_checkpoint(drained).await.unwrap();
        assert_eq!(report.busy, 0);
    }
}
