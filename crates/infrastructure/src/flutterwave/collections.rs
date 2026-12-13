//! Account numbers that take payments, and checking what's been paid into them.

use application::{
    Unavailable,
    salary::{AccountHolder, CollectionAccount, Paid, PaymentCheck, PaymentProvider},
};
use domain::{
    shared::{amount::Amount, money::Money},
    verification::IdNumber,
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Number;

use super::{Flutterwave, FlutterwaveError};

#[derive(Serialize)]
struct NewAccount<'a> {
    email: &'a str,
    firstname: &'a str,
    lastname: &'a str,
    /// Shown to whoever pays in.
    narration: String,
    tx_ref: &'a str,
    currency: &'static str,
    is_permanent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    bvn: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    amount: Option<Number>,
}

#[derive(Deserialize)]
struct Opened {
    data: OpenedData,
}

#[derive(Deserialize)]
struct OpenedData {
    account_number: String,
    bank_name: String,
}

#[derive(Deserialize)]
struct Checked {
    data: Transaction,
}

#[derive(Deserialize)]
struct Transaction {
    id: u64,
    tx_ref: String,
    status: String,
    currency: String,
    amount: Number,
    amount_settled: Number,
}

#[derive(Debug, thiserror::Error)]
enum OddAnswer {
    #[error("the account number isn't 10 digits")]
    AccountNumber,
    #[error("it's for a different payment")]
    WrongReference,
    #[error("it's not in naira")]
    Currency,
    #[error("an amount isn't in whole kobo")]
    Amount,
}

impl Flutterwave {
    async fn new_account(&self, account: &NewAccount<'_>) -> Result<Opened, FlutterwaveError> {
        let url = format!("{}/v3/virtual-account-numbers", self.url);
        let response = self.send(self.http.post(url).json(account)).await?;
        if !response.status().is_success() {
            return Err(FlutterwaveError::Refused(response.status()));
        }
        Ok(response.json().await?)
    }

    async fn transaction(&self, reference: &str) -> Result<Option<Transaction>, FlutterwaveError> {
        // Built by hand: our references are only letters, digits and dashes.
        let url = format!(
            "{}/v3/transactions/verify_by_reference?tx_ref={reference}",
            self.url
        );
        let response = self.send(self.http.get(url)).await?;
        match response.status() {
            status if status.is_success() => Ok(Some(response.json::<Checked>().await?.data)),
            // What Flutterwave answers before anything is paid.
            StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND => Ok(None),
            status => Err(FlutterwaveError::Refused(status)),
        }
    }
}

impl PaymentProvider for Flutterwave {
    async fn open_account(
        &self,
        holder: &AccountHolder,
        bvn: &IdNumber,
        reference: &str,
    ) -> Result<CollectionAccount, Unavailable> {
        let request = NewAccount {
            is_permanent: true,
            bvn: Some(bvn.expose()),
            amount: None,
            ..new_account(holder, reference)
        };
        let opened = self.new_account(&request).await.map_err(Unavailable::new)?;
        let number = opened.data.account_number.trim();
        let valid = number.len() == 10 && number.bytes().all(|b| b.is_ascii_digit());
        if !valid {
            return Err(Unavailable::new(OddAnswer::AccountNumber));
        }
        Ok(CollectionAccount {
            account_number: number.to_owned(),
            bank_name: opened.data.bank_name.trim().to_owned(),
        })
    }

    async fn request_test_payment(
        &self,
        holder: &AccountHolder,
        amount: Amount,
        reference: &str,
    ) -> Result<(), Unavailable> {
        let naira = naira(amount.money()).parse().map_err(Unavailable::new)?;
        let request = NewAccount {
            amount: Some(naira),
            ..new_account(holder, reference)
        };
        self.new_account(&request).await.map_err(Unavailable::new)?;
        Ok(())
    }

