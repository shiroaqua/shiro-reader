//! Single-owner `identity.db` authentication actor and bounded channel handle.

use std::{sync::Arc, time::{SystemTime, UNIX_EPOCH}};

use rand::distr::{Alphanumeric, SampleString};
use shiro_crypto::AccessTokenClaims;
use shiro_domain::{ChainHash, CommandId, ContentHash, DeviceId, ServerId, SessionId, Timestamp, UserId, UserName};
use shiro_protocol::{AuthTokenPairDto, LoginRequestDto, LogoutRequestDto, NonZeroDuration, RefreshTokenRequestDto};
use shiro_sqlite_models::{DrainedSqlitePath, WalCheckpointReport, run_wal_checkpoint};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::{
    ServerError, ServerRuntimeConfig,
    db::identity_db::{AuthSessionView, IdentityReadPool, IdentityWriteDb},
};

const ACTOR_NAME: &str = "identity_auth_actor";
const REFRESH_HASH_DOMAIN_SEED: [u8; 32] = *b"shiro-refresh-token-hash-v1\0\0\0\0\0";
const DEFAULT_USERNAME: &str = "shiro";
const DEFAULT_DEBUG_PASSWORD: &str = "nya";
const RANDOM_PASSWORD_LEN: usize = 24;

#[derive(Debug)]
enum IdentityAuthMsg {
    EnsureServerId { reply: oneshot::Sender<Result<ServerId, ServerError>> },
    EnsureDefaultUser { reply: oneshot::Sender<Result<bool, ServerError>> },
    Login { req: LoginRequestDto, reply: oneshot::Sender<Result<AuthTokenPairDto, ServerError>> },
    Refresh { req: RefreshTokenRequestDto, reply: oneshot::Sender<Result<AuthTokenPairDto, ServerError>> },
    Logout { user_id: UserId, req: LogoutRequestDto, reply: oneshot::Sender<Result<(), ServerError>> },
    Shutdown { reply: oneshot::Sender<Result<WalCheckpointReport, ServerError>> },
}

/// Single-owner `identity.db` authentication actor (non-clonable; message-passing only).
pub struct IdentityAuthActor {
    rx: mpsc::Receiver<IdentityAuthMsg>,
    write_db: IdentityWriteDb,
    read_pool: IdentityReadPool,
    config: Arc<ServerRuntimeConfig>,
}

/// Cheaply clonable bounded-channel handle for dispatching requests to [`IdentityAuthActor`].
#[derive(Debug, Clone)]
pub struct IdentityAuthHandle {
    tx: mpsc::Sender<IdentityAuthMsg>,
}

fn unauthorized(detail: &'static str) -> ServerError { ServerError::Unauthorized { detail } }

fn internal_io(stage: &'static str, detail: impl Into<String>) -> ServerError {
    ServerError::Io { stage, source: std::io::Error::other(detail.into()) }
}

fn current_timestamp() -> Result<Timestamp, ServerError> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| internal_io("identity_clock", e.to_string()))?;
    let millis = i64::try_from(elapsed.as_millis()).map_err(|_| internal_io("identity_clock", "system clock overflow"))?;
    Ok(Timestamp::from_millis(millis))
}

fn add_ttl(now: Timestamp, ttl: NonZeroDuration) -> Result<Timestamp, ServerError> {
    let delta_ms = i64::try_from(ttl.get().as_millis()).map_err(|_| internal_io("identity_ttl", "ttl overflow"))?;
    let exp_ms = now.as_millis().checked_add(delta_ms).ok_or_else(|| internal_io("identity_ttl", "expiry overflow"))?;
    Ok(Timestamp::from_millis(exp_ms))
}

fn derive_refresh_hash(raw_token: &str) -> ContentHash {
    let digest = shiro_crypto::compute_chain_step_bytes(
        ChainHash::from_bytes(REFRESH_HASH_DOMAIN_SEED),
        0u64.to_be_bytes(),
        CommandId::from_uuid(Uuid::from_u128(1)),
        raw_token.as_bytes(),
    );
    ContentHash::from_bytes(*digest.as_bytes())
}

fn generate_refresh_token() -> String {
    format!("{}{}", Uuid::now_v7().simple(), Uuid::now_v7().simple())
}


fn send_reply<T>(reply: oneshot::Sender<T>, value: T, op: &'static str) {
    if reply.send(value).is_err() {
        tracing::debug!(operation = op, "identity auth actor caller dropped response channel");
    }
}

fn issue_tokens(
    config: &ServerRuntimeConfig,
    server_id: ServerId,
    user_id: UserId,
    device_id: DeviceId,
    session_id: SessionId,
    now: Timestamp,
) -> Result<(ContentHash, AuthTokenPairDto), ServerError> {
    let access_expires_at = add_ttl(now, config.access_token_ttl)?;
    let refresh_expires_at = add_ttl(now, config.refresh_token_ttl)?;
    let refresh_token = generate_refresh_token();
    let refresh_hash = derive_refresh_hash(&refresh_token);
    let claims = AccessTokenClaims { server_id, user_id, device_id, session_id, issued_at: now, expires_at: access_expires_at };
    let access_token = shiro_crypto::sign_access_jwt(&claims, &config.jwt_signing_key)?;
    Ok((
        refresh_hash,
        AuthTokenPairDto { server_id, user_id, session_id, access_token, access_expires_at, refresh_token, refresh_expires_at },
    ))
}

