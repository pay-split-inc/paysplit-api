use domain::identity::{Country, Phone, UserId};

use crate::Unavailable;

/// What a user may see about themselves.
#[derive(Debug, Clone)]
pub struct Profile {
    pub id: UserId,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    pub country: Option<String>,
    pub phone: Option<String>,
}

pub trait Profiles: Send + Sync {
    fn own(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Option<Profile>, Unavailable>> + Send;

    fn set_contact(
        &self,
        user: UserId,
        country: &Country,
        phone: &Phone,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}
