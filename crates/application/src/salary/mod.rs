//! Use cases for salary accounts and the salaries paid into them.

use domain::{
    identity::UserId,
    salary::{PaymentId, PaymentStatus},
    shared::{amount::Amount, money::Money},
    verification::{IdNumber, IdType, KycStatus},
};
use time::OffsetDateTime;

use crate::{Unavailable, verification::Verifications};

/// A user's salary account, as they see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalaryAccount {
    pub account_number: String,
    pub bank_name: String,
    pub balance: Money,
    pub created_at: OffsetDateTime,
    pub expected_pay_day: Option<PayDay>,
}

/// The day of the month a salary is expected: 1 to 31.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PayDay(u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a pay day is from 1 to 31")]
pub struct InvalidPayDay;

impl PayDay {
    pub fn parse(day: i64) -> Result<Self, InvalidPayDay> {
        match u8::try_from(day) {
            Ok(day @ 1..=31) => Ok(Self(day)),
            _ => Err(InvalidPayDay),
        }
    }

    #[must_use]
    pub fn get(self) -> u8 {
        self.0
    }

    /// The next time it comes, from `today` on. In a short month the 31st is its last day.
    #[must_use]
    pub fn next(self, today: time::Date) -> time::Date {
        let in_month = |year: i32, month: time::Month| {
            let day = self.0.min(month.length(year));
            time::Date::from_calendar_date(year, month, day).unwrap_or(today)
        };
        let this_month = in_month(today.year(), today.month());
        if this_month >= today {
            return this_month;
        }
        let next = today.month().next();
        let year = if next == time::Month::January {
            today.year() + 1
        } else {
            today.year()
        };
        in_month(year, next)
    }
}

/// An account number at the provider that takes payments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionAccount {
    pub account_number: String,
    pub bank_name: String,
}

/// Who the provider opens an account for.
#[derive(Debug, Clone)]
pub struct AccountHolder {
    pub first_name: String,
    pub last_name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalaryPayment {
    pub id: PaymentId,
    pub status: PaymentStatus,
    pub requested: Amount,
    /// What arrived, once it has.
    pub amount: Option<Money>,
    pub created_at: OffsetDateTime,
}

/// What the provider says about a payment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaymentCheck {
    /// Nothing has arrived yet.
    NotYet,
    Failed,
    Paid(Paid),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paid {
    /// The provider's own name for it. The same payment always has the same one.
    pub provider_id: String,
    /// What the payer sent: what the user is owed.
    pub amount: Money,
    /// What the provider keeps of it.
    pub fee: Money,
}

/// The payment provider.
pub trait PaymentProvider: Send + Sync {
    /// A permanent account number for `holder`. `reference` names it at the provider.
    fn open_account(
        &self,
        holder: &AccountHolder,
        bvn: &IdNumber,
        reference: &str,
    ) -> impl Future<Output = Result<CollectionAccount, Unavailable>> + Send;

