//! Transfers out to beneficiaries' banks.

use application::{
    Unavailable,
    payouts::{Transfer, TransferProvider, TransferState},
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Number;

use super::{
    Flutterwave, FlutterwaveError,
    collections::{kobo, naira},
};

#[derive(Serialize)]
struct NewTransfer<'a> {
    account_bank: &'a str,
    account_number: &'a str,
    amount: Number,
    narration: &'a str,
    currency: &'static str,
    reference: &'a str,
    debit_currency: &'static str,
}

#[derive(Deserialize)]
struct Started {
    data: Found,
}

#[derive(Deserialize)]
struct Listed {
    data: Vec<Found>,
}

#[derive(Deserialize)]
struct Found {
    id: u64,
    reference: String,
    status: String,
    currency: String,
    fee: Option<Number>,
}

#[derive(Debug, thiserror::Error)]
enum OddTransfer {
    #[error("it's for a different transfer")]
    WrongReference,
    #[error("it's not in naira")]
    Currency,
    #[error("the fee isn't in whole kobo")]
    Fee,
}

impl Flutterwave {
    /// What Flutterwave knows our transfer as.
    fn their_reference(&self, ours: &str) -> String {
        format!("{ours}{}", self.transfer_reference_suffix)
    }

    async fn find_transfer(&self, theirs: &str) -> Result<Option<Found>, FlutterwaveError> {
        // Built by hand: references are only letters, digits, dashes and underscores.
        let url = format!("{}/v3/transfers?reference={theirs}", self.url);
        let response = self.send(self.http.get(url)).await?;
        if !response.status().is_success() {
            return Err(FlutterwaveError::Refused(response.status()));
        }
        let listed: Listed = response.json().await?;
        Ok(listed
            .data
            .into_iter()
            .find(|found| found.reference == theirs))
    }
}

impl TransferProvider for Flutterwave {
    async fn find(&self, reference: &str) -> Result<Option<TransferState>, Unavailable> {
        let theirs = self.their_reference(reference);
        let found = self.find_transfer(&theirs).await;
        found
            .map_err(Unavailable::new)?
            .as_ref()
            .map(state)
            .transpose()
    }

    async fn send(&self, transfer: &Transfer) -> Result<Option<TransferState>, Unavailable> {
        let theirs = self.their_reference(&transfer.reference);
        let amount = naira(transfer.amount).parse().map_err(Unavailable::new)?;
        let request = NewTransfer {
            account_bank: &transfer.bank_code,
            account_number: &transfer.account_number,
            amount,
            narration: &transfer.narration,
            currency: "NGN",
            reference: &theirs,
            debit_currency: "NGN",
        };
        let url = format!("{}/v3/transfers", self.url);
        let response = self.send(self.http.post(url).json(&request)).await;
        let response = response.map_err(Unavailable::new)?;

        match response.status() {
            status if status.is_success() => {
                let started: Started = response.json().await.map_err(Unavailable::new)?;
                if started.data.reference != theirs {
                    return Err(Unavailable::new(OddTransfer::WrongReference));
                }
                state(&started.data).map(Some)
            }
            // Ours to fix, or theirs to recover from: try again later.
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
                Err(Unavailable::new(FlutterwaveError::Refused(
                    response.status(),
                )))
            }
            status if status.is_server_error() => {
                Err(Unavailable::new(FlutterwaveError::Refused(status)))
            }
            // Refused, such as a bad account, or because it was already made under this
            // reference. Only if it can't be found was it never made.
            _ => self.find(&transfer.reference).await,
        }
    }
}

