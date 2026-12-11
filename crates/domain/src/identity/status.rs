/// Only active users may sign in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserStatus {
    /// Signed up, but the email isn't verified yet.
    Pending,
    Active,
    /// Blocked by an admin.
    Suspended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a user status")]
pub struct UnknownStatus;

impl UserStatus {
    pub fn parse(raw: &str) -> Result<Self, UnknownStatus> {
        match raw {
            "pending" => Ok(Self::Pending),
            "active" => Ok(Self::Active),
            "suspended" => Ok(Self::Suspended),
            _ => Err(UnknownStatus),
        }
    }
}
