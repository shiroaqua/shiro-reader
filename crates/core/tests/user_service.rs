use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use jiff::Timestamp;
use shiro_core::{
    application::identity::{
        authentication::{
            errors::AuthenticationApplicationError, queries::VerifyAccessTokenQuery,
            service::AuthenticationQueryService,
        },
        crypto::errors::CryptoApplicationError,
        errors::IdentityApplicationError,
        ports::{
            IdentityCrypto, UserLibraryProvisioner, UserRepository, UserRepositoryError,
            UserSession, UserTransaction,
        },
        user::{
            commands::{
                ChangeUserPasswordCommand, RegisterUserCommand, UnregisterUserCommand,
            },
            errors::UserApplicationError,
            queries::GetUsersQuery,
            service::{UserCommandService, UserQueryService},
        },
    },
    domain::identity::user::{
        entity::{User, UserChange},
        value_objects::{UserId, UserName, UserPasswordHash},
    },
    infrastructure::db::{
        models::{AuthAccessTokenRecord, AuthSessionRecord, UserRecord},
        scalars::DbTimestamp,
    },
};
use uuid::Uuid;

const VALID_HASH_1: &str =
    "$argon2id$v=19$m=1024,t=1,p=1$c2FsdHNhbHRzYWx0$YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE";

#[derive(Clone)]
struct MockUserRepository {
    users: Arc<Mutex<Vec<User>>>,
    create_error: Arc<Mutex<Option<UserRepositoryError>>>,
}

impl Default for MockUserRepository {
    fn default() -> Self {
        Self {
            users: Arc::new(Mutex::new(Vec::new())),
            create_error: Arc::new(Mutex::new(None)),
        }
    }
}

impl UserRepository for MockUserRepository {
    type Session = MockUserSession;

    fn session(&self) -> Self::Session {
        MockUserSession {
            users: Arc::clone(&self.users),
        }
    }

    async fn create(&self, user: User) -> Result<User, UserRepositoryError> {
        if let Some(err) = self.create_error.lock().unwrap().take() {
            return Err(err);
        }
        self.users.lock().unwrap().push(user.clone());
        Ok(user)
    }

    async fn delete_by_id(&self, id: &UserId) -> Result<(), UserRepositoryError> {
        let mut users = self.users.lock().unwrap();
        let Some(pos) = users.iter().position(|user| user.id() == id) else {
            return Err(UserRepositoryError::NotFound);
        };
        users.swap_remove(pos);
        Ok(())
    }

    async fn find_by_name(&self, name: UserName) -> Result<Option<User>, UserRepositoryError> {
        Ok(self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|user| user.name() == &name)
            .cloned())
    }
}

struct MockUserSession {
    users: Arc<Mutex<Vec<User>>>,
}

impl UserSession for MockUserSession {
    type Tx<'a> = MockUserTransaction;

    async fn begin_transaction(&mut self) -> Result<Self::Tx<'_>, UserRepositoryError> {
        Ok(MockUserTransaction {
            users: Arc::clone(&self.users),
        })
    }
}

struct MockUserTransaction {
    users: Arc<Mutex<Vec<User>>>,
}

impl UserTransaction for MockUserTransaction {
    async fn find_by_id(&mut self, id: &UserId) -> Result<User, UserRepositoryError> {
        self.users
            .lock()
            .unwrap()
            .iter()
            .find(|user| user.id() == id)
            .cloned()
            .ok_or(UserRepositoryError::NotFound)
    }

    async fn apply_user_change(
        &mut self,
        _change: UserChange<'_>,
    ) -> Result<(), UserRepositoryError> {
        Ok(())
    }

    async fn commit(self) -> Result<(), UserRepositoryError> {
        Ok(())
    }
}

#[derive(Default)]
struct MockProvisioner {
    fail_provision: AtomicBool,
    fail_remove: AtomicBool,
    provisioned: Mutex<Vec<String>>,
    removed: Mutex<Vec<String>>,
    cleaned_up: Mutex<Vec<String>>,
}

impl UserLibraryProvisioner for MockProvisioner {
    async fn provision_library(&self, user_id: &str) -> anyhow::Result<()> {
        if self.fail_provision.load(Ordering::SeqCst) {
            anyhow::bail!("provision disk full");
        }
        self.provisioned.lock().unwrap().push(user_id.to_owned());
        Ok(())
    }