impl IdentityAuthActor {
    /// Opens `identity.db` handles and constructs the actor paired with its bounded handle.
    pub async fn open_and_channel(
        config: Arc<ServerRuntimeConfig>,
    ) -> Result<(Self, IdentityAuthHandle), ServerError> {
        let db_path = config.identity_db_path();
        let write_db = IdentityWriteDb::open(&db_path, &config.sqlite_driver).await?;
        let drain = write_db.drain_barrier();
        let read_pool = IdentityReadPool::open(&db_path, &config.sqlite_driver, drain).await?;
        let (tx, rx) = mpsc::channel::<IdentityAuthMsg>(config.actor_mailbox_capacity.get());
        Ok((Self { rx, write_db, read_pool, config }, IdentityAuthHandle { tx }))
    }

    /// Runs the single-owner event loop until shutdown or channel closure.
    pub async fn run(mut self) -> Result<WalCheckpointReport, ServerError> {
        while let Some(msg) = self.rx.recv().await {
            match msg {
                IdentityAuthMsg::EnsureServerId { reply } => {
                    let res = self.handle_ensure_server_id().await;
                    send_reply(reply, res, "ensure_server_id");
                }
                IdentityAuthMsg::EnsureDefaultUser { reply } => {
                    let res = self.handle_ensure_default_user().await;
                    send_reply(reply, res, "ensure_default_user");
                }
                IdentityAuthMsg::Login { req, reply } => {
                    let res = self.handle_login(req).await;
                    send_reply(reply, res, "login");
                }
                IdentityAuthMsg::Refresh { req, reply } => {
                    let res = self.handle_refresh(req).await;
                    send_reply(reply, res, "refresh");
                }
                IdentityAuthMsg::Logout { user_id, req, reply } => {
                    let res = self.handle_logout(user_id, req).await;
                    send_reply(reply, res, "logout");
                }
                IdentityAuthMsg::Shutdown { reply } => {
                    return match self.drain_and_checkpoint().await {
                        Ok(report) => { send_reply(reply, Ok(report), "shutdown"); Ok(report) }
                        Err(err) => {
                            send_reply(reply, Err(internal_io("identity_wal_checkpoint", err.to_string())), "shutdown");
                            Err(err)
                        }
                    };
                }
            }
        }
        self.drain_and_checkpoint().await
    }

    async fn handle_ensure_server_id(&mut self) -> Result<ServerId, ServerError> {
        let now = current_timestamp()?;
        let mut tx = self.write_db.begin_identity_tx().await?;
        let identity = tx.ensure_server_id(ServerId::from_uuid(Uuid::now_v7()), now).await?;
        tx.commit().await?;
        Ok(identity.server_id)
    }

    async fn handle_ensure_default_user(&mut self) -> Result<bool, ServerError> {
        let has_user = {
            let mut handle = self.read_pool.checkout();
            let mut tx = handle.begin_read_tx().await?;
            let exists = tx.has_any_user().await?;
            tx.finish().await?;
            exists
        };
        if has_user {
            return Ok(false);
        }

        let username = UserName::parse(DEFAULT_USERNAME.to_owned())?;
        let plain_password = if cfg!(debug_assertions) { DEFAULT_DEBUG_PASSWORD.to_owned() } else { Alphanumeric.sample_string(&mut rand::rng(), RANDOM_PASSWORD_LEN) };
        let argon2 = self.config.argon2;
        let password_to_hash = plain_password.clone();
        let password_hash = tokio::task::spawn_blocking(move || {
            shiro_crypto::hash_password(&password_to_hash, &argon2)
        })
        .await
        .map_err(|err| internal_io("argon2_hash", err.to_string()))??;

        let mut tx = self.write_db.begin_identity_tx().await?;
        if tx.has_any_user().await? {
            tx.rollback().await?;
            return Ok(false);
        }
        let user_id = UserId::from_uuid(Uuid::now_v7());
        let now = current_timestamp()?;
        tx.insert_user(user_id, &username, &password_hash, now).await?;
        tx.commit().await?;

        if cfg!(debug_assertions) {
            tracing::info!(
                user_id = %user_id.as_uuid(),
                username = %username.as_str(),
                password = %plain_password,
                mode = "debug",
                "initialized default user account with debug credentials"
            );
        } else {
            tracing::info!(
                user_id = %user_id.as_uuid(),
                username = %username.as_str(),
                password = %plain_password,
                mode = "release",
                "initialized default user account with generated random password"
            );
        }
        Ok(true)
    }

