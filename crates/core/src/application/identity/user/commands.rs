#[derive(Debug)]
pub struct RegisterUserCommand {
    pub name: String,
    pub password: String,
}

#[derive(Debug)]
pub struct UnregisterUserCommand {
    pub id: String,
}

#[derive(Debug)]
pub struct RenameUserCommand {
    pub id: String,
    pub name: String,
}

#[derive(Debug)]
pub struct ChangeUserPasswordCommand {
    pub id: String,
    pub password: String,
}
