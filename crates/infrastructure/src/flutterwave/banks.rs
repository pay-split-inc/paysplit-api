use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ::redis::AsyncCommands;
use application::{
    Unavailable,
    destinations::banks::{Bank, BankDirectory},
};
use domain::destinations::{BankAccount, BankCode};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use super::{Flutterwave, FlutterwaveError};
use crate::redis::millis;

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

/// The list as kept in Redis, and when it was fetched.
#[derive(Serialize, Deserialize)]
struct SavedBanks {
    fetched_at_ms: u64,
    banks: Vec<SavedBank>,
}

#[derive(Serialize, Deserialize)]
struct SavedBank {
    code: String,
    name: String,
}

impl SavedBanks {
    fn age(&self) -> Duration {
        Duration::from_millis(now_ms().saturating_sub(self.fetched_at_ms))
    }

    fn banks(&self) -> Arc<[Bank]> {
        let banks = self.banks.iter().filter_map(|bank| {
            let code = BankCode::parse(&bank.code).ok()?;
            Some(Bank {
                code,
                name: bank.name.clone(),
            })
        });
        banks.collect()
    }
}

fn now_ms() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    millis(since)
}

/// Kept long after it stops being fresh, to fall back on when Flutterwave is down.
const KEEP_FOR: Duration = Duration::from_hours(24 * 30);
/// How long one copy of the API may take to fetch the list before another may try.
const REFRESH_CLAIM: Duration = Duration::from_secs(15);

impl Flutterwave {
    /// A Redis failure only means asking Flutterwave instead.
    async fn saved_banks(&self) -> Option<SavedBanks> {
        let mut redis = self.redis.clone();
        let saved: Option<String> = match redis.get(&self.banks_key).await {
            Ok(saved) => saved,
            Err(err) => {
                tracing::warn!(error = %err, "can't read the saved list of banks");
                return None;
            }
        };
        serde_json::from_str(&saved?).ok()
    }

    async fn save_banks(&self, banks: &[Bank]) {
        let saved = SavedBanks {
            fetched_at_ms: now_ms(),
            banks: banks
                .iter()
                .map(|bank| SavedBank {
                    code: bank.code.as_str().to_owned(),
                    name: bank.name.clone(),
                })
                .collect(),
        };
        let Ok(json) = serde_json::to_string(&saved) else {
            return;
        };
        let mut redis = self.redis.clone();
        let done: Result<(), _> = redis
            .set_ex(&self.banks_key, json, KEEP_FOR.as_secs())
            .await;
        if let Err(err) = done {
            tracing::warn!(error = %err, "can't save the list of banks");
        }
    }

    /// Whether this copy of the API should be the one to fetch a new list.
    async fn claim_refresh(&self) -> bool {
        let mut redis = self.redis.clone();
        let key = format!("{}:refreshing", self.banks_key);
        let claimed: Result<Option<String>, _> = ::redis::cmd("SET")
            .arg(&key)
            .arg(1)
            .arg("NX")
            .arg("PX")
            .arg(millis(REFRESH_CLAIM))
            .query_async(&mut redis)
            .await;
        // If Redis can't say, fetching anyway is the safe choice.
        claimed.map_or(true, |claimed| claimed.is_some())
    }
}

impl BankDirectory for Flutterwave {
    async fn banks(&self) -> Result<Arc<[Bank]>, Unavailable> {
        let saved = self.saved_banks().await;
        if let Some(saved) = &saved
            && saved.age() < self.banks_lifetime
        {
            return Ok(saved.banks());
        }
        // One copy of the API asks; the rest use the old list meanwhile, if there is one.
        if let Some(old) = &saved
            && !self.claim_refresh().await
        {
            return Ok(old.banks());
        }

        match (self.fetch_banks().await, saved) {
            (Ok(banks), _) => {
                self.save_banks(&banks).await;
                Ok(banks)
            }
            // Banks rarely change, so an old list beats none.
            (Err(err), Some(old)) => {
                tracing::warn!(error = %err, "using an old list of banks");
                Ok(old.banks())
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

    use ::redis::AsyncCommands;

    use super::{BankAccount, BankCode, BankDirectory, Flutterwave};
    use crate::{
        flutterwave::FlutterwaveSettings,
        redis::{RedisSettings, connect, connect_for_tests},
    };

    fn settings(url: &str, banks_lifetime: Duration) -> FlutterwaveSettings {
        FlutterwaveSettings {
            url: url.to_owned(),
            secret_key: "test-key".into(),
            timeout: Duration::from_millis(500),
            banks_lifetime,
            transfer_reference_suffix: String::new(),
        }
    }

    fn client(server: &MockServer) -> Flutterwave {
        let settings = settings(&server.uri(), Duration::from_mins(1));
        Flutterwave::new(&settings, connect_for_tests()).expect("valid")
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

    /// A new server can get the address of one from an earlier run, whose list and
    /// refresh claim are still in Redis. Start without them.
    async fn forget_saved_banks(server: &MockServer) {
        let key = crate::redis::private_key("banks", "NG", &server.uri());
        let mut redis = connect_for_tests();
        let forgotten: Result<(), _> = redis.del(&[format!("{key}:refreshing"), key]).await;
        forgotten.expect("Redis is up");
    }

    async fn server(owner: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        forget_saved_banks(&server).await;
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
    async fn every_copy_of_the_api_shares_one_list() {
        let server = server(ResponseTemplate::new(500)).await;
        let (one, two) = (client(&server), client(&server));

        let names = one.banks().await.expect("banks");
        let names: Vec<_> = names.iter().map(|bank| &*bank.name).collect();
        assert_eq!(names, ["access Bank", "Zenith Bank"]);
        assert_eq!(two.banks().await.expect("banks").len(), 2);
        assert_eq!(server.received_requests().await.expect("seen").len(), 1);
    }

    #[tokio::test]
    async fn an_old_list_of_banks_beats_none() {
        let server = MockServer::start().await;
        forget_saved_banks(&server).await;
        Mock::given(method("GET"))
            .respond_with(banks())
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let settings = settings(&server.uri(), Duration::ZERO);
        let client = Flutterwave::new(&settings, connect_for_tests()).expect("valid");

        assert_eq!(client.banks().await.expect("new").len(), 2);
        // Out of date at once, and Flutterwave now fails.
        assert_eq!(client.banks().await.expect("old").len(), 2);
        assert_eq!(server.received_requests().await.expect("seen").len(), 2);
    }

    #[tokio::test]
    async fn banks_still_come_when_redis_is_down() {
        let server = server(ResponseTemplate::new(500)).await;
        let down = connect(&"redis://127.0.0.1:1".into(), &RedisSettings::FOR_TESTS);
        let settings = settings(&server.uri(), Duration::from_mins(1));
        let client = Flutterwave::new(&settings, down.expect("valid URL")).expect("valid");
        assert_eq!(client.banks().await.expect("banks").len(), 2);
    }

    #[tokio::test] // the Redis connection needs a runtime
    async fn the_key_is_required_and_never_shows_up_in_logs() {
        let good = settings("http://x.test", Duration::ZERO);
        assert!(!format!("{good:?}").contains("test-key"));
        let client = Flutterwave::new(&good, connect_for_tests()).expect("valid");
        assert!(!format!("{client:?}").contains("test-key"));

        let no_key = FlutterwaveSettings {
            secret_key: "".into(),
            ..good
        };
        assert!(Flutterwave::new(&no_key, connect_for_tests()).is_err());
    }
}
