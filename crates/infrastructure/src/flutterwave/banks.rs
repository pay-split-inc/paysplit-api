use std::sync::Arc;

use application::{
    Unavailable,
    destinations::banks::{Bank, BankDirectory},
};
use domain::destinations::{BankAccount, BankCode};
use reqwest::StatusCode;
use serde::Deserialize;
use serde::Serialize;
use tokio::time::Instant;

use super::{Flutterwave, FlutterwaveError};

#[derive(Deserialize)]
struct Banks {
    data: Vec<BankData>,
}

#[derive(Deserialize)]
struct BankData {
    code: String,
    name: String,
}

#[derive(Serialize)]
struct Lookup<'a> {
    account_bank: &'a str,
    account_number: &'a str,
}

#[derive(Deserialize)]
struct Found {
    data: Owner,
}

#[derive(Deserialize)]
struct Owner {
    account_name: String,
}

impl Flutterwave {
    async fn fetch_banks(&self) -> Result<Arc<[Bank]>, FlutterwaveError> {
        let request = self.http.get(format!("{}/v3/banks/NG", self.url));
        let response = self.send(request).await?;
        if !response.status().is_success() {
            return Err(FlutterwaveError::Refused(response.status()));
        }
        let banks: Banks = response.json().await?;

        let named = banks.data.into_iter().filter_map(|bank| {
            let name = bank.name.trim().to_owned();
            let code = BankCode::parse(&bank.code).ok()?;
            (!name.is_empty()).then_some(Bank { code, name })
        });
        let mut banks: Vec<Bank> = named.collect();
        banks.sort_by_key(|bank| bank.name.to_lowercase());
        Ok(banks.into())
    }

    async fn fetch_owner(&self, account: &BankAccount) -> Result<Option<String>, FlutterwaveError> {
        let request = self.http.post(format!("{}/v3/accounts/resolve", self.url));
        let request = request.json(&Lookup {
            account_bank: account.bank.as_str(),
            account_number: account.number.expose(),
        });
        let response = self.send(request).await?;
        match response.status() {
            status if status.is_success() => {
                let found: Found = response.json().await?;
                let name = found.data.account_name.trim().to_owned();
                Ok((!name.is_empty()).then_some(name))
            }
            StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY => {
                Ok(None)
            }
            status => Err(FlutterwaveError::Refused(status)),
        }
    }
}

impl BankDirectory for Flutterwave {
    async fn banks(&self) -> Result<Arc<[Bank]>, Unavailable> {
        // Held while asking, so many requests at once ask only once.
        let mut saved = self.banks.lock().await;
        if let Some((at, banks)) = &*saved
            && at.elapsed() < self.banks_lifetime
        {
            return Ok(Arc::clone(banks));
        }
        match (self.fetch_banks().await, &*saved) {
            (Ok(banks), _) => {
                *saved = Some((Instant::now(), Arc::clone(&banks)));
                Ok(banks)
            }
            // Banks rarely change, so an old list beats none.
            (Err(err), Some((_, old))) => {
                tracing::warn!(error = %err, "using an old list of banks");
                Ok(Arc::clone(old))
            }
            (Err(err), None) => Err(Unavailable::new(err)),
        }
    }

