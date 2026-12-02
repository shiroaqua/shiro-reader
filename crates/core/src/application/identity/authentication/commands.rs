pub struct AuthenticateUserCommand {
    pub username: String,
    pub password: String,
}

pub struct RefreshAccessTokenCommand {
    pub token: String,
}

pub struct RevokeSessionCommand {
    pub token: String,
}
