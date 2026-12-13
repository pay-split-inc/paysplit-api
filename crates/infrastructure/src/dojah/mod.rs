//! Talks to Dojah, which checks Nigerian identity numbers and selfies.

use std::time::Duration;

use application::{
    Unavailable,
    verification::{IdentityChecker, Selfie, SelfieResult},
};
use domain::verification::{IdNumber, IdType};
use reqwest::{Client, RequestBuilder, Response, StatusCode, header::HeaderValue, redirect};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct DojahSettings {
    /// `https://sandbox.dojah.io` for testing, `https://api.dojah.io` for real.
    pub url: String,
    pub app_id: String,
    pub secret_key: SecretString,
    pub timeout: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum InvalidDojahSettings {
    #[error("the app id or secret key is missing, or has a character that can't be sent")]
    Keys,
    #[error("can't build the HTTP client")]
    Client(#[from] reqwest::Error),
}

#[derive(Debug, thiserror::Error)]
enum DojahError {
    #[error("can't reach Dojah")]
    Unreachable(#[from] reqwest::Error),
    /// Their message isn't kept: it may repeat someone's details.
    #[error("Dojah refused: {0}")]
    Refused(StatusCode),
}

#[derive(Clone)]
pub struct Dojah {
    http: Client,
    url: String,
    app_id: HeaderValue,
    key: HeaderValue,
}

impl std::fmt::Debug for Dojah {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dojah")
    }
}

#[derive(Deserialize)]
struct Found<T> {
    entity: T,
}

#[derive(Deserialize)]
struct Person {
    #[serde(default)]
    first_name: String,
    #[serde(default)]
    last_name: String,
}

#[derive(Deserialize)]
struct Liveness {
    liveness: LivenessResult,
}

#[derive(Deserialize)]
struct LivenessResult {
    liveness_check: bool,
}

#[derive(Deserialize)]
struct Matched {
    selfie_verification: SelfieMatch,
}

#[derive(Deserialize)]
struct SelfieMatch {
    #[serde(rename = "match")]
    matched: bool,
}

#[derive(Serialize)]
struct Image<'a> {
    image: &'a str,
}

impl Dojah {
    pub fn new(settings: &DojahSettings) -> Result<Self, InvalidDojahSettings> {
        let header = |value: &str| {
            let mut header =
                HeaderValue::from_str(value).map_err(|_| InvalidDojahSettings::Keys)?;
            header.set_sensitive(true); // kept out of logs
            if value.is_empty() {
                return Err(InvalidDojahSettings::Keys);
            }
            Ok(header)
        };

        Ok(Self {
            http: Client::builder()
                .timeout(settings.timeout)
                .redirect(redirect::Policy::none()) // our key mustn't follow one elsewhere
                .build()?,
            url: settings.url.trim_end_matches('/').to_owned(),
            app_id: header(&settings.app_id)?,
            key: header(settings.secret_key.expose_secret())?,
        })
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, DojahError> {
        let request = request.header("AppId", &self.app_id);
        // The key goes as it is, without `Bearer`.
        Ok(request.header("Authorization", &self.key).send().await?)
    }

    async fn person(
        &self,
        id_type: IdType,
        number: &IdNumber,
    ) -> Result<Option<String>, DojahError> {
        let (path, field) = match id_type {
            IdType::Bvn => ("/api/v1/kyc/bvn/full", "bvn"),
            IdType::Nin => ("/api/v1/kyc/nin", "nin"),
        };
        // Only digits, so safe in a URL as they are.
        let url = format!("{}{path}?{field}={}", self.url, number.expose());
        let response = self.send(self.http.get(url)).await?;
        match response.status() {
            status if status.is_success() => {
                let found: Found<Person> = response.json().await?;
                let name = format!("{} {}", found.entity.first_name, found.entity.last_name);
                let name = name.trim().to_owned();
                // A record with no name is still a record.
                Ok(Some(if name.is_empty() {
                    "unknown".to_owned()
                } else {
                    name
                }))
            }
            StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND => Ok(None),
            status => Err(DojahError::Refused(status)),
        }
    }

    async fn selfie(
        &self,
        id_type: IdType,
        number: &IdNumber,
        selfie: &Selfie,
    ) -> Result<SelfieResult, DojahError> {
        let image = selfie.0.expose_secret();
        let request = self.http.post(format!("{}/api/v1/ml/liveness", self.url));
        let response = self.send(request.json(&Image { image })).await?;
        if !response.status().is_success() {
            return Err(DojahError::Refused(response.status()));
        }
        let live: Found<Liveness> = response.json().await?;
        if !live.entity.liveness.liveness_check {
            // No need to pay for a match.
            return Ok(SelfieResult {
                live: false,
                matches: false,
            });
        }

        let path = format!("{}/api/v1/kyc/{}/verify", self.url, id_type.as_str());
        let mut body = serde_json::Map::new();
        
        body.insert(id_type.as_str().to_owned(), number.expose().into());
        body.insert("selfie_image".to_owned(), image.into());
        let response = self.send(self.http.post(path).json(&body)).await?;
        if !response.status().is_success() {
            return Err(DojahError::Refused(response.status()));
        }
        let matched: Found<Matched> = response.json().await?;
        Ok(SelfieResult {
            live: true,
            matches: matched.entity.selfie_verification.matched,
        })
    }
}

impl IdentityChecker for Dojah {
    async fn look_up(
        &self,
        id_type: IdType,
        number: &IdNumber,
    ) -> Result<Option<String>, Unavailable> {
        self.person(id_type, number).await.map_err(Unavailable::new)
    }

    async fn check_selfie(
        &self,
        id_type: IdType,
        number: &IdNumber,
        selfie: &Selfie,
    ) -> Result<SelfieResult, Unavailable> {
        self.selfie(id_type, number, selfie)
            .await
            .map_err(Unavailable::new)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, header, method, path, query_param},
    };

    use super::{Dojah, DojahSettings, IdNumber, IdType, IdentityChecker, Selfie, SelfieResult};

    fn dojah(server: &MockServer) -> Dojah {
        Dojah::new(&DojahSettings {
            url: server.uri(),
            app_id: "app-1".to_owned(),
            secret_key: "secret-1".into(),
            timeout: Duration::from_millis(500),
        })
        .expect("valid")
    }

    fn bvn() -> IdNumber {
        IdNumber::parse("22222222222").expect("valid")
    }

    #[tokio::test]
    async fn looks_up_a_number_with_both_keys() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/kyc/bvn/full"))
            .and(query_param("bvn", "22222222222"))
            .and(header("AppId", "app-1"))
            .and(header("Authorization", "secret-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "entity": { "first_name": "JOHN", "last_name": "MUSA", "bvn": "22222222222" } }),
            ))
            .mount(&server)
            .await;

        let found = dojah(&server).look_up(IdType::Bvn, &bvn()).await;
        assert_eq!(found.expect("answered").as_deref(), Some("JOHN MUSA"));
    }

    #[tokio::test]
    async fn an_unknown_number_is_not_an_outage() {
        for status in [400, 404] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status).set_body_json(json!({ "error": "x" })))
                .mount(&server)
                .await;
            let found = dojah(&server).look_up(IdType::Nin, &bvn()).await;
            assert_eq!(found.expect("answered"), None);
        }
        for answer in [
            ResponseTemplate::new(401),
            ResponseTemplate::new(402),
            ResponseTemplate::new(429),
            ResponseTemplate::new(500),
            ResponseTemplate::new(200).set_delay(Duration::from_secs(5)),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(answer)
                .mount(&server)
                .await;
            assert!(dojah(&server).look_up(IdType::Nin, &bvn()).await.is_err());
        }
    }

    async fn selfie_server(live: bool, matched: bool) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/ml/liveness"))
            .and(body_json(json!({ "image": "c2VsZmll" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "entity": { "liveness": { "liveness_check": live, "liveness_probability": 98 } } }),
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/kyc/bvn/verify"))
            .and(body_json(json!({ "bvn": "22222222222", "selfie_image": "c2VsZmll" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "entity": { "selfie_verification": { "confidence_value": 99.9, "match": matched } } }),
            ))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_selfie_must_be_live_and_match() {
        let selfie = Selfie("c2VsZmll".into());
        for (live, matched) in [(true, true), (true, false)] {
            let server = selfie_server(live, matched).await;
            let result = dojah(&server)
                .check_selfie(IdType::Bvn, &bvn(), &selfie)
                .await;
            assert_eq!(
                result.expect("answered"),
                SelfieResult {
                    live,
                    matches: matched
                }
            );
        }

        // A photo of a photo isn't sent on for matching.
        let server = selfie_server(false, true).await;
        let result = dojah(&server)
            .check_selfie(IdType::Bvn, &bvn(), &selfie)
            .await;
        assert_eq!(
            result.expect("answered"),
            SelfieResult {
                live: false,
                matches: false
            }
        );
        assert_eq!(server.received_requests().await.expect("seen").len(), 1);
    }

    #[test]
    fn the_keys_never_show_up_in_logs() {
        let settings = DojahSettings {
            url: "http://x.test".to_owned(),
            app_id: "app-1".to_owned(),
            secret_key: "secret-1".into(),
            timeout: Duration::from_secs(1),
        };
        assert!(!format!("{settings:?}").contains("secret-1"));
        assert!(!format!("{:?}", Dojah::new(&settings).expect("valid")).contains("secret-1"));
        let no_key = DojahSettings {
            secret_key: "".into(),
            ..settings
        };
        assert!(Dojah::new(&no_key).is_err());
    }
}
