//! The cookie that holds the refresh token.

use std::time::Duration;

use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use secrecy::{ExposeSecret, SecretString};

const NAME: &str = "paysplit_refresh";

#[derive(Debug, Clone, Copy)]
pub struct CookieSettings {
    /// Send it over HTTPS only. Browsers make an exception for localhost.
    pub secure: bool,
    pub lifetime: Duration,
}

pub(super) fn read(jar: &CookieJar) -> Option<SecretString> {
    jar.get(NAME).map(|cookie| cookie.value().into())
}

pub(super) fn save(jar: CookieJar, token: &SecretString, settings: CookieSettings) -> CookieJar {
    jar.add(cookie(
        token.expose_secret().to_owned(),
        settings.lifetime,
        settings,
    ))
}

pub(super) fn clear(jar: CookieJar, settings: CookieSettings) -> CookieJar {
    jar.add(cookie(String::new(), Duration::ZERO, settings))
}

fn cookie(value: String, lifetime: Duration, settings: CookieSettings) -> Cookie<'static> {
    let seconds = i64::try_from(lifetime.as_secs()).unwrap_or(i64::MAX);
    Cookie::build((NAME, value))
        .http_only(true) // scripts on the page can't read it
        .same_site(SameSite::Strict) // other sites can't make the browser send it
        .secure(settings.secure)
        .path("/")
        .max_age(time::Duration::seconds(seconds))
        .build()
}
