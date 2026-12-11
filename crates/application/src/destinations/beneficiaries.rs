use domain::{
    destinations::{BeneficiaryCategory, BeneficiaryId, BeneficiaryName, Narration},
    identity::UserId,
};
use time::OffsetDateTime;

use super::banks::VerifiedAccount;
use crate::Unavailable;

#[derive(Debug, Clone)]
pub struct BeneficiaryDetails {
    pub name: BeneficiaryName,
    pub category: BeneficiaryCategory,
    pub narration: Option<Narration>,
}

#[derive(Debug, Clone)]
pub struct Beneficiary {
    pub id: BeneficiaryId,
    pub details: BeneficiaryDetails,
    pub account: VerifiedAccount,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, thiserror::Error)]
pub enum BeneficiaryError {
    /// They don't exist, were removed, or are someone else's.
    #[error("no such beneficiary")]
    NotFound,
    #[error("another of the user's beneficiaries has that account")]
    AccountTaken,
    #[error("the user has as many beneficiaries as they may")]
    TooMany,
    #[error("a split rule sends money to the beneficiary")]
    HasRule,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

pub trait Beneficiaries: Send + Sync {
    fn create(
        &self,
        user: UserId,
        details: &BeneficiaryDetails,
        account: &VerifiedAccount,
    ) -> impl Future<Output = Result<Beneficiary, BeneficiaryError>> + Send;

    /// Oldest first.
    fn list(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Vec<Beneficiary>, Unavailable>> + Send;

    fn find(
        &self,
        user: UserId,
        beneficiary: BeneficiaryId,
    ) -> impl Future<Output = Result<Beneficiary, BeneficiaryError>> + Send;

    /// `account`: `None` keeps the one they have.
    fn update(
        &self,
        user: UserId,
        beneficiary: BeneficiaryId,
        details: &BeneficiaryDetails,
        account: Option<&VerifiedAccount>,
    ) -> impl Future<Output = Result<Beneficiary, BeneficiaryError>> + Send;

    fn remove(
        &self,
        user: UserId,
        beneficiary: BeneficiaryId,
    ) -> impl Future<Output = Result<(), BeneficiaryError>> + Send;
}
