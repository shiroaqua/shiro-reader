use uuid::Uuid;

#[derive(Debug)]
pub struct RegisterUserCommand {
    pub(crate) id: String,
    pub name: String,
    pub password: String,
}

impl RegisterUserCommand {
    pub fn new(name: String, password: String) -> Self {
        Self::new_with_id(Uuid::now_v7().to_string(), name, password)
    }

    pub fn new_with_id(id: String, name: String, password: String) -> Self {
        Self { id, name, password }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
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