    async fn check_payment(&self, reference: &str) -> Result<PaymentCheck, Unavailable> {
        let found = self
            .transaction(reference)
            .await
            .map_err(Unavailable::new)?;
        let Some(found) = found else {
            return Ok(PaymentCheck::NotYet);
        };
        if found.tx_ref != reference {
            return Err(Unavailable::new(OddAnswer::WrongReference));
        }
        match found.status.as_str() {
            "successful" => {}
            "failed" | "cancelled" => return Ok(PaymentCheck::Failed),
            _ => return Ok(PaymentCheck::NotYet),
        }
        if found.currency != "NGN" {
            return Err(Unavailable::new(OddAnswer::Currency));
        }

        let amount = kobo(&found.amount).ok_or(OddAnswer::Amount);
        let settled = kobo(&found.amount_settled).ok_or(OddAnswer::Amount);
        let (amount, settled) = (
            amount.map_err(Unavailable::new)?,
            settled.map_err(Unavailable::new)?,
        );
        let fee = amount.checked_sub(settled);
        let fee = fee
            .ok()
            .filter(|_| amount.kobo() > 0)
            .ok_or(OddAnswer::Amount);
        let fee = fee.map_err(Unavailable::new)?;
        Ok(PaymentCheck::Paid(Paid {
            provider_id: found.id.to_string(),
            amount,
            fee,
        }))
    }
}

fn new_account<'a>(holder: &'a AccountHolder, reference: &'a str) -> NewAccount<'a> {
    NewAccount {
        email: &holder.email,
        firstname: &holder.first_name,
        lastname: &holder.last_name,
        narration: format!("{} {}", holder.first_name, holder.last_name),
        tx_ref: reference,
        currency: "NGN",
        is_permanent: false,
        bvn: None,
        amount: None,
    }
}

/// Flutterwave counts in naira: `2500.5` is ₦2,500.50.
pub(super) fn naira(money: Money) -> String {
    let kobo = money.kobo();
    format!("{}.{:02}", kobo / 100, kobo % 100)
}

