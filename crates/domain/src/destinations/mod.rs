//! Wallets and beneficiaries.

mod bank_account;
mod beneficiary;
mod wallet;

pub use bank_account::{
    AccountNumber, BankAccount, BankCode, InvalidAccountNumber, InvalidBankCode,
};
pub use beneficiary::{
    BeneficiaryCategory, BeneficiaryId, BeneficiaryName, Narration, UnknownBeneficiaryCategory,
};
pub use wallet::{UnknownWalletCategory, WalletCategory, WalletDescription, WalletId, WalletName};
