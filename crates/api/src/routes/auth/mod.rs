pub mod resend_code;
pub mod sign_up;
pub mod verify_email;

use domain::identity::Email;
use serde::Serialize;

use crate::error::{FieldCode, FieldError};

/// What happened, for the client to act on.
#[derive(Debug, Serialize)]
pub struct Outcome {
    status: &'static str,
}

impl Outcome {
    const CHECK_EMAIL: Self = Self {
        status: "check_email",
    };
    const VERIFIED: Self = Self { status: "verified" };
}

fn parse_email(raw: &str) -> Result<Email, FieldError> {
    Email::parse(raw)
        .map_err(|_| FieldError::new("email", FieldCode::Invalid, "Enter a valid email address."))
}
