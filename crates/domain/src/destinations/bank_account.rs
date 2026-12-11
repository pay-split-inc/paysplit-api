use std::fmt;

/// Which bank, in the payment provider's numbering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BankCode(String);

/// A Nigerian account number. Only its last digits show up in logs.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountNumber(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a bank code")]
pub struct InvalidBankCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not an account number")]
pub struct InvalidAccountNumber;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BankAccount {
    pub bank: BankCode,
    pub number: AccountNumber,
}

impl BankCode {
    pub fn parse(raw: &str) -> Result<Self, InvalidBankCode> {
        let valid =
            (1..=20).contains(&raw.len()) && raw.bytes().all(|byte| byte.is_ascii_alphanumeric());
        valid.then(|| Self(raw.to_owned())).ok_or(InvalidBankCode)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AccountNumber {
    const DIGITS: usize = 10;

    pub fn parse(raw: &str) -> Result<Self, InvalidAccountNumber> {
        let number = raw.trim();
        let valid =
            number.len() == Self::DIGITS && number.bytes().all(|byte| byte.is_ascii_digit());
        valid
            .then(|| Self(number.to_owned()))
            .ok_or(InvalidAccountNumber)
    }

    /// All of it. Only for our database and the payment provider.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Safe to show.
    #[must_use]
    pub fn masked(&self) -> String {
        format!("******{}", &self.0[Self::DIGITS - 4..])
    }
}

impl fmt::Debug for AccountNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.masked())
    }
}

#[cfg(test)]
mod tests {
    use super::{AccountNumber, BankCode};

    #[test]
    fn account_numbers_have_ten_digits() {
        assert!(AccountNumber::parse(" 0690000031 ").is_ok());
        for bad in ["", "069000003", "06900000311", "069000003a", "०६९००००"] {
            assert!(AccountNumber::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn account_numbers_stay_out_of_logs() {
        let number = AccountNumber::parse("0690001234").expect("valid");
        assert_eq!(number.masked(), "******1234");
        assert_eq!(format!("{number:?}"), "******1234");
    }

    #[test]
    fn bank_codes_are_plain() {
        assert!(BankCode::parse("044").is_ok());
        for bad in ["", "04 4", "044/..", "123456789012345678901"] {
            assert!(BankCode::parse(bad).is_err(), "{bad}");
        }
    }
}
