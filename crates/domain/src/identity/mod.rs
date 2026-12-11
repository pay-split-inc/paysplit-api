//! Users, admins and sessions.

mod contact;
mod email;
mod name;
mod password;
mod status;

pub use contact::{Country, InvalidCountry, InvalidPhone, Phone};
pub use email::{Email, InvalidEmail};
pub use name::{NameError, PersonName};
pub use password::{NewPassword, PasswordError, PasswordPolicy};
pub use status::{UnknownStatus, UserStatus};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UserId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionId(pub Uuid);
