//! Users, admins and sessions.

mod email;
mod name;
mod password;
mod status;

pub use email::{Email, InvalidEmail};
pub use name::{NameError, PersonName};
pub use password::{NewPassword, PasswordError, PasswordPolicy};
pub use status::{UnknownStatus, UserStatus};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UserId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionId(pub Uuid);
