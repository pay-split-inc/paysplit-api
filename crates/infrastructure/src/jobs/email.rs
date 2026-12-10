//! Emails waiting to be sent. Jobs are saved in Postgres, so they never hold a code.

use riverqueue::JobArgs;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Make a code and email it to a new user.
#[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
#[river(kind = "send_verification_code")]
pub struct SendVerificationCode {
    pub user_id: Uuid,
}

/// Tell a user that someone tried to sign up with their address.
#[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
#[river(kind = "send_account_exists")]
pub struct SendAccountExists {
    pub user_id: Uuid,
}
