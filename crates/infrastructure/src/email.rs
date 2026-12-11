//! Sends email through Brevo.

use std::time::Duration;

use application::{
    Unavailable,
    notifications::{EmailMessage, Mailer},
};
use domain::identity::Email;
use reqwest::{Client, StatusCode, header::HeaderValue, redirect};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct BrevoSettings {
    /// Such as `https://api.brevo.com`.
    pub url: String,
    pub api_key: SecretString,
    /// Must be a sender that's verified in Brevo.
    pub from: String,
    pub from_name: String,
    pub timeout: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum InvalidBrevoSettings {
    #[error("the API key is missing, or has a character that can't be sent")]
    ApiKey,
    #[error("the sender isn't an email address")]
    From,
    #[error("can't build the HTTP client")]
    Client(#[from] reqwest::Error),
}

#[derive(Debug, thiserror::Error)]
enum BrevoError {
    #[error("can't reach Brevo")]
    Unreachable(#[from] reqwest::Error),
    #[error("Brevo refused the email: {status} {code}")]
    Refused { status: StatusCode, code: String },
}

#[derive(Debug, Clone)]
pub struct Brevo {
    http: Client,
    url: String,
    key: HeaderValue,
    from: Email,
    from_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Body<'a> {
    sender: Address<'a>,
    to: [Address<'a>; 1],
    subject: &'a str,
    html_content: &'a str,
}

#[derive(Serialize)]
struct Address<'a> {
    email: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

/// Brevo's message isn't kept: it may repeat what we sent.
#[derive(Default, Deserialize)]
struct Refusal {
    code: String,
}

impl Brevo {
    pub fn new(settings: BrevoSettings) -> Result<Self, InvalidBrevoSettings> {
        let key = settings.api_key.expose_secret();
        let mut key = HeaderValue::from_str(key).map_err(|_| InvalidBrevoSettings::ApiKey)?;
        if key.is_empty() {
            return Err(InvalidBrevoSettings::ApiKey);
        }
        key.set_sensitive(true); // kept out of logs

        Ok(Self {
            http: Client::builder()
                .timeout(settings.timeout)
                .redirect(redirect::Policy::none()) // our key mustn't follow one elsewhere
                .build()?,
            url: format!("{}/v3/smtp/email", settings.url.trim_end_matches('/')),
            key,
            from: Email::parse(&settings.from).map_err(|_| InvalidBrevoSettings::From)?,
            from_name: settings.from_name,
        })
    }

    async fn post(&self, body: &Body<'_>) -> Result<(), BrevoError> {
        let request = self.http.post(&self.url).header("api-key", &self.key);
        let response = request.json(body).send().await?;

        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let refusal: Refusal = response.json().await.unwrap_or_default();
        let code = refusal.code.chars().take(60).collect();
        Err(BrevoError::Refused { status, code })
    }
}

impl Mailer for Brevo {
    async fn send(&self, message: &EmailMessage) -> Result<(), Unavailable> {
        let body = Body {
            sender: Address {
                email: self.from.as_str(),
                name: Some(&self.from_name),
            },
            to: [Address {
                email: message.to.as_str(),
                name: None,
            }],
            subject: message.subject,
            html_content: message.html.expose_secret(),
        };
        self.post(&body).await.map_err(Unavailable::new)
    }
}

#[cfg(test)]
impl BrevoSettings {
    pub(crate) fn for_tests(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            api_key: "test-key".into(),
            from: "hello@paysplit.test".to_owned(),
            from_name: "PaySplit".to_owned(),
            timeout: Duration::from_millis(500),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, header, method, path},
    };

    use super::{Brevo, BrevoSettings, Duration, Email, EmailMessage, Mailer, Unavailable};

    async fn send(brevo: &MockServer) -> Result<(), Unavailable> {
        let message = EmailMessage {
            to: Email::parse("ada@x.com").expect("valid"),
            subject: "Hello",
            html: "<p>secret 123456</p>".into(),
        };
        let settings = BrevoSettings::for_tests(&brevo.uri());
        let mailer = Brevo::new(settings).expect("valid");
        mailer.send(&message).await
    }

    async fn answering(answer: ResponseTemplate) -> MockServer {
        let brevo = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(answer)
            .mount(&brevo)
            .await;
        brevo
    }

    #[tokio::test]
    async fn sends_what_brevo_expects() {
        let brevo = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v3/smtp/email"))
            .and(header("api-key", "test-key"))
            .and(body_json(json!({
                "sender": { "email": "hello@paysplit.test", "name": "PaySplit" },
                "to": [{ "email": "ada@x.com" }],
                "subject": "Hello",
                "htmlContent": "<p>secret 123456</p>",
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "messageId": "1" })))
            .mount(&brevo)
            .await;

        send(&brevo).await.expect("sent");
    }

    #[tokio::test]
    async fn says_why_it_was_refused_without_repeating_the_email() {
        let answer = json!({ "code": "unauthorized", "message": "secret 123456 for ada@x.com" });
        let brevo = answering(ResponseTemplate::new(401).set_body_json(answer)).await;

        let err = send(&brevo).await.expect_err("refused");

        let cause = err.source().expect("a cause").to_string();
        assert!(cause.contains("401") && cause.contains("unauthorized"));
        assert!(!cause.contains("123456") && !cause.contains("ada"));
    }

    #[tokio::test]
    async fn never_follows_a_redirect_or_waits_for_ever() {
        for answer in [
            ResponseTemplate::new(307).insert_header("location", "/elsewhere"),
            ResponseTemplate::new(201).set_delay(Duration::from_secs(5)),
        ] {
            let brevo = answering(answer).await;
            assert!(send(&brevo).await.is_err());
            assert_eq!(brevo.received_requests().await.expect("recorded").len(), 1);
        }
    }

    #[test]
    fn the_key_never_shows_up_in_logs() {
        let settings = BrevoSettings::for_tests("http://x.test");
        assert!(!format!("{settings:?}").contains("test-key"));
        let brevo = Brevo::new(settings).expect("valid");
        assert!(!format!("{brevo:?}").contains("test-key"));
    }

    #[test]
    fn refuses_settings_that_cannot_work() {
        let good = BrevoSettings::for_tests("http://x.test");
        let no_key = BrevoSettings {
            api_key: "".into(),
            ..good.clone()
        };
        let bad_sender = BrevoSettings {
            from: "PaySplit".to_owned(),
            ..good
        };
        assert!(Brevo::new(no_key).is_err());
        assert!(Brevo::new(bad_sender).is_err());
    }
}