    async fn handle_login(&mut self, req: LoginRequestDto) -> Result<AuthTokenPairDto, ServerError> {
        let user = {
            let mut handle = self.read_pool.checkout();
            let mut tx = handle.begin_read_tx().await?;
            let found = tx.find_user_by_username(&req.username).await?;
            tx.finish().await?;
            found
        };
        let Some(user) = user else { return Err(unauthorized("invalid credentials")); };
        let (password, stored_hash) = (req.password, user.password_hash);
        let verify_res = tokio::task::spawn_blocking(move || shiro_crypto::verify_password(&password, &stored_hash))
            .await
            .map_err(|err| internal_io("argon2_verify", err.to_string()))?;
        if let Err(err) = verify_res {
            tracing::debug!(error = %err, "password verification rejected");
            return Err(unauthorized("invalid credentials"));
        }

        let now = current_timestamp()?;
        let session_id = SessionId::from_uuid(Uuid::now_v7());
        let mut tx = self.write_db.begin_identity_tx().await?;
        let identity = tx.ensure_server_id(ServerId::from_uuid(Uuid::now_v7()), now).await?;
        let (refresh_token_hash, pair) =
            issue_tokens(&self.config, identity.server_id, user.user_id, req.device_id, session_id, now)?;
        let session = AuthSessionView {
            session_id,
            user_id: user.user_id,
            device_id: req.device_id,
            refresh_token_hash,
            expires_at: pair.refresh_expires_at,
            revoked_at: None,
        };
        tx.create_session(&session, now).await?;
        tx.commit().await?;
        Ok(pair)
    }

    async fn handle_refresh(&mut self, req: RefreshTokenRequestDto) -> Result<AuthTokenPairDto, ServerError> {
        let now = current_timestamp()?;
        let hash = derive_refresh_hash(&req.refresh_token);
        let session = {
            let mut handle = self.read_pool.checkout();
            let mut tx = handle.begin_read_tx().await?;
            let found = tx.find_session_by_refresh_hash(hash).await?;
            tx.finish().await?;
            found
        };
        let Some(session) = session else { return Err(unauthorized("invalid refresh token")); };
        if session.revoked_at.is_some() || session.expires_at <= now || session.device_id != req.device_id {
            return Err(unauthorized("refresh token rejected"));
        }

        let mut tx = self.write_db.begin_identity_tx().await?;
        let identity = tx.ensure_server_id(ServerId::from_uuid(Uuid::now_v7()), now).await?;
        let (new_hash, pair) =
            issue_tokens(&self.config, identity.server_id, session.user_id, session.device_id, session.session_id, now)?;
        tx.rotate_session_refresh(session.session_id, new_hash, pair.refresh_expires_at).await?;
        tx.commit().await?;
        Ok(pair)
    }

    async fn handle_logout(&mut self, user_id: UserId, req: LogoutRequestDto) -> Result<(), ServerError> {
        let now = current_timestamp()?;
        let mut tx = self.write_db.begin_identity_tx().await?;
        match tx.session_owner(req.session_id).await? {
            Some(owner) if owner != user_id => {
                tx.rollback().await?;
                return Err(unauthorized("session does not belong to user"));
            }
            Some(_) => {
                tx.revoke_session(req.session_id, now).await?;
                tx.commit().await?;
            }
            None => tx.rollback().await?,
        }
        Ok(())
    }

    async fn drain_and_checkpoint(self) -> Result<WalCheckpointReport, ServerError> {
        let Self { rx, write_db, read_pool, config } = self;
        drop((rx, config, read_pool));
        let (db_path, drain) = write_db.into_drain_barrier();
        let drained = DrainedSqlitePath::wait_drained(db_path, drain).await;
        Ok(run_wal_checkpoint(drained).await?)
    }
}

impl IdentityAuthHandle {
    async fn request<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T, ServerError>>) -> IdentityAuthMsg,
    ) -> Result<T, ServerError> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(build(reply)).await.map_err(|_| ServerError::ActorChannelClosed { actor: ACTOR_NAME })?;
        rx.await.map_err(|_| ServerError::ActorChannelClosed { actor: ACTOR_NAME })?
    }

    pub async fn ensure_server_id(&self) -> Result<ServerId, ServerError> {
        self.request(|reply| IdentityAuthMsg::EnsureServerId { reply }).await
    }

    pub async fn ensure_default_user(&self) -> Result<bool, ServerError> {
        self.request(|reply| IdentityAuthMsg::EnsureDefaultUser { reply }).await
    }

    pub async fn login(&self, req: LoginRequestDto) -> Result<AuthTokenPairDto, ServerError> {
        self.request(|reply| IdentityAuthMsg::Login { req, reply }).await
    }

    pub async fn refresh(&self, req: RefreshTokenRequestDto) -> Result<AuthTokenPairDto, ServerError> {
        self.request(|reply| IdentityAuthMsg::Refresh { req, reply }).await
    }

    pub async fn logout(&self, user_id: UserId, req: LogoutRequestDto) -> Result<(), ServerError> {
        self.request(|reply| IdentityAuthMsg::Logout { user_id, req, reply }).await
    }

    pub async fn shutdown(&self) -> Result<WalCheckpointReport, ServerError> {
        self.request(|reply| IdentityAuthMsg::Shutdown { reply }).await
    }
}