    async fn remove_library(&self, user_id: &str) -> anyhow::Result<()> {
        self.removed.lock().unwrap().push(user_id.to_owned());
        if self.fail_remove.load(Ordering::SeqCst) {
            anyhow::bail!("remove permission denied");
        }
        Ok(())
    }

    fn cleanup_failed_provision(&self, user_id: &str) -> anyhow::Result<()> {
        self.cleaned_up.lock().unwrap().push(user_id.to_owned());
        Ok(())
    }
}

struct MockCrypto {
    hash_result: Mutex<String>,
    verified_user_id: Mutex<Option<String>>,
}

impl MockCrypto {
    fn returning(hash: &str) -> Self {
        Self {
            hash_result: Mutex::new(hash.to_owned()),
            verified_user_id: Mutex::new(Some(String::new())),
        }
    }

    fn verifying_user(user_id: Option<&str>) -> Self {
        Self {
            hash_result: Mutex::new(VALID_HASH_1.to_owned()),
            verified_user_id: Mutex::new(user_id.map(str::to_owned)),
        }
    }
}

impl IdentityCrypto for MockCrypto {
    fn hash_password(&self, _plaintext: &str) -> Result<String, CryptoApplicationError> {
        Ok(self.hash_result.lock().unwrap().clone())
    }

    fn verify_password(
        &self,
        _plaintext: &str,
        _stored_hash: &str,
    ) -> Result<bool, CryptoApplicationError> {
        Ok(true)
    }

    fn issue_access_token(&self, _user_id: String) -> Result<String, CryptoApplicationError> {
        Ok("access".into())
    }

    fn issue_refresh_token(&self, _user_id: String) -> Result<String, CryptoApplicationError> {
        Ok("refresh".into())
    }

    fn verify_access_token(&self, _token: &str) -> Result<String, CryptoApplicationError> {
        self.verified_user_id
            .lock()
            .unwrap()
            .clone()
            .ok_or(CryptoApplicationError::InvalidToken)
    }

    fn verify_refresh_token(&self, _token: &str) -> Result<String, CryptoApplicationError> {
        Ok(String::new())
    }
}

async fn setup_identity_db() -> toasty::Db {
    let db = toasty::Db::builder()
        .models(toasty::models!(
            UserRecord,
            AuthSessionRecord,
            AuthAccessTokenRecord
        ))
        .max_pool_size(1)
        .build(toasty_driver_sqlite::Sqlite::in_memory())
        .await
        .unwrap();
    db.push_schema().await.unwrap();
    db
}

#[tokio::test]
async fn register_compensates_provisioned_library_when_repository_create_fails() {
    let repo = MockUserRepository::default();
    *repo.create_error.lock().unwrap() = Some(UserRepositoryError::NameConflict);
    let provisioner = Arc::new(MockProvisioner::default());
    let crypto = Arc::new(MockCrypto::returning(VALID_HASH_1));
    let service = UserCommandService::new(repo.clone(), Arc::clone(&provisioner), crypto);

    let err = service
        .register_user(RegisterUserCommand::new("Alice".into(), "pw".into()))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        IdentityApplicationError::User(UserApplicationError::NameConflict)
    ));
    let provisioned = provisioner.provisioned.lock().unwrap().clone();
    let removed = provisioner.removed.lock().unwrap().clone();
    assert_eq!(provisioned.len(), 1);
    assert_eq!(removed, provisioned);
}

#[tokio::test]
async fn register_reports_cleanup_context_when_both_create_and_remove_fail() {
    let repo = MockUserRepository::default();
    *repo.create_error.lock().unwrap() = Some(UserRepositoryError::NameConflict);
    let provisioner = Arc::new(MockProvisioner::default());
    provisioner.fail_remove.store(true, Ordering::SeqCst);
    let crypto = Arc::new(MockCrypto::returning(VALID_HASH_1));
    let service = UserCommandService::new(repo, Arc::clone(&provisioner), crypto);

    let err = service
        .register_user(RegisterUserCommand::new("Alice".into(), "pw".into()))
        .await
        .unwrap_err();
    match err {
        IdentityApplicationError::User(UserApplicationError::Storage(inner)) => {
            let msg = format!("{inner:#}");
            assert!(msg.contains("failed to clean up registration"), "{msg}");
            assert!(msg.contains("remove permission denied"), "{msg}");
        }
        other => panic!("expected storage error, got {other:?}"),
    }
}

