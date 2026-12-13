//! Talks to Flutterwave, which moves the real money.

mod banks;
mod collections;
mod transfers;

use std::time::Duration;

use reqwest::{Client, RequestBuilder, Response, StatusCode, header::HeaderValue, redirect};
use secrecy::{ExposeSecret, SecretString};

use crate::redis::ConnectionManager;

#[derive(Debug, Clone)]
pub struct FlutterwaveSettings {
    /// Such as `https://api.flutterwave.com`.
    pub url: String,
    pub secret_key: SecretString,
    pub timeout: Duration,
    /// How long the list of banks is fresh. An older one is still used if Flutterwave
    /// can't be reached.
    pub banks_lifetime: Duration,
    /// Added to every transfer reference we send. In sandbox, `_PMCK` makes a transfer
    /// succeed without money in the account.
    pub transfer_reference_suffix: String,
}

#[derive(Debug, thiserror::Error)]
pub enum InvalidFlutterwaveSettings {
    #[error("the secret key is missing, or has a character that can't be sent")]
    SecretKey,
    #[error("can't build the HTTP client")]
    Client(#[from] reqwest::Error),
}

#[derive(Debug, thiserror::Error)]
enum FlutterwaveError {
    #[error("can't reach Flutterwave")]
    Unreachable(#[from] reqwest::Error),
    /// Their message isn't kept: it may repeat someone's details.
    #[error("Flutterwave refused: {0}")]
    Refused(StatusCode),
}

#[derive(Clone)]
pub struct Flutterwave {
    http: Client,
    url: String,
    key: HeaderValue,
    /// Where the list of banks is kept, so every copy of the API shares one.
    redis: ConnectionManager,
    banks_key: String,
    banks_lifetime: Duration,
    transfer_reference_suffix: String,
}

impl Flutterwave {
    pub fn new(
        settings: &FlutterwaveSettings,
        redis: ConnectionManager,
    ) -> Result<Self, InvalidFlutterwaveSettings> {
        let key = settings.secret_key.expose_secret();
        if key.is_empty() {
            return Err(InvalidFlutterwaveSettings::SecretKey);
        }
        let key = HeaderValue::from_str(&format!("Bearer {key}"));
        let mut key = key.map_err(|_| InvalidFlutterwaveSettings::SecretKey)?;
        key.set_sensitive(true); // kept out of logs

        Ok(Self {
            http: Client::builder()
                .timeout(settings.timeout)
                .redirect(redirect::Policy::none()) // our key mustn't follow one elsewhere
                .build()?,
            url: settings.url.trim_end_matches('/').to_owned(),
            // Sandbox and live have different banks, so each address has its own list.
            banks_key: crate::redis::private_key("banks", "NG", &settings.url),
            key,
            redis,
            banks_lifetime: settings.banks_lifetime,
            transfer_reference_suffix: settings.transfer_reference_suffix.clone(),
        })
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, FlutterwaveError> {
        Ok(request.header("authorization", &self.key).send().await?)
    }
}

impl std::fmt::Debug for Flutterwave {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Flutterwave")
    }
}
