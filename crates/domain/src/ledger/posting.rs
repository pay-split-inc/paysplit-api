use super::{AccountId, Reference};
use crate::{
    identity::UserId,
    shared::money::{Money, MoneyError},
};

/// A credit adds to a user's money; a debit takes from it. For our own accounts, such as
/// what the payment provider holds for us, it's the other way round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Debit,
    Credit,
}

impl Side {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Debit => "debit",
            Self::Credit => "credit",
        }
    }
}

/// Why money moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionKind {
    SalaryReceived,
    WalletAllocation,
    /// From a wallet back to the salary account.
    WalletReturn,
    PayoutStarted,
    PayoutCompleted,
    /// The money comes back.
    PayoutFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a ledger transaction kind")]
pub struct UnknownTransactionKind;

impl TransactionKind {
    pub fn parse(raw: &str) -> Result<Self, UnknownTransactionKind> {
        match raw {
            "salary_received" => Ok(Self::SalaryReceived),
            "wallet_allocation" => Ok(Self::WalletAllocation),
            "wallet_return" => Ok(Self::WalletReturn),
            "payout_started" => Ok(Self::PayoutStarted),
            "payout_completed" => Ok(Self::PayoutCompleted),
            "payout_failed" => Ok(Self::PayoutFailed),
            _ => Err(UnknownTransactionKind),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SalaryReceived => "salary_received",
            Self::WalletAllocation => "wallet_allocation",
            Self::WalletReturn => "wallet_return",
            Self::PayoutStarted => "payout_started",
            Self::PayoutCompleted => "payout_completed",
            Self::PayoutFailed => "payout_failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub account: AccountId,
    pub side: Side,
    pub amount: Money,
}

/// A movement of one user's money, ready to save. It always balances: the only ways to
/// make one check that it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posting {
    user: UserId,
    kind: TransactionKind,
    reference: Reference,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PostingError {
    #[error("an entry's amount is zero")]
    ZeroAmount,
    #[error("an account appears twice")]
    RepeatedAccount,
    #[error("the debits and credits don't match")]
    Unbalanced,
    #[error("the amounts are too large")]
    TooLarge(#[from] MoneyError),
}

impl Posting {
    pub fn new(
        user: UserId,
        kind: TransactionKind,
        reference: Reference,
        mut entries: Vec<Entry>,
    ) -> Result<Self, PostingError> {
        let zero = Money::from_kobo(0)?;
        if entries.is_empty() || entries.iter().any(|entry| entry.amount == zero) {
            return Err(PostingError::ZeroAmount);
        }
        // One order, so the same movement is always written the same way.
        entries.sort_by_key(|entry| entry.account);
        if entries.windows(2).any(|w| w[0].account == w[1].account) {
            return Err(PostingError::RepeatedAccount);
        }

        let total = |side| {
            let amounts = entries.iter().filter(|entry| entry.side == side);
            amounts
                .map(|entry| entry.amount)
                .try_fold(zero, Money::checked_add)
        };
        if total(Side::Debit)? != total(Side::Credit)? {
            return Err(PostingError::Unbalanced);
        }

        Ok(Self {
            user,
            kind,
            reference,
            entries,
        })
    }

    /// Move `amount` between two of a user's own accounts.
    pub fn transfer(
        user: UserId,
        kind: TransactionKind,
        reference: Reference,
        (from, to): (AccountId, AccountId),
        amount: Money,
    ) -> Result<Self, PostingError> {
        let entry = |account, side| Entry {
            account,
            side,
            amount,
        };
        let entries = vec![entry(from, Side::Debit), entry(to, Side::Credit)];
        Self::new(user, kind, reference, entries)
    }

    #[must_use]
    pub fn user(&self) -> UserId {
        self.user
    }

    #[must_use]
    pub fn kind(&self) -> TransactionKind {
        self.kind
    }

    #[must_use]
    pub fn reference(&self) -> &Reference {
        &self.reference
    }

    /// Sorted by account.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{
        AccountId, Entry, Money, MoneyError, Posting, PostingError, Reference, Side,
        TransactionKind, UserId,
    };

    const DR: Side = Side::Debit;
    const CR: Side = Side::Credit;

    /// A posting between accounts 1, 2, 3...
    fn post(entries: &[(u128, Side, i64)]) -> Result<Posting, PostingError> {
        let entries = entries.iter().map(|&(account, side, kobo)| Entry {
            account: AccountId(Uuid::from_u128(account)),
            side,
            amount: Money::from_kobo(kobo).expect("valid"),
        });
        Posting::new(
            UserId(Uuid::nil()),
            TransactionKind::SalaryReceived,
            Reference::parse("salary:1").expect("valid"),
            entries.collect(),
        )
    }

    #[test]
    fn kinds_survive_being_written_and_read() {
        for kind in [
            TransactionKind::SalaryReceived,
            TransactionKind::WalletAllocation,
            TransactionKind::WalletReturn,
            TransactionKind::PayoutStarted,
            TransactionKind::PayoutCompleted,
            TransactionKind::PayoutFailed,
        ] {
            assert_eq!(TransactionKind::parse(kind.as_str()), Ok(kind));
        }
        assert!(TransactionKind::parse("refund").is_err());
    }

    #[test]
    fn the_two_sides_must_match() {
        assert!(post(&[(1, DR, 100), (2, CR, 100)]).is_ok());
        // Several entries can share a side.
        assert!(post(&[(1, DR, 90), (2, DR, 10), (3, CR, 100)]).is_ok());

        for lopsided in [
            &[(1, DR, 100), (2, CR, 99)][..],
            &[(1, DR, 100), (2, DR, 100)],
            &[(1, DR, 100)],
        ] {
            assert_eq!(post(lopsided), Err(PostingError::Unbalanced));
        }
    }

    #[test]
    fn refuses_entries_that_move_nothing() {
        assert_eq!(post(&[]), Err(PostingError::ZeroAmount));
        let zeros = [(1, DR, 0), (2, CR, 0)];
        assert_eq!(post(&zeros), Err(PostingError::ZeroAmount));
    }

    #[test]
    fn an_account_cannot_pay_itself() {
        let itself = [(1, DR, 100), (1, CR, 100)];
        assert_eq!(post(&itself), Err(PostingError::RepeatedAccount));
    }

    #[test]
    fn huge_amounts_are_an_error_not_a_panic() {
        let huge = [(1, DR, i64::MAX), (2, DR, 1), (3, CR, 1)];
        assert_eq!(
            post(&huge),
            Err(PostingError::TooLarge(MoneyError::Overflow))
        );
    }

    #[test]
    fn the_order_entries_are_given_in_does_not_matter() {
        assert_eq!(
            post(&[(1, DR, 100), (2, CR, 100)]),
            post(&[(2, CR, 100), (1, DR, 100)])
        );
    }
}
