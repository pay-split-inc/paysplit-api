//! Users, admins and sessions.

mod email;
mod name;
mod password;

pub use email::{Email, InvalidEmail};
pub use name::{NameError, PersonName};
pub use password::{NewPassword, PasswordError, PasswordPolicy};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UserId(pub Uuid);