fn state(found: &Found) -> Result<TransferState, Unavailable> {
    if found.currency != "NGN" {
        return Err(Unavailable::new(OddTransfer::Currency));
    }
    let provider_id = found.id.to_string();
    match found.status.as_str() {
        "SUCCESSFUL" => {
            let zero = Number::from(0);
            let fee = kobo(found.fee.as_ref().unwrap_or(&zero));
            let fee = fee.ok_or(OddTransfer::Fee).map_err(Unavailable::new)?;
            Ok(TransferState::Sent { provider_id, fee })
        }
        "FAILED" => Ok(TransferState::Failed { provider_id }),
        _ => Ok(TransferState::Waiting),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use application::payouts::{Transfer, TransferProvider, TransferState};
    use domain::shared::money::Money;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_partial_json, method, path, query_param},
    };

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
            transfer_reference_suffix: "_PMCK".to_owned(),
        };
        Flutterwave::new(&settings, connect_for_tests()).expect("valid")
    }

    fn transfer() -> Transfer {
        Transfer {
            reference: "payout-1".to_owned(),
            amount: Money::from_kobo(550_050).expect("valid"),
            bank_code: "044".to_owned(),
            account_number: "0690000040".to_owned(),
            narration: "Rent".to_owned(),
        }
    }

    fn found(status: &str, fee: f64) -> serde_json::Value {
        json!({
            "id": 2_264_043, "reference": "payout-1_PMCK", "status": status,
            "currency": "NGN", "fee": fee, "amount": 5500.5
        })
    }

    async fn listing(server: &MockServer, data: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path("/v3/transfers"))
            .and(query_param("reference", "payout-1_PMCK"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success", "data": data
            })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn sends_naira_under_our_reference_with_the_suffix() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v3/transfers"))
            .and(body_partial_json(json!({
                "account_bank": "044", "account_number": "0690000040", "amount": 5500.5,
                "currency": "NGN", "reference": "payout-1_PMCK", "narration": "Rent"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success", "data": found("NEW", 10.75)
            })))
            .expect(1)
            .mount(&server)
            .await;

        let state = TransferProvider::send(&client(&server), &transfer())
            .await
            .expect("sent");
        assert_eq!(state, Some(TransferState::Waiting));
    }

    #[tokio::test]
    async fn a_transfer_is_waiting_sent_or_failed() {
        for (status, want) in [
            ("NEW", TransferState::Waiting),
            ("PENDING", TransferState::Waiting),
            (
                "SUCCESSFUL",
                TransferState::Sent {
                    provider_id: "2264043".to_owned(),
                    fee: Money::from_kobo(1_075).expect("valid"),
                },
            ),
            (
                "FAILED",
                TransferState::Failed {
                    provider_id: "2264043".to_owned(),
                },
            ),
        ] {
            let server = MockServer::start().await;
            listing(&server, json!([found(status, 10.75)])).await;
            let state = client(&server).find("payout-1").await.expect("found");
            assert_eq!(state, Some(want), "{status}");
        }

        let server = MockServer::start().await;
        listing(&server, json!([])).await;
        assert_eq!(client(&server).find("payout-1").await.expect("ok"), None);
    }

    #[tokio::test]
    async fn a_refused_transfer_is_looked_for_before_it_counts_as_never_made() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v3/transfers"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "status": "error", "message": "Payout with this ref already exists"
            })))
            .mount(&server)
            .await;
        listing(&server, json!([found("SUCCESSFUL", 0.0)])).await;
        let state = TransferProvider::send(&client(&server), &transfer())
            .await
            .expect("found");
        assert!(matches!(state, Some(TransferState::Sent { .. })));

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v3/transfers"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "status": "error", "message": "Invalid account"
            })))
            .mount(&server)
            .await;
        listing(&server, json!([])).await;
        assert_eq!(
            TransferProvider::send(&client(&server), &transfer())
                .await
                .expect("ok"),
            None
        );
    }

    #[tokio::test]
    async fn an_outage_leaves_it_uncertain() {
        for status in [401, 429, 500, 503] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/v3/transfers"))
                .respond_with(ResponseTemplate::new(status))
                .mount(&server)
                .await;
            assert!(
                TransferProvider::send(&client(&server), &transfer())
                    .await
                    .is_err(),
                "{status}"
            );
        }
    }
}
