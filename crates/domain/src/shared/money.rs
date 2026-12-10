use thiserror::Error;

/// An amount in whole kobo. Never negative, never a float.
///
/// The field is private and the only way in is [`Money::from_kobo`], so code
/// outside this module can rely on every `Money` being valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Money(i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MoneyError {
    #[error("money cannot be negative")]
    Negative,
    #[error("money overflowed")]
    Overflow,
    #[error("insufficient funds")]
    Insufficient,
    #[error("percentage is more than 100%")]
    InvalidPercent,
}

impl Money {
    /// 100%, in basis points (1% is 100 basis points).
    const MAX_BASIS_POINTS: u32 = 10_000;

    pub fn from_kobo(kobo: i64) -> Result<Self, MoneyError> {
        if kobo.is_negative() {
            return Err(MoneyError::Negative);
        }

        Ok(Self(kobo))
    }

    #[must_use]
    pub fn kobo(self) -> i64 {
        self.0
    }

    pub fn checked_add(self, other: Self) -> Result<Self, MoneyError> {
        self.0
            .checked_add(other.0)
            .map(Self)
            .ok_or(MoneyError::Overflow)
    }

    pub fn checked_sub(self, other: Self) -> Result<Self, MoneyError> {
        // Equal amounts are fine: spending everything leaves zero.
        if self < other {
            return Err(MoneyError::Insufficient);
        }

        Ok(Self(self.0 - other.0))
    }

    /// A share of this amount. 10% is 1,000 basis points. Always rounds down.
    pub fn percent(self, basis_points: u32) -> Result<Self, MoneyError> {
        if basis_points > Self::MAX_BASIS_POINTS {
            return Err(MoneyError::InvalidPercent);
        }

        // `i128`, because multiplying first can outgrow an `i64`.
        let share =
            i128::from(self.0) * i128::from(basis_points) / i128::from(Self::MAX_BASIS_POINTS);

        i64::try_from(share)
            .map(Self)
            .map_err(|_| MoneyError::Overflow)
    }
}

#[cfg(test)]
mod tests {
    use super::{Money, MoneyError};

    /// Builds a valid amount, so each test reads as one line.
    fn kobo(amount: i64) -> Money {
        Money::from_kobo(amount).expect("test amounts are valid")
    }

    #[test]
    fn accepts_zero_and_positive_amounts() {
        assert_eq!(kobo(0).kobo(), 0);
        assert_eq!(kobo(550_000).kobo(), 550_000);
        assert_eq!(kobo(i64::MAX).kobo(), i64::MAX);
    }

    #[test]
    fn rejects_negative_amounts() {
        assert_eq!(Money::from_kobo(-1), Err(MoneyError::Negative));
        assert_eq!(Money::from_kobo(i64::MIN), Err(MoneyError::Negative));
    }

    #[test]
    fn adds_two_amounts() {
        assert_eq!(kobo(100).checked_add(kobo(50)), Ok(kobo(150)));
    }

    #[test]
    fn adding_past_the_limit_is_an_error_not_a_panic() {
        assert_eq!(
            kobo(i64::MAX).checked_add(kobo(1)),
            Err(MoneyError::Overflow)
        );
    }

    #[test]
    fn subtracts_a_smaller_amount() {
        assert_eq!(kobo(100).checked_sub(kobo(30)), Ok(kobo(70)));
    }

    #[test]
    fn spending_the_whole_balance_leaves_zero() {
        assert_eq!(kobo(100).checked_sub(kobo(100)), Ok(kobo(0)));
    }

    #[test]
    fn spending_more_than_the_balance_is_insufficient() {
        assert_eq!(
            kobo(100).checked_sub(kobo(101)),
            Err(MoneyError::Insufficient)
        );
    }

    #[test]
    fn amounts_can_be_compared() {
        assert!(kobo(100) < kobo(101));
    }

    #[test]
    fn takes_a_percentage() {
        // 10% of NGN 600,000 is NGN 60,000.
        assert_eq!(kobo(60_000_000).percent(1_000), Ok(kobo(6_000_000)));
    }

    #[test]
    fn zero_and_one_hundred_percent() {
        assert_eq!(kobo(999).percent(0), Ok(kobo(0)));
        assert_eq!(kobo(999).percent(10_000), Ok(kobo(999)));
    }

    #[test]
    fn percentages_round_down() {
        // 33.33% of 100 kobo is 33.33 kobo, so 33.
        assert_eq!(kobo(100).percent(3_333), Ok(kobo(33)));
        // 99.99% of 1 kobo is less than a kobo, so 0.
        assert_eq!(kobo(1).percent(9_999), Ok(kobo(0)));
    }

    #[test]
    fn rejects_more_than_one_hundred_percent() {
        assert_eq!(kobo(100).percent(10_001), Err(MoneyError::InvalidPercent));
        assert_eq!(kobo(100).percent(u32::MAX), Err(MoneyError::InvalidPercent));
    }

    #[test]
    fn percentage_of_the_largest_amount_does_not_overflow() {
        assert_eq!(kobo(i64::MAX).percent(10_000), Ok(kobo(i64::MAX)));
    }
}
