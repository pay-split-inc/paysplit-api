//! Use cases for users, admins and sessions.

use std::net::IpAddr;

use uuid::Uuid;

pub mod activity;
pub mod credentials;
pub mod emails;
pub mod otp;
pub mod password_reset;
pub mod profile;
pub mod sessions;
pub mod sign_up;
pub mod verify_email;

/// Where a request came from, for the history of who did what.
#[derive(Debug, Clone)]
pub struct Caller {
    pub ip: Option<IpAddr>,
    pub user_agent: Option<String>,
    pub request_id: Uuid,
}