#[tokio::test]
async fn register_cleans_up_failed_provision_when_provisioning_fails() {
    let repo = MockUserRepository::default();
    let provisioner = Arc::new(MockProvisioner::default());
    provisioner.fail_provision.store(true, Ordering::SeqCst);
    let crypto = Arc::new(MockCrypto::returning(VALID_HASH_1));
    let service = UserCommandService::new(repo, Arc::clone(&provisioner), crypto);

    let err = service
        .register_user(RegisterUserCommand::new("Alice".into(), "pw".into()))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        IdentityApplicationError::User(UserApplicationError::Storage(_))
    ));
    assert_eq!(provisioner.cleaned_up.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn unregister_deletes_by_id_and_removes_library_or_returns_not_found() {
    let repo = MockUserRepository::default();
    let user = User::new(
        UserId::from_uuid(Uuid::now_v7()),
        UserName::parse("Alice").unwrap(),
        UserPasswordHash::parse(VALID_HASH_1).unwrap(),
    );
    let user_id = user.id().to_string();
    repo.users.lock().unwrap().push(user);

    let provisioner = Arc::new(MockProvisioner::default());
    let crypto = Arc::new(MockCrypto::returning(VALID_HASH_1));
    let service = UserCommandService::new(repo.clone(), Arc::clone(&provisioner), crypto);

    service
        .unregister_user(UnregisterUserCommand {
            id: user_id.clone(),
        })
        .await
        .unwrap();
    assert!(repo.users.lock().unwrap().is_empty());
    assert_eq!(provisioner.removed.lock().unwrap().as_slice(), &[user_id]);

    let missing_err = service
        .unregister_user(UnregisterUserCommand {
            id: UserId::from_uuid(Uuid::now_v7()).to_string(),
        })
        .await
        .unwrap_err();
    assert!(matches!(
        missing_err,
        IdentityApplicationError::User(UserApplicationError::NotFound)
    ));
    assert_eq!(provisioner.removed.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn invalid_or_unchanged_password_hash_maps_to_user_application_errors() {
    let repo = MockUserRepository::default();
    let user = User::new(
        UserId::from_uuid(Uuid::now_v7()),
        UserName::parse("Alice").unwrap(),
        UserPasswordHash::parse(VALID_HASH_1).unwrap(),
    );
    let user_id = user.id().to_string();
    repo.users.lock().unwrap().push(user);

    let provisioner = Arc::new(MockProvisioner::default());
    let bad_crypto = Arc::new(MockCrypto::returning("not-a-valid-phc"));
    let bad_service = UserCommandService::new(repo.clone(), Arc::clone(&provisioner), bad_crypto);

    let reg_err = bad_service
        .register_user(RegisterUserCommand::new("Bob".into(), "pw".into()))
        .await
        .unwrap_err();
    assert!(matches!(
        reg_err,
        IdentityApplicationError::User(UserApplicationError::InvalidPasswordHash)
    ));

    let change_bad = bad_service
        .change_user_password(ChangeUserPasswordCommand {
            id: user_id.clone(),
            password: "pw".into(),
        })
        .await
        .unwrap_err();
    assert!(matches!(
        change_bad,
        IdentityApplicationError::User(UserApplicationError::InvalidPasswordHash)
    ));

    // Same hash returned as current stored hash -> PasswordHashUnchanged.
    let same_crypto = Arc::new(MockCrypto::returning(VALID_HASH_1));
    let same_service = UserCommandService::new(repo, provisioner, same_crypto);
    let unchanged = same_service
        .change_user_password(ChangeUserPasswordCommand {
            id: user_id,
            password: "pw".into(),
        })
        .await
        .unwrap_err();
    assert!(matches!(
        unchanged,
        IdentityApplicationError::User(UserApplicationError::PasswordHashUnchanged)
    ));
}

#[tokio::test]
async fn get_users_filters_by_ids_without_hydrating_password_hash_and_rejects_invalid_id() {
    let mut db = setup_identity_db().await;
    let now = DbTimestamp(Timestamp::now());
    let alice_uuid = Uuid::new_v4();
    let bob_uuid = Uuid::new_v4();

    UserRecord {
        id: alice_uuid,
        name: "Alice".into(),
        password_hash: VALID_HASH_1.into(),
        created_at: now,
        updated_at: now,
    }
    .into_create()
    .exec(&mut db)
    .await
    .unwrap();

    // Seed non-PHC password_hash to verify UserQueryService projects only non-secret columns
    // and never validates or hydrates the User aggregate on read paths.
    UserRecord {
        id: bob_uuid,
        name: "Bob".into(),
        password_hash: "unprojected-non-phc-password-hash".into(),
        created_at: now,
        updated_at: now,
    }
    .into_create()
    .exec(&mut db)
    .await
    .unwrap();

    let service = UserQueryService::new(db);
    let alice_id = alice_uuid.to_string();
    let bob_id = bob_uuid.to_string();

    let all = service
        .get_users(GetUsersQuery { ids: vec![] })
        .await
        .unwrap();
    assert_eq!(all.len(), 2);

    let filtered = service
        .get_users(GetUsersQuery {
            ids: vec![bob_id.clone()],
        })
        .await
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, bob_id);
    assert_eq!(filtered[0].name, "Bob");

    let mut both = service
        .get_users(GetUsersQuery {
            ids: vec![alice_id, bob_id],
        })
        .await
        .unwrap();
    both.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(both.len(), 2);

    let err = service
        .get_users(GetUsersQuery {
            ids: vec!["not-a-uuid".into()],
        })
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        IdentityApplicationError::User(UserApplicationError::InvalidId)
    ));
}