/// Read naira exactly, from the digits, never through a float sum. `None` if it isn't
/// a whole number of kobo.
pub(super) fn kobo(naira: &Number) -> Option<Money> {
    let text = naira.to_string();
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let fraction = fraction.trim_end_matches('0');

    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());

    if whole.is_empty() || !digits(whole) || !digits(fraction) || fraction.len() > 2 {
        return None;
    }

    let whole: i64 = whole.parse().ok()?;
    let fraction: i64 = format!("{fraction:0<2}").parse().ok()?;

    Money::from_kobo(whole.checked_mul(100)?.checked_add(fraction)?).ok()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use application::salary::{AccountHolder, Paid, PaymentCheck, PaymentProvider};
    use domain::{
        shared::{amount::Amount, money::Money},
        verification::IdNumber,
    };
    use serde_json::{Number, json};
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, method, path, query_param},
    };

    use super::{kobo, naira};
    use crate::{
        flutterwave::{Flutterwave, FlutterwaveSettings},
        redis::connect_for_tests,
    };

    fn client(server: &MockServer) -> Flutterwave {
        let settings = FlutterwaveSettings {
            url: server.uri(),
            secret_key: "test-key".into(),
            timeout: Duration::from_millis(500),
            banks_lifetime: Duration::from_mins(1),
            transfer_reference_suffix: String::new(),
        };
        Flutterwave::new(&settings, connect_for_tests()).expect("valid")
    }

    fn ada() -> AccountHolder {
        AccountHolder {
            first_name: "Ada".to_owned(),
            last_name: "Obi".to_owned(),
            email: "ada@x.com".to_owned(),
        }
    }

    fn money(kobo: i64) -> Money {
        Money::from_kobo(kobo).expect("valid")
    }

    #[test]
    fn naira_and_kobo_convert_exactly() {
        assert_eq!(naira(money(250_050)), "2500.50");
        assert_eq!(naira(money(7)), "0.07");
        for (text, expected) in [
            ("2500", 250_000),
            ("2500.5", 250_050),
            ("2465.35", 246_535),
            ("0.07", 7),
            ("2500.500", 250_050),
        ] {
            let number: Number = text.parse().expect("a number");
            assert_eq!(kobo(&number), Some(money(expected)), "{text}");
        }
        // Too big to be written without an exponent: not a real amount.
        for odd in ["2500.555", "-1", "1e21"] {
            let number: Number = odd.parse().expect("a number");
            assert_eq!(kobo(&number), None, "{odd}");
        }
    }

    #[tokio::test]
    async fn opens_a_permanent_account_with_the_bvn() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v3/virtual-account-numbers"))
            .and(body_json(json!({
                "email": "ada@x.com",
                "firstname": "Ada",
                "lastname": "Obi",
                "narration": "Ada Obi",
                "tx_ref": "account-1",
                "currency": "NGN",
                "is_permanent": true,
                "bvn": "22222222222",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "data": { "account_number": "0067100155", "bank_name": "Mock Bank" },
            })))
            .expect(1)
            .mount(&server)
            .await;

        let bvn = IdNumber::parse("22222222222").expect("valid");
        let opened = client(&server)
            .open_account(&ada(), &bvn, "account-1")
            .await;
        let opened = opened.expect("opened");
        assert_eq!(
            (opened.account_number.as_str(), opened.bank_name.as_str()),
            ("0067100155", "Mock Bank")
        );
    }

    #[tokio::test]
    async fn asks_the_test_bank_for_an_amount_in_naira() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v3/virtual-account-numbers"))
            .and(body_json(json!({
                "email": "ada@x.com",
                "firstname": "Ada",
                "lastname": "Obi",
                "narration": "Ada Obi",
                "tx_ref": "test-1",
                "currency": "NGN",
                "is_permanent": false,
                "amount": 2500.5,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "data": { "account_number": "0067100155", "bank_name": "Mock Bank" },
            })))
            .expect(1)
            .mount(&server)
            .await;

        let amount = Amount::from_kobo(250_050).expect("valid");
        let (client, ada) = (client(&server), ada());
        let asked = client.request_test_payment(&ada, amount, "test-1").await;
        asked.expect("asked");
    }

    async fn answer(status: u16, body: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v3/transactions/verify_by_reference"))
            .and(query_param("tx_ref", "test-1"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        server
    }

    fn transaction(status: &str, reference: &str, currency: &str) -> serde_json::Value {
        json!({
            "status": "success",
            "data": {
                "id": 10_670_223,
                "tx_ref": reference,
                "status": status,
                "currency": currency,
                "amount": 2500,
                "amount_settled": 2465,
            },
        })
    }

    #[tokio::test]
    async fn a_payment_is_paid_failed_or_not_yet() {
        let check = async |server: MockServer| client(&server).check_payment("test-1").await;

        let paid = check(answer(200, transaction("successful", "test-1", "NGN")).await).await;
        assert_eq!(
            paid.expect("checked"),
            PaymentCheck::Paid(Paid {
                provider_id: "10670223".to_owned(),
                amount: money(250_000),
                fee: money(3_500),
            })
        );

        let failed = check(answer(200, transaction("failed", "test-1", "NGN")).await).await;
        assert_eq!(failed.expect("checked"), PaymentCheck::Failed);

        let pending = check(answer(200, transaction("pending", "test-1", "NGN")).await).await;
        assert_eq!(pending.expect("checked"), PaymentCheck::NotYet);

        let none = json!({ "status": "error", "message": "No transaction was found for this id" });
        let none = check(answer(400, none).await).await;
        assert_eq!(none.expect("checked"), PaymentCheck::NotYet);
    }

    #[tokio::test]
    async fn an_answer_that_does_not_add_up_is_never_credited() {
        let check = async |server: MockServer| client(&server).check_payment("test-1").await;

        let other = check(answer(200, transaction("successful", "test-2", "NGN")).await).await;
        assert!(other.is_err());
        let dollars = check(answer(200, transaction("successful", "test-1", "USD")).await).await;
        assert!(dollars.is_err());
        let down = check(answer(500, json!({})).await).await;
        assert!(down.is_err());
    }
}
