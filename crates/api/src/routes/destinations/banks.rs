use application::destinations::banks::{BankDirectory, LookupError, VerifiedAccount, look_up};
use axum::{Json, extract::State};
use domain::{
    destinations::{AccountNumber, BankAccount, BankCode},
    identity::UserId,
};
use serde::{Deserialize, Serialize};

use crate::{
    AppState,
    body::JsonBody,
    error::{ApiError, FieldCode, FieldError},
    fields,
    limits::enforce,
    signed_in::SignedIn,
};

#[derive(Debug, Serialize)]
pub struct BankList {
    banks: Vec<BankBody>,
}

#[derive(Debug, Serialize)]
struct BankBody {
    code: String,
    name: String,
}

// No `Debug`: it holds an account number.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRequest {
    bank_code: String,
    account_number: String,
}

#[derive(Debug, Serialize)]
pub struct AccountBody {
    bank_name: String,
    account_name: String,
}

/// `GET /v1/banks`
pub async fn list(_: SignedIn, State(state): State<AppState>) -> Result<Json<BankList>, ApiError> {
    let banks = state.flutterwave.banks().await?;
    let banks = banks.iter().map(|bank| BankBody {
        code: bank.code.as_str().to_owned(),
        name: bank.name.clone(),
    });
    Ok(Json(BankList {
        banks: banks.collect(),
    }))
}

/// `POST /v1/banks/lookup`
pub async fn lookup(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    JsonBody(request): JsonBody<AccountRequest>,
) -> Result<Json<AccountBody>, ApiError> {
    let account = validate(&request).map_err(ApiError::InvalidFields)?;
    let found = verify(&state, identity.user, account).await?;
    Ok(Json(AccountBody {
        bank_name: found.bank_name,
        account_name: found.account_name,
    }))
}

/// Limited, or someone could use us to find out whose account is whose.
pub(super) async fn verify(
    state: &AppState,
    user: UserId,
    account: BankAccount,
) -> Result<VerifiedAccount, ApiError> {
    let subject = user.0.to_string();
    let limit = state.bank_lookups;
    enforce(&state.limiter, "bank-lookup", &subject, limit).await?;
    Ok(look_up(&state.flutterwave, account).await?)
}

pub(super) fn validate(request: &AccountRequest) -> Result<BankAccount, Vec<FieldError>> {
    let bank = BankCode::parse(&request.bank_code).map_err(|_| unknown_bank());
    let number = AccountNumber::parse(&request.account_number).map_err(|_| {
        let message = "Enter a 10-digit account number.";
        FieldError::new("account_number", FieldCode::Invalid, message)
    });
    match (bank, number) {
        (Ok(bank), Ok(number)) => Ok(BankAccount { bank, number }),
        (bank, number) => Err(fields::listed([bank.err(), number.err()])),
    }
}

fn unknown_bank() -> FieldError {
    FieldError::new("bank_code", FieldCode::Invalid, "Choose one of the banks.")
}

impl From<LookupError> for ApiError {
    fn from(err: LookupError) -> Self {
        match err {
            LookupError::UnknownBank => Self::InvalidFields(vec![unknown_bank()]),
            LookupError::NoSuchAccount => Self::InvalidFields(vec![FieldError::new(
                "account_number",
                FieldCode::Invalid,
                "We can't find that account. Check the bank and the number.",
            )]),
            LookupError::Unavailable(err) => err.into(),
        }
    }
}
