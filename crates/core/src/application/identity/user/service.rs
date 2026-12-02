use std::sync::Arc;

use uuid::Uuid;

use crate::{
    application::identity::{
        errors::IdentityApplicationError,
        ports::{
            IdentityCrypto, UserLibraryProvisioner, UserRepository, UserSession, UserTransaction,
        },
        user::{
            commands::{
                ChangeUserPasswordCommand, RegisterUserCommand, RenameUserCommand,
                UnregisterUserCommand,
            },
            dto::GetUserOutput,
            errors::UserApplicationError,
            queries::GetUsersQuery,
        },
    },
    domain::identity::user::{
        entity::User,
        value_objects::{UserId, UserName, UserPasswordHash},
    },
    infrastructure::db::models::UserRecord,
};

pub struct UserCommandService<R, P, C> {
    repository: R,
    library_provisioner: Arc<P>,
    crypto: Arc<C>,
}

impl<R: Clone, P, C> Clone for UserCommandService<R, P, C> {
    fn clone(&self) -> Self {
        Self {
            repository: self.repository.clone(),
            library_provisioner: Arc::clone(&self.library_provisioner),
            crypto: Arc::clone(&self.crypto),
        }
    }
}

impl<R, P, C> UserCommandService<R, P, C> {
    pub fn new(repository: R, library_provisioner: Arc<P>, crypto: Arc<C>) -> Self {
        Self {
            repository,
            library_provisioner,
            crypto,
        }
    }
}

impl<R, P, C> UserCommandService<R, P, C>
where
    R: UserRepository,
    P: UserLibraryProvisioner,
    C: IdentityCrypto,
{
    pub async fn register_user(
        &self,
        command: RegisterUserCommand,
    ) -> Result<(), IdentityApplicationError> {
        let id = UserId::parse(command.id)?;
        let name = UserName::parse(command.name)?;
        let password_hash = UserPasswordHash::parse(self.crypto.hash_password(&command.password)?)?;
        let user = User::new(id, name, password_hash);
        let user_id = user.id().to_string();

        match self.library_provisioner.provision_library(&user_id).await {
            Ok(()) => {
                if let Err(error) = self.repository.create(user).await {
                    self.library_provisioner
                        .remove_library(&user_id)
                        .await
                        .map_err(|cleanup| {
                            UserApplicationError::Storage(
                                cleanup.context(format!(
                                    "failed to clean up registration after: {error}"
                                )),
                            )
                        })?;
                    return Err(error.into());
                }
                Ok(())
            }
            Err(error) => {
                let _ = self.library_provisioner.cleanup_failed_provision(&user_id);
                Err(UserApplicationError::Storage(error).into())
            }
        }
    }

    pub async fn unregister_user(
        &self,
        command: UnregisterUserCommand,
    ) -> Result<(), IdentityApplicationError> {
        let id = UserId::parse(command.id)?;
        self.repository.delete_by_id(&id).await?;
        self.library_provisioner
            .remove_library(&id.to_string())
            .await
            .map_err(|error| UserApplicationError::Storage(error).into())
    }

    pub async fn rename_user(
        &self,
        command: RenameUserCommand,
    ) -> Result<(), IdentityApplicationError> {
        let id = UserId::parse(command.id)?;
        let name = UserName::parse(command.name)?;
        let mut session = self.repository.session();
        let mut tx = session.begin_transaction().await?;
        let mut user = tx.find_by_id(&id).await?;
        let change = user.rename(name)?;
        tx.apply_user_change(change).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn change_user_password(
        &self,
        command: ChangeUserPasswordCommand,
    ) -> Result<(), IdentityApplicationError> {
        let id = UserId::parse(command.id)?;
        let password_hash = UserPasswordHash::parse(self.crypto.hash_password(&command.password)?)?;
        let mut session = self.repository.session();
        let mut tx = session.begin_transaction().await?;
        let mut user = tx.find_by_id(&id).await?;
        let change = user.change_password_hash(password_hash)?;
        tx.apply_user_change(change).await?;
        tx.commit().await?;
        Ok(())
    }
}

#[derive(Clone)]
pub struct UserQueryService {
    db: toasty::Db,
}

impl UserQueryService {
    pub fn new(db: toasty::Db) -> Self {
        Self { db }
    }

    pub async fn get_users(
        &self,
        query: GetUsersQuery,
    ) -> Result<Vec<GetUserOutput>, IdentityApplicationError> {
        let uuids = query
            .ids
            .iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| UserApplicationError::InvalidId))
            .collect::<Result<Vec<_>, _>>()?;

        let stmt = match uuids.len() {
            0 => UserRecord::all(),
            1 => UserRecord::filter(UserRecord::fields().id().eq(uuids[0])),
            _ => UserRecord::filter(UserRecord::fields().id().in_list(uuids)),
        }
        .select((
            UserRecord::fields().id(),
            UserRecord::fields().name(),
            UserRecord::fields().created_at(),
            UserRecord::fields().updated_at(),
        ));

        let mut db = self.db.clone();
        let rows = stmt
            .exec(&mut db)
            .await
            .map_err(|e| UserApplicationError::Storage(e.into()))?;

        Ok(rows
            .into_iter()
            .map(|(id, name, created_at, updated_at)| GetUserOutput {
                id: id.to_string(),
                name,
                created_at: created_at.0.to_string(),
                updated_at: updated_at.0.to_string(),
            })
            .collect())
    }
}