#[tokio::test]
async fn verify_access_token_checks_crypto_and_persisted_token_hash() {
    let mut db = setup_identity_db().await;
    let now = DbTimestamp(Timestamp::now());
    let user_uuid = Uuid::new_v4();
    let user_id = user_uuid.to_string();
    let refresh_hash = blake3::hash(b"refresh-token-1").to_hex().to_string();
    let active_token = "active-access-token";
    let active_hash = blake3::hash(active_token.as_bytes()).to_hex().to_string();

    UserRecord {
        id: user_uuid,
        name: "Alice".into(),
        password_hash: VALID_HASH_1.into(),
        created_at: now,
        updated_at: now,
    }
    .into_create()
    .exec(&mut db)
    .await
    .unwrap();

    AuthSessionRecord {
        refresh_hash: refresh_hash.clone(),
        user_id: user_uuid,
        created_at: now,
        updated_at: now,
    }
    .into_create()
    .exec(&mut db)
    .await
    .unwrap();

    AuthAccessTokenRecord {
        access_hash: active_hash,
        refresh_hash,
        created_at: now,
        updated_at: now,
    }
    .into_create()
    .exec(&mut db)
    .await
    .unwrap();

    let valid_service = AuthenticationQueryService::new(
        db.clone(),
        Arc::new(MockCrypto::verifying_user(Some(&user_id))),
    );

    let verified = valid_service
        .verify_access_token(VerifyAccessTokenQuery {
            token: active_token.into(),
        })
        .await
        .unwrap();
    assert_eq!(verified.user_id, user_id);

    let unpersisted_err = valid_service
        .verify_access_token(VerifyAccessTokenQuery {
            token: "revoked-or-unknown-access-token".into(),
        })
        .await
        .unwrap_err();
    assert!(matches!(
        unpersisted_err,
        IdentityApplicationError::Authentication(AuthenticationApplicationError::InvalidToken)
    ));

    let invalid_jwt_service =
        AuthenticationQueryService::new(db, Arc::new(MockCrypto::verifying_user(None)));
    let jwt_err = invalid_jwt_service
        .verify_access_token(VerifyAccessTokenQuery {
            token: active_token.into(),
        })
        .await
        .unwrap_err();
    assert!(matches!(
        jwt_err,
        IdentityApplicationError::Crypto(CryptoApplicationError::InvalidToken)
    ));
}

