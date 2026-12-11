use domain::identity::{Email, UserId, UserStatus};
use secrecy::SecretString;

use super::sign_up::{PasswordHash, PasswordHasher};
use crate::Unavailable;

#[derive(Debug, Clone)]
pub struct Registered {
    pub id: UserId,
    pub status: UserStatus,
    pub password: PasswordHash,
}

pub trait Credentials: Send + Sync {
    fn find(
        &self,
        email: &Email,
    ) -> impl Future<Output = Result<Option<Registered>, Unavailable>> + Send;
}

/// Whose email and password are these? Takes as long when nobody has that email.
pub(super) async fn check_password(
    credentials: &impl Credentials,
    hasher: &impl PasswordHasher,
    email: &Email,
    password: &SecretString,
) -> Result<Option<Registered>, Unavailable> {
    let user = credentials.find(email).await?;
    let hash = user.as_ref().map(|user| &user.password);
    let matches = hasher.matches(password, hash).await?;
    Ok(user.filter(|_| matches))
}
