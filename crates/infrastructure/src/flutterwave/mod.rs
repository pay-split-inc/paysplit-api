//! Talks to Flutterwave, which moves the real money.

mod banks;

use std::{sync::Arc, time::Duration};

use application::destinations::banks::Bank;
use reqwest::{Client, RequestBuilder, Response, StatusCode, header::HeaderValue, redirect};
use secrecy::{ExposeSecret, SecretString};
use tokio::{sync::Mutex, time::Instant};

#[derive(Debug, Clone)]
pub struct FlutterwaveSettings {
    /// Such as `https://api.flutterwave.com`.
    pub url: String,
    pub secret_key: SecretString,
    pub timeout: Duration,
    /// How long to remember the list of banks.
    pub banks_lifetime: Duration,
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

/// And when we asked for them.
type SavedBanks = (Instant, Arc<[Bank]>);

#[derive(Debug, Clone)]
pub struct Flutterwave {
    http: Client,
    url: String,
    key: HeaderValue,
    banks: Arc<Mutex<Option<SavedBanks>>>,
    banks_lifetime: Duration,
}

impl Flutterwave {
    pub fn new(settings: &FlutterwaveSettings) -> Result<Self, InvalidFlutterwaveSettings> {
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
            key,
            banks: Arc::default(),
            banks_lifetime: settings.banks_lifetime,
        })
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, FlutterwaveError> {
        Ok(request.header("authorization", &self.key).send().await?)
    }
}