#[tokio::test]
async fn register_user_command_generates_uuid_v7_and_accepts_external_id() {
    let generated = RegisterUserCommand::new("Generated".into(), "pw".into());
    let generated_uuid = Uuid::parse_str(generated.id()).expect("valid generated uuid");
    assert_eq!(generated_uuid.get_version(), Some(uuid::Version::SortRand));

    let repo = MockUserRepository::default();
    let provisioner = Arc::new(MockProvisioner::default());
    let crypto = Arc::new(MockCrypto::returning(VALID_HASH_1));
    let service = UserCommandService::new(repo.clone(), Arc::clone(&provisioner), crypto);

    let custom_id = Uuid::now_v7().to_string();
    service
        .register_user(RegisterUserCommand::new_with_id(
            custom_id.clone(),
            "Alice".into(),
            "pw".into(),
        ))
        .await
        .unwrap();

    assert_eq!(
        provisioner.provisioned.lock().unwrap().as_slice(),
        std::slice::from_ref(&custom_id)
    );
    {
        let users = repo.users.lock().unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].id().to_string(), custom_id);
    }

    for invalid_id in ["", "not-a-uuid"] {
        let err = service
            .register_user(RegisterUserCommand::new_with_id(
                invalid_id.into(),
                "Bob".into(),
                "pw".into(),
            ))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            IdentityApplicationError::User(UserApplicationError::InvalidId)
        ));
    }
    assert_eq!(provisioner.provisioned.lock().unwrap().len(), 1);
}

#[test]
fn user_name_parse_validates_unicode_alphanumerics_and_rejects_symbols_and_blanks() {
    use shiro_core::domain::identity::user::errors::UserDomainError;

    for valid in ["Alice", "User2026", "白水Reader42", "日本語ユーザー1"] {
        let parsed = UserName::parse(valid).unwrap();
        assert_eq!(parsed.as_str(), valid);
        assert_eq!(parsed.into_inner(), valid);
    }

    assert_eq!(
        UserName::parse("").unwrap_err(),
        UserDomainError::MissingUserName
    );

    for invalid in [
        " ",
        "Alice Bob",
        " Alice",
        "Alice ",
        "alice_1",
        "alice-1",
        "alice.1",
        "alice@shiro",
        "alice\n",
        "alice😀",
    ] {
        assert_eq!(
            UserName::parse(invalid).unwrap_err(),
            UserDomainError::InvalidUserNameFormat,
            "expected InvalidUserNameFormat for {invalid:?}"
        );
    }
}

#[tokio::test]
async fn connect_identity_migrates_idempotently_and_validates_sqlite_path_boundaries() {
    use shiro_core::infrastructure::db::pool::connect_identity;

    let dir = tempfile::tempdir().unwrap();

    // 1. Fresh path & idempotent reopen migration.
    let db_path = dir.path().join("identity.db");
    let db = connect_identity(&db_path).await.unwrap();
    drop(db);
    let reopened = connect_identity(&db_path).await.unwrap();
    drop(reopened);

    // 2. 0-byte pre-existing file is accepted and migrated.
    let empty_path = dir.path().join("empty_identity.db");
    std::fs::write(&empty_path, b"").unwrap();
    let empty_db = connect_identity(&empty_path).await.unwrap();
    drop(empty_db);

    // 3. <16-byte truncated header is rejected.
    let truncated_path = dir.path().join("truncated_identity.db");
    std::fs::write(&truncated_path, b"SQLite").unwrap();
    assert!(
        connect_identity(&truncated_path)
            .await
            .unwrap_err()
            .to_string()
            .contains("corrupted or not a valid SQLite 3 database")
    );

    // 4. Directory with same name is rejected without clobbering.
    let dir_path = dir.path().join("dir_identity.db");
    std::fs::create_dir(&dir_path).unwrap();
    assert!(
        connect_identity(&dir_path)
            .await
            .unwrap_err()
            .to_string()
            .contains("database path is not a regular file")
    );
    assert!(dir_path.is_dir());
}

