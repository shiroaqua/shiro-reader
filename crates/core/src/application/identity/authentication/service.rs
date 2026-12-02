use std::sync::Arc;

use crate::{
    application::identity::{
        authentication::{
            commands::{
                AuthenticateUserCommand, RefreshAccessTokenCommand, RevokeSessionCommand,
            },
            dto::{AuthenticateUserOutput, RefreshAccessTokenOutput, VerifyAccessTokenOutput},
            errors::AuthenticationApplicationError,
            queries::VerifyAccessTokenQuery,
        },
        errors::IdentityApplicationError,
        ports::{IdentityCrypto, SessionRepository, UserRepository},
    },
    domain::identity::{
        session::{AuthAccessToken, AuthSession, SessionDomainError, TokenHash},
        user::value_objects::{UserId, UserName},
    },
    infrastructure::db::models::AuthAccessTokenRecord,
};

pub struct AuthenticationCommandService<U, S, C> {
    user_repository: U,
    session_repository: S,
    crypto: Arc<C>,
}

impl<U: Clone, S: Clone, C> Clone for AuthenticationCommandService<U, S, C> {
    fn clone(&self) -> Self {
        Self {
            user_repository: self.user_repository.clone(),
            session_repository: self.session_repository.clone(),
            crypto: Arc::clone(&self.crypto),
        }
    }
}

impl<U, S, C> AuthenticationCommandService<U, S, C> {
    pub fn new(user_repository: U, session_repository: S, crypto: Arc<C>) -> Self {
        Self {
            user_repository,
            session_repository,
            crypto,
        }
    }
}

impl<U, S, C> AuthenticationCommandService<U, S, C>
where
    U: UserRepository,
    S: SessionRepository,
    C: IdentityCrypto,
{
    pub async fn authenticate_user(
        &self,
        command: AuthenticateUserCommand,
    ) -> Result<AuthenticateUserOutput, IdentityApplicationError> {
        let name = UserName::parse(command.username)?;
        let user = self
            .user_repository
            .find_by_name(name)
            .await?
            .ok_or(AuthenticationApplicationError::InvalidCredentials)?
            .into_inner();

        if !self
            .crypto
            .verify_password(&command.password, user.password_hash.as_str())?
        {
            return Err(AuthenticationApplicationError::InvalidCredentials.into());
        }

        let user_id = user.id.to_string();
        let username: String = user.name.into();
        let access_token = self.crypto.issue_access_token(user_id.clone())?;
        let refresh_token = self.crypto.issue_refresh_token(user_id.clone())?;
        let access_hash = token_hash(&access_token)?;
        let refresh_hash = token_hash(&refresh_token)?;

        let session = AuthSession::new(refresh_hash.clone(), user.id);
        let access = AuthAccessToken::new(access_hash, refresh_hash);
        self.session_repository
            .create_session(session, access)
            .await?;

        Ok(AuthenticateUserOutput {
            user_id,
            username,
            access_token,
            refresh_token,
        })
    }

    pub async fn revoke_session(
        &self,
        command: RevokeSessionCommand,
    ) -> Result<(), IdentityApplicationError> {
        let user_id = self.crypto.verify_refresh_token(&command.token)?;
        let user_id = UserId::parse(&user_id)
            .map_err(|error| AuthenticationApplicationError::Storage(error.into()))?;
        self.session_repository
            .revoke(&user_id, token_hash(&command.token)?)
            .await?;
        Ok(())
    }

    pub async fn refresh_access_token(
        &self,
        command: RefreshAccessTokenCommand,
    ) -> Result<RefreshAccessTokenOutput, IdentityApplicationError> {
        let user_id = self.crypto.verify_refresh_token(&command.token)?;
        let parsed_user_id =
            UserId::parse(&user_id).map_err(|_| AuthenticationApplicationError::InvalidToken)?;
        let refresh_hash = token_hash(&command.token)?;
        let access_token = self.crypto.issue_access_token(user_id)?;
        let access = AuthAccessToken::new(token_hash(&access_token)?, refresh_hash);
        if !self
            .session_repository
            .add_access_token(&parsed_user_id, access)
            .await?
        {
            return Err(AuthenticationApplicationError::InvalidToken.into());
        }
        Ok(RefreshAccessTokenOutput { access_token })
    }
}

pub struct AuthenticationQueryService<C> {
    db: toasty::Db,
    crypto: Arc<C>,
}

impl<C> Clone for AuthenticationQueryService<C> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            crypto: Arc::clone(&self.crypto),
        }
    }
}

impl<C> AuthenticationQueryService<C> {
    pub fn new(db: toasty::Db, crypto: Arc<C>) -> Self {
        Self { db, crypto }
    }
}

impl<C> AuthenticationQueryService<C>
where
    C: IdentityCrypto,
{
    pub async fn verify_access_token(
        &self,
        query: VerifyAccessTokenQuery,
    ) -> Result<VerifyAccessTokenOutput, IdentityApplicationError> {
        let user_id = self.crypto.verify_access_token(&query.token)?;
        let access_hash = blake3::hash(query.token.as_bytes()).to_hex().to_string();

        let mut db = self.db.clone();
        let found = AuthAccessTokenRecord::filter(
            AuthAccessTokenRecord::fields()
                .access_hash()
                .eq(access_hash),
        )
        .select(AuthAccessTokenRecord::fields().access_hash())
        .first()
        .exec(&mut db)
        .await
        .map_err(|e| AuthenticationApplicationError::Storage(e.into()))?;

        if found.is_none() {
            return Err(AuthenticationApplicationError::InvalidToken.into());
        }

        Ok(VerifyAccessTokenOutput { user_id })
    }
}

fn token_hash(token: &str) -> Result<TokenHash, SessionDomainError> {
    TokenHash::parse(blake3::hash(token.as_bytes()).to_hex().to_string())
}