    async fn owner(&self, account: &BankAccount) -> Result<Option<String>, Unavailable> {
        self.fetch_owner(account).await.map_err(Unavailable::new)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use application::destinations::banks::{LookupError, look_up};
    use domain::destinations::AccountNumber;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, header, method, path},
    };

    use super::{BankAccount, BankCode, BankDirectory, Flutterwave};
    use crate::flutterwave::FlutterwaveSettings;

    fn settings(url: &str, banks_lifetime: Duration) -> FlutterwaveSettings {
        FlutterwaveSettings {
            url: url.to_owned(),
            secret_key: "test-key".into(),
            timeout: Duration::from_millis(500),
            banks_lifetime,
        }
    }

    fn client(server: &MockServer) -> Flutterwave {
        let settings = settings(&server.uri(), Duration::from_mins(1));
        Flutterwave::new(&settings).expect("valid")
    }

    fn account(bank: &str) -> BankAccount {
        BankAccount {
            bank: BankCode::parse(bank).expect("valid"),
            number: AccountNumber::parse("0690000031").expect("valid"),
        }
    }

    fn banks() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "status": "success",
            "message": "Banks fetched successfully",
            "data": [
                { "id": 2, "code": "057", "name": "Zenith Bank" },
                { "id": 1, "code": "044", "name": "access Bank " },
                { "id": 3, "code": "not a code", "name": "Broken" },
            ],
        }))
    }

    async fn server(owner: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v3/banks/NG"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(banks())
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v3/accounts/resolve"))
            .and(header("authorization", "Bearer test-key"))
            .and(body_json(
                json!({ "account_bank": "044", "account_number": "0690000031" }),
            ))
            .respond_with(owner)
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn finds_who_owns_an_account() {
        let answer = json!({
            "status": "success",
            "message": "Account details fetched",
            "data": { "account_number": "0690000031", "account_name": "Forrest Green" },
        });
        let server = server(ResponseTemplate::new(200).set_body_json(answer)).await;

        let found = look_up(&client(&server), account("044")).await;
        let found = found.expect("found");
        assert_eq!(found.account_name, "Forrest Green");
        assert_eq!(found.bank_name, "access Bank");

        let unknown = look_up(&client(&server), account("999")).await;
        assert!(matches!(unknown, Err(LookupError::UnknownBank)));
    }

    #[tokio::test]
    async fn a_missing_account_is_not_the_same_as_an_outage() {
        for status in [400, 404, 422] {
            let server = server(ResponseTemplate::new(status)).await;
            let missing = look_up(&client(&server), account("044")).await;
            assert!(matches!(missing, Err(LookupError::NoSuchAccount)));
        }
        for answer in [
            ResponseTemplate::new(401),
            ResponseTemplate::new(429),
            ResponseTemplate::new(500),
            ResponseTemplate::new(200).set_body_string("<html>"),
            ResponseTemplate::new(200).set_delay(Duration::from_secs(5)),
            ResponseTemplate::new(307).insert_header("location", "/elsewhere"),
        ] {
            let server = server(answer).await;
            let outage = look_up(&client(&server), account("044")).await;
            assert!(matches!(outage, Err(LookupError::Unavailable(_))));
        }
    }

    #[tokio::test]
    async fn the_list_of_banks_is_remembered() {
        let server = server(ResponseTemplate::new(500)).await;
        let client = client(&server);
        let (a, b) = tokio::join!(client.banks(), client.banks());
        assert_eq!(a.expect("banks"), b.expect("banks"));

        let names = client.banks().await.expect("banks");
        let names: Vec<_> = names.iter().map(|bank| &*bank.name).collect();
        assert_eq!(names, ["access Bank", "Zenith Bank"]);
        assert_eq!(server.received_requests().await.expect("seen").len(), 1);
    }

    #[tokio::test]
    async fn an_old_list_of_banks_beats_none() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(banks())
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let client = Flutterwave::new(&settings(&server.uri(), Duration::ZERO)).expect("valid");

        assert_eq!(client.banks().await.expect("new").len(), 2);
        assert_eq!(client.banks().await.expect("old").len(), 2);
        assert_eq!(server.received_requests().await.expect("seen").len(), 2);
    }

    #[test]
    fn the_key_is_required_and_never_shows_up_in_logs() {
        let good = settings("http://x.test", Duration::ZERO);
        assert!(!format!("{good:?}").contains("test-key"));
        let client = Flutterwave::new(&good).expect("valid");
        assert!(!format!("{client:?}").contains("test-key"));

        let no_key = FlutterwaveSettings {
            secret_key: "".into(),
            ..good
        };
        assert!(Flutterwave::new(&no_key).is_err());
    }
}