    /// Ask the provider's test bank to pay `amount` in. Sandbox only.
    fn request_test_payment(
        &self,
        holder: &AccountHolder,
        amount: Amount,
        reference: &str,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;

    fn check_payment(
        &self,
        reference: &str,
    ) -> impl Future<Output = Result<PaymentCheck, Unavailable>> + Send;
}

/// A payment still waiting to be confirmed.
#[derive(Debug, Clone)]
pub struct Waiting {
    pub user: UserId,
    pub reference: String,
    pub status: PaymentStatus,
    pub expires_at: OffsetDateTime,
}

pub trait SalaryAccounts: Send + Sync {
    fn find(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Option<SalaryAccount>, Unavailable>> + Send;

    fn holder(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<AccountHolder, Unavailable>> + Send;

    /// `None`: they have no salary account.
    fn set_pay_day(
        &self,
        user: UserId,
        day: Option<PayDay>,
    ) -> impl Future<Output = Result<Option<SalaryAccount>, Unavailable>> + Send;

    /// Keeps the first one if two are saved at once.
    fn save(
        &self,
        user: UserId,
        account: &CollectionAccount,
        reference: &str,
    ) -> impl Future<Output = Result<SalaryAccount, Unavailable>> + Send;

    /// Save it as pending, and set a job to confirm it, both or neither.
    fn start_payment(
        &self,
        user: UserId,
        amount: Amount,
    ) -> impl Future<Output = Result<(SalaryPayment, String), Unavailable>> + Send;

    fn waiting(
        &self,
        payment: PaymentId,
    ) -> impl Future<Output = Result<Option<Waiting>, Unavailable>> + Send;

    /// Credit the salary account and mark it received, both or neither. Saving the same
    /// payment twice changes nothing.
    fn receive(
        &self,
        payment: PaymentId,
        paid: &Paid,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;

    /// Only a pending payment can fail.
    fn fail(&self, payment: PaymentId) -> impl Future<Output = Result<(), Unavailable>> + Send;

    /// Newest first.
    fn payments(
        &self,
        user: UserId,
    ) -> impl Future<Output = Result<Vec<SalaryPayment>, Unavailable>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum SalaryAccountError {
    #[error("KYC isn't approved")]
    KycRequired,
    /// The provider needs a BVN, and KYC was done with a NIN.
    #[error("a BVN is needed")]
    BvnRequired,
    #[error("there's no salary account yet")]
    NoAccount,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

/// Give a verified user their salary account, or the one they already have.
/// `bvn` is only used when KYC was done with a NIN.
pub async fn open_salary_account(
    store: &impl SalaryAccounts,
    kyc: &impl Verifications,
    provider: &impl PaymentProvider,
    user: UserId,
    bvn: Option<IdNumber>,
) -> Result<SalaryAccount, SalaryAccountError> {
    if let Some(account) = store.find(user).await? {
        return Ok(account);
    }
    if kyc.find(user).await?.status != KycStatus::Approved {
        return Err(SalaryAccountError::KycRequired);
    }
    let bvn = match kyc.number(user).await? {
        Some((IdType::Bvn, number)) => number,
        _ => bvn.ok_or(SalaryAccountError::BvnRequired)?,
    };

    let holder = store.holder(user).await?;
    let reference = format!("account-{}", uuid::Uuid::new_v4());
    let account = provider.open_account(&holder, &bvn, &reference).await?;
    Ok(store.save(user, &account, &reference).await?)
}

/// Have the provider's test bank pay `amount` into the user's salary account. It
/// arrives later; a job confirms it.
pub async fn start_test_payment(
    store: &impl SalaryAccounts,
    provider: &impl PaymentProvider,
    user: UserId,
    amount: Amount,
) -> Result<SalaryPayment, SalaryAccountError> {
    if store.find(user).await?.is_none() {
        return Err(SalaryAccountError::NoAccount);
    }
    // Saved first, so a payment that arrives is never lost track of.
    let (payment, reference) = store.start_payment(user, amount).await?;
    let holder = store.holder(user).await?;
    if let Err(err) = provider
        .request_test_payment(&holder, amount, &reference)
        .await
    {
        store.fail(payment.id).await?;
        return Err(err.into());
    }
    Ok(payment)
}

/// What to do about a waiting payment after asking the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmation {
    /// Received, failed or given up on: nothing more to do.
    Done,
    /// Ask again later.
    NotYet,
}

/// Ask the provider about a payment, and record what it says.
pub async fn confirm_payment(
    store: &impl SalaryAccounts,
    provider: &impl PaymentProvider,
    payment: PaymentId,
    now: OffsetDateTime,
) -> Result<Confirmation, Unavailable> {
    let Some(waiting) = store.waiting(payment).await? else {
        return Ok(Confirmation::Done);
    };
    if waiting.status != PaymentStatus::Pending {
        return Ok(Confirmation::Done);
    }

    match provider.check_payment(&waiting.reference).await? {
        PaymentCheck::Paid(paid) => store.receive(payment, &paid).await?,
        PaymentCheck::Failed => store.fail(payment).await?,
        // Late money is still checked for until it expires; after that it's investigated
        // by hand, not credited.
        PaymentCheck::NotYet if now >= waiting.expires_at => store.fail(payment).await?,
        PaymentCheck::NotYet => return Ok(Confirmation::NotYet),
    }
    Ok(Confirmation::Done)
}

#[cfg(test)]
mod tests {
    use time::{Date, Month};

    use super::PayDay;

    fn day(year: i32, month: Month, day: u8) -> Date {
        Date::from_calendar_date(year, month, day).expect("a date")
    }

    #[test]
    fn the_next_pay_day_is_this_month_or_the_next() {
        let pay = PayDay::parse(25).expect("valid");
        assert_eq!(
            pay.next(day(2026, Month::December, 13)),
            day(2026, Month::December, 25)
        );
        assert_eq!(
            pay.next(day(2026, Month::December, 25)),
            day(2026, Month::December, 25)
        );
        assert_eq!(
            pay.next(day(2026, Month::December, 26)),
            day(2027, Month::January, 25)
        );
    }

    #[test]
    fn a_late_pay_day_falls_on_the_last_day_of_a_short_month() {
        let pay = PayDay::parse(31).expect("valid");
        assert_eq!(
            pay.next(day(2027, Month::February, 1)),
            day(2027, Month::February, 28)
        );
        assert_eq!(
            pay.next(day(2028, Month::February, 1)),
            day(2028, Month::February, 29)
        );
        assert_eq!(
            pay.next(day(2026, Month::April, 30)),
            day(2026, Month::April, 30)
        );
        for bad in [0, 32, -1] {
            assert!(PayDay::parse(bad).is_err());
        }
    }
}
