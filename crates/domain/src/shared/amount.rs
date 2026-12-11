use super::money::Money;

/// Money someone typed in: more than nothing, and not absurdly much.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Amount(Money);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AmountError {
    #[error("an amount must be more than zero")]
    NotPositive,
    #[error("an amount is too large")]
    TooLarge,
}

impl Amount {
    /// A hundred billion naira. A browser's numbers also stay exact this high.
    const MAX_KOBO: i64 = 10_000_000_000_000;

    pub fn from_kobo(kobo: i64) -> Result<Self, AmountError> {
        if kobo > Self::MAX_KOBO {
            return Err(AmountError::TooLarge);
        }
        match Money::from_kobo(kobo) {
            Ok(money) if money.kobo() > 0 => Ok(Self(money)),
            _ => Err(AmountError::NotPositive),
        }
    }

    #[must_use]
    pub fn money(self) -> Money {
        self.0
    }

    #[must_use]
    pub fn kobo(self) -> i64 {
        self.0.kobo()
    }
}

#[cfg(test)]
mod tests {
    use super::{Amount, AmountError};

    #[test]
    fn only_sensible_amounts() {
        for kobo in [1, Amount::MAX_KOBO] {
            assert_eq!(Amount::from_kobo(kobo).expect("valid").kobo(), kobo);
        }
        for kobo in [0, -1, i64::MIN] {
            assert_eq!(Amount::from_kobo(kobo), Err(AmountError::NotPositive));
        }
        for kobo in [Amount::MAX_KOBO + 1, i64::MAX] {
            assert_eq!(Amount::from_kobo(kobo), Err(AmountError::TooLarge));
        }
    }
}