#[tokio::test]
async fn sqlite_user_and_session_repositories_support_rename_authenticate_refresh_and_revoke() {
    use argon2::Params;
    use shiro_core::{
        application::identity::{
            authentication::{
                commands::{
                    AuthenticateUserCommand, RefreshAccessTokenCommand, RevokeSessionCommand,
                },
                service::AuthenticationCommandService,
            },
            user::commands::RenameUserCommand,
        },
        infrastructure::{
            crypto::CryptoService,
            db::pool::connect_identity,
            repositories::{
                session_repository::SqliteSessionRepository, user_repository::SqliteUserRepository,
            },
        },
    };

    let dir = tempfile::tempdir().unwrap();
    let db = connect_identity(&dir.path().join("identity_e2e.db"))
        .await
        .unwrap();

    let user_repo = SqliteUserRepository::new(db.clone());
    let session_repo = SqliteSessionRepository::new(db.clone());
    let provisioner = Arc::new(MockProvisioner::default());
    let crypto = Arc::new(CryptoService::new(
        Params::new(1024, 1, 1, None).unwrap(),
        b"0123456789abcdef0123456789abcdef",
        "shiro-test-issuer".into(),
        "shiro-test-audience".into(),
        3600,
        86400,
        5,
    ));

    let user_cmd = UserCommandService::new(
        user_repo.clone(),
        Arc::clone(&provisioner),
        Arc::clone(&crypto),
    );
    let user_query = UserQueryService::new(db.clone());
    let auth_cmd =
        AuthenticationCommandService::new(user_repo.clone(), session_repo, Arc::clone(&crypto));
    let auth_query = AuthenticationQueryService::new(db, Arc::clone(&crypto));

    let alice_id = Uuid::now_v7().to_string();
    let bob_id = Uuid::now_v7().to_string();
    user_cmd
        .register_user(RegisterUserCommand::new_with_id(
            alice_id.clone(),
            "Alice".into(),
            "correct-horse-battery".into(),
        ))
        .await
        .unwrap();
    user_cmd
        .register_user(RegisterUserCommand::new_with_id(
            bob_id.clone(),
            "Bob".into(),
            "bob-secret".into(),
        ))
        .await
        .unwrap();

    // Duplicate registration hits SQLite unique constraint on users.name and compensates provisioned dir.
    assert!(matches!(
        user_cmd
            .register_user(RegisterUserCommand::new("Alice".into(), "other".into()))
            .await,
        Err(IdentityApplicationError::User(
            UserApplicationError::NameConflict
        ))
    ));

    // UserCommandService::rename_user error branches & success against SqliteUserRepository.
    assert!(matches!(
        user_cmd
            .rename_user(RenameUserCommand {
                id: "bad-id".into(),
                name: "Alice2".into(),
            })
            .await,
        Err(IdentityApplicationError::User(
            UserApplicationError::InvalidId
        ))
    ));
    assert!(matches!(
        user_cmd
            .rename_user(RenameUserCommand {
                id: alice_id.clone(),
                name: String::new(),
            })
            .await,
        Err(IdentityApplicationError::User(
            UserApplicationError::MissingUserName
        ))
    ));
    assert!(matches!(
        user_cmd
            .rename_user(RenameUserCommand {
                id: alice_id.clone(),
                name: "bad name".into(),
            })
            .await,
        Err(IdentityApplicationError::User(
            UserApplicationError::InvalidUserNameFormat
        ))
    ));
    assert!(matches!(
        user_cmd
            .rename_user(RenameUserCommand {
                id: Uuid::now_v7().to_string(),
                name: "Ghost".into(),
            })
            .await,
        Err(IdentityApplicationError::User(
            UserApplicationError::NotFound
        ))
    ));
    assert!(matches!(
        user_cmd
            .rename_user(RenameUserCommand {
                id: alice_id.clone(),
                name: "Alice".into(),
            })
            .await,
        Err(IdentityApplicationError::User(
            UserApplicationError::NameUnchanged
        ))
    ));
    assert!(matches!(
        user_cmd
            .rename_user(RenameUserCommand {
                id: alice_id.clone(),
                name: "Bob".into(),
            })
            .await,
        Err(IdentityApplicationError::User(
            UserApplicationError::NameConflict
        ))
    ));

    user_cmd
        .rename_user(RenameUserCommand {
            id: alice_id.clone(),
            name: "AliceRenamed".into(),
        })
        .await
        .unwrap();
    let fetched = user_query
        .get_users(GetUsersQuery {
            ids: vec![alice_id.clone()],
        })
        .await
        .unwrap();
    assert_eq!(fetched[0].name, "AliceRenamed");

    // AuthenticationCommandService::authenticate_user error branches & success.
    assert!(matches!(
        auth_cmd
            .authenticate_user(AuthenticateUserCommand {
                username: "bad space".into(),
                password: "pw".into(),
            })
            .await,
        Err(IdentityApplicationError::User(
            UserApplicationError::InvalidUserNameFormat
        ))
    ));
    assert!(matches!(
        auth_cmd
            .authenticate_user(AuthenticateUserCommand {
                username: "NonExistent".into(),
                password: "correct-horse-battery".into(),
            })
            .await,
        Err(IdentityApplicationError::Authentication(
            AuthenticationApplicationError::InvalidCredentials
        ))
    ));
    assert!(matches!(
        auth_cmd
            .authenticate_user(AuthenticateUserCommand {
                username: "AliceRenamed".into(),
                password: "wrong-password".into(),
            })
            .await,
        Err(IdentityApplicationError::Authentication(
            AuthenticationApplicationError::InvalidCredentials
        ))
    ));

    let session_out = auth_cmd
        .authenticate_user(AuthenticateUserCommand {
            username: "AliceRenamed".into(),
            password: "correct-horse-battery".into(),
        })
        .await
        .unwrap();
    assert_eq!(session_out.user_id, alice_id);
    assert_eq!(session_out.username, "AliceRenamed");

    let verified_initial = auth_query
        .verify_access_token(VerifyAccessTokenQuery {
            token: session_out.access_token.clone(),
        })
        .await
        .unwrap();
    assert_eq!(verified_initial.user_id, alice_id);

    // Refresh issues a second persisted access token; passing an access token or malformed JWT fails.
    assert!(matches!(
        auth_cmd
            .refresh_access_token(RefreshAccessTokenCommand {
                token: session_out.access_token.clone(),
            })
            .await,
        Err(IdentityApplicationError::Crypto(
            CryptoApplicationError::InvalidTokenType
        ))
    ));
    assert!(matches!(
        auth_cmd
            .refresh_access_token(RefreshAccessTokenCommand {
                token: "malformed-jwt".into(),
            })
            .await,
        Err(IdentityApplicationError::Crypto(
            CryptoApplicationError::InvalidToken
        ))
    ));
    let refreshed = auth_cmd
        .refresh_access_token(RefreshAccessTokenCommand {
            token: session_out.refresh_token.clone(),
        })
        .await
        .unwrap();
    assert_ne!(refreshed.access_token, session_out.access_token);
    let verified_refreshed = auth_query
        .verify_access_token(VerifyAccessTokenQuery {
            token: refreshed.access_token.clone(),
        })
        .await
        .unwrap();
    assert_eq!(verified_refreshed.user_id, alice_id);

    // Unpersisted refresh token with valid JWT signature is rejected when session row is absent.
    let unpersisted_refresh = crypto.issue_refresh_token(alice_id.clone()).unwrap();
    assert!(matches!(
        auth_cmd
            .refresh_access_token(RefreshAccessTokenCommand {
                token: unpersisted_refresh,
            })
            .await,
        Err(IdentityApplicationError::Authentication(
            AuthenticationApplicationError::InvalidToken
        ))
    ));

    // Revoking session deletes AuthSessionRecord and cascades to all AuthAccessTokenRecords.
    auth_cmd
        .revoke_session(RevokeSessionCommand {
            token: session_out.refresh_token.clone(),
        })
        .await
        .unwrap();
    for revoked_access in [&session_out.access_token, &refreshed.access_token] {
        assert!(matches!(
            auth_query
                .verify_access_token(VerifyAccessTokenQuery {
                    token: revoked_access.clone(),
                })
                .await,
            Err(IdentityApplicationError::Authentication(
                AuthenticationApplicationError::InvalidToken
            ))
        ));
    }
    assert!(matches!(
        auth_cmd
            .refresh_access_token(RefreshAccessTokenCommand {
                token: session_out.refresh_token,
            })
            .await,
        Err(IdentityApplicationError::Authentication(
            AuthenticationApplicationError::InvalidToken
        ))
    ));

    // Change password and unregister user via SqliteUserRepository.
    user_cmd
        .change_user_password(ChangeUserPasswordCommand {
            id: alice_id.clone(),
            password: "new-password-2026".into(),
        })
        .await
        .unwrap();
    let new_login = auth_cmd
        .authenticate_user(AuthenticateUserCommand {
            username: "AliceRenamed".into(),
            password: "new-password-2026".into(),
        })
        .await
        .unwrap();
    user_cmd
        .unregister_user(UnregisterUserCommand {
            id: alice_id.clone(),
        })
        .await
        .unwrap();
    // Deleting the user cascades to auth_sessions -> auth_access_tokens.
    assert!(matches!(
        auth_query
            .verify_access_token(VerifyAccessTokenQuery {
                token: new_login.access_token,
            })
            .await,
        Err(IdentityApplicationError::Authentication(
            AuthenticationApplicationError::InvalidToken
        ))
    ));
}
