//! Use cases for KYC (identity and liveness checks).

use domain::{
    identity::UserId,
    verification::{IdNumber, IdType, KycStatus, SelfieProblem},
};
use secrecy::SecretString;

use crate::Unavailable;

/// What a user may know about their own KYC.
#[derive(Debug, Clone)]
pub struct Verification {
    pub status: KycStatus,
    pub id_type: Option<IdType>,
    pub id_last4: Option<String>,
    pub selfie_tries: u32,
    pub problem: Option<SelfieProblem>,
}

impl Verification {
    #[must_use]
    pub fn not_started() -> Self {
        Self {
            status: KycStatus::NotStarted,
            id_type: None,
            id_last4: None,
            selfie_tries: 0,
            problem: None,
        }
    }
}

/// A photo of the user's face, as base64. Never logged or kept.
#[derive(Debug)]
pub struct Selfie(pub SecretString);

/// What the provider made of a selfie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelfieResult {
    pub live: bool,
    pub matches: bool,
}

/// The identity provider.
pub trait IdentityChecker: Send + Sync {
    /// The name on record, or `None` if there's no such number.
    fn look_up(
        &self,
        id_type: IdType,
        number: &IdNumber,
    ) -> impl Future<Output = Result<Option<String>, Unavailable>> + Send;

    /// Is it a live person, and the one on record for the number?
    fn check_selfie(
        &self,
        id_type: IdType,
        number: &IdNumber,
        selfie: &Selfie,
    ) -> impl Future<Output = Result<SelfieResult, Unavailable>> + Send;
}

pub trait Verifications: Send + Sync {
    fn find(&self, user: UserId) -> impl Future<Output = Result<Verification, Unavailable>> + Send;

    /// The user's country, if they've told us.
    fn country(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Option<String>, Unavailable>> + Send;

    /// Starts again from the selfie step, with a new number.
    fn save_number(
        &self,
        user: UserId,
        id_type: IdType,
        number: &IdNumber,
        provider_name: &str,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;

    /// The number they gave, decrypted.
    fn number(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Option<(IdType, IdNumber)>, Unavailable>> + Send;

    /// `problem`: `None` approves them. `rejected` when they're out of tries.
    fn record_selfie(
        &self,
        user: UserId,
        problem: Option<SelfieProblem>,
        max_tries: u32,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum KycError {
    /// KYC here is for Nigeria only, and comes after the profile.
    #[error("the profile isn't set up for Nigeria")]
    ProfileIncomplete,
    #[error("the provider has no such number")]
    NoSuchNumber,
    #[error("the identity number hasn't been checked yet")]
    NumberFirst,
    /// Approved or rejected: nothing more to do.
    #[error("the check is finished")]
    Finished,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

/// Check a BVN or NIN, and keep it for the selfie step.
pub async fn submit_number(
    store: &impl Verifications,
    checker: &impl IdentityChecker,
    user: UserId,
    id_type: IdType,
    number: &IdNumber,
) -> Result<Verification, KycError> {
    if store.country(user).await?.as_deref() != Some("NG") {
        return Err(KycError::ProfileIncomplete);
    }
    if !store.find(user).await?.status.takes_a_number() {
        return Err(KycError::Finished);
    }

    let name = checker.look_up(id_type, number).await?;
    let name = name.ok_or(KycError::NoSuchNumber)?;
    store.save_number(user, id_type, number, &name).await?;
    Ok(store.find(user).await?)
}

/// Check a selfie against the number given. Both checks must pass to approve.
pub async fn submit_selfie(
    store: &impl Verifications,
    checker: &impl IdentityChecker,
    user: UserId,
    selfie: &Selfie,
    max_tries: u32,
) -> Result<Verification, KycError> {
    let status = store.find(user).await?.status;
    if matches!(status, KycStatus::Approved | KycStatus::Rejected) {
        return Err(KycError::Finished);
    }
    let Some((id_type, number)) = store.number(user).await? else {
        return Err(KycError::NumberFirst);
    };
    if !status.takes_a_selfie() {
        return Err(KycError::NumberFirst);
    }

    let result = checker.check_selfie(id_type, &number, selfie).await?;

    let problem = if !result.live {
        Some(SelfieProblem::NotLive)
    } else if !result.matches {
        Some(SelfieProblem::NoMatch)
    } else {
        None
    };
    
    store.record_selfie(user, problem, max_tries).await?;
    Ok(store.find(user).await?)
}
