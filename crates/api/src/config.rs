//! Settings, read once at startup from environment variables (or `.env` locally).
//!
//! To add one: a field on `Config`, a line in `defaults` unless it's required, and a
//! line in `.env.example`.

use std::time::Duration;

use domain::identity::PasswordPolicy;
use figment::{
    Figment,
    providers::{Env, Serialized},
};
use infrastructure::{
    dojah::DojahSettings,
    email::BrevoSettings,
    flutterwave::FlutterwaveSettings,
    identity::{AccessTokenSettings, HashSettings, SessionSettings},
    jobs::JobSettings,
    lockout::LockoutPolicy,
    otp::OtpSettings,
    postgres::PoolSettings,
    redis::RedisSettings,
    refresh::RefreshSettings,
};
use secrecy::SecretString;
use serde::Deserialize;

use crate::{
    limits::Limit,
    middleware::HttpSettings,
    routes::auth::{cookie::CookieSettings, sign_up::SignUpSettings},
};

/// `SecretString` keeps passwords out of logs.
#[derive(Debug, Deserialize)]
pub struct Config {
    /// The owner, for migrations only.
    pub database_url: SecretString,
    /// `paysplit_app`: sees one user's rows.
    pub database_app_url: SecretString,
    /// `paysplit_system`: sees everyone's.
    pub database_system_url: SecretString,
    pub redis_url: SecretString,
    pub otp_secret: SecretString,
    pub token_secret: SecretString,
    pub brevo_api_key: SecretString,
    pub email_from: String,
    pub flw_secret_key: SecretString,
    pub dojah_app_id: String,
    pub dojah_secret_key: SecretString,
    /// 64 hex characters. Encrypts BVNs and NINs.
    pub id_encryption_key: SecretString,
    pub port: u16,
    pub log_format: LogFormat,

    #[serde(with = "humantime_serde")]
    pub request_timeout: Duration,
    pub max_body_bytes: usize,
    pub max_selfie_bytes: usize,
    pub trusted_proxies: usize,

    pub database_max_connections: u32,
    #[serde(with = "humantime_serde")]
    pub database_acquire_timeout: Duration,

    #[serde(with = "humantime_serde")]
    pub redis_connect_timeout: Duration,
    #[serde(with = "humantime_serde")]
    pub redis_response_timeout: Duration,
    pub redis_retries: usize,

    pub jobs_max_workers: usize,
    #[serde(with = "humantime_serde")]
    pub jobs_stop_timeout: Duration,

    pub lockout_max_failures: u32,
    #[serde(with = "humantime_serde")]
    pub lockout_window: Duration,
    #[serde(with = "humantime_serde")]
    pub lockout_first_lock: Duration,
    #[serde(with = "humantime_serde")]
    pub lockout_longest_lock: Duration,
    #[serde(with = "humantime_serde")]
    pub lockout_memory: Duration,

    #[serde(with = "humantime_serde")]
    pub otp_lifetime: Duration,
    pub otp_max_tries: u32,
    #[serde(with = "humantime_serde")]
    pub otp_resend_after: Duration,

    pub password_min_characters: usize,
    pub password_hash_memory_kib: u32,
    pub password_hash_iterations: u32,
    pub password_hash_parallelism: u32,
    pub password_hash_max_at_once: usize,

    pub sign_up_max_per_email: u32,
    pub sign_up_max_per_ip: u32,
    #[serde(with = "humantime_serde")]
    pub sign_up_window: Duration,

    pub login_max_per_ip: u32,
    #[serde(with = "humantime_serde")]
    pub login_window: Duration,
    #[serde(with = "humantime_serde")]
    pub access_token_lifetime: Duration,
    #[serde(with = "humantime_serde")]
    pub session_idle: Duration,
    #[serde(with = "humantime_serde")]
    pub session_longest: Duration,
    #[serde(with = "humantime_serde")]
    pub refresh_retry_within: Duration,
    pub cookie_secure: bool,

    pub max_wallets: u32,
    pub max_beneficiaries: u32,
    pub bank_lookup_max: u32,
    #[serde(with = "humantime_serde")]
    pub bank_lookup_window: Duration,
    #[serde(with = "humantime_serde")]
    pub banks_lifetime: Duration,

    pub dojah_url: String,
    #[serde(with = "humantime_serde")]
    pub dojah_timeout: Duration,
    pub kyc_max_selfie_tries: u32,
    pub kyc_checks_max: u32,
    #[serde(with = "humantime_serde")]
    pub kyc_checks_window: Duration,

    pub flw_url: String,
    #[serde(with = "humantime_serde")]
    pub flw_timeout: Duration,
    pub salary_account_opens_max: u32,
    #[serde(with = "humantime_serde")]
    pub salary_account_opens_window: Duration,
    #[serde(with = "humantime_serde")]
    pub payment_wait: Duration,
    #[serde(with = "humantime_serde")]
    pub payment_check_every: Duration,
    pub flw_transfer_reference_suffix: String,
    #[serde(with = "humantime_serde")]
    pub payout_check_every: Duration,
    pub test_payments: bool,
    pub test_payments_max: u32,
    #[serde(with = "humantime_serde")]
    pub test_payments_window: Duration,

    pub brevo_url: String,
    pub email_from_name: String,
    #[serde(with = "humantime_serde")]
    pub email_timeout: Duration,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Text,
    Json,
}

impl Config {
    /// What each setting is when the environment doesn't say.
    /// Not `.merge((name, value))`: that would beat the environment.
    #[must_use]
    pub fn defaults() -> Figment {
        Figment::new()
            .merge(Serialized::default("port", 8090))
            .merge(Serialized::default("log_format", "text"))
            .merge(Serialized::default("request_timeout", "15s"))
            .merge(Serialized::default("max_body_bytes", 65_536))
            .merge(Serialized::default("max_selfie_bytes", 3_000_000))
            .merge(Serialized::default("trusted_proxies", 0))
            .merge(Serialized::default("database_max_connections", 10))
            .merge(Serialized::default("database_acquire_timeout", "3s"))
            .merge(Serialized::default("redis_connect_timeout", "2s"))
            .merge(Serialized::default("redis_response_timeout", "2s"))
            .merge(Serialized::default("redis_retries", 1))
            .merge(Serialized::default("jobs_max_workers", 5))
            .merge(Serialized::default("jobs_stop_timeout", "10s"))
            .merge(Serialized::default("lockout_max_failures", 5))
            .merge(Serialized::default("lockout_window", "15m"))
            .merge(Serialized::default("lockout_first_lock", "15m"))
            .merge(Serialized::default("lockout_longest_lock", "24h"))
            .merge(Serialized::default("lockout_memory", "48h"))
            .merge(Serialized::default("otp_lifetime", "10m"))
            .merge(Serialized::default("otp_max_tries", 5))
            .merge(Serialized::default("otp_resend_after", "60s"))
            .merge(Serialized::default("password_min_characters", 12))
            .merge(Serialized::default("password_hash_memory_kib", 19_456))
            .merge(Serialized::default("password_hash_iterations", 2))
            .merge(Serialized::default("password_hash_parallelism", 1))
            .merge(Serialized::default("password_hash_max_at_once", 4))
            .merge(Serialized::default("sign_up_max_per_email", 5))
            .merge(Serialized::default("sign_up_max_per_ip", 30))
            .merge(Serialized::default("sign_up_window", "1h"))
            .merge(Serialized::default("login_max_per_ip", 30))
            .merge(Serialized::default("login_window", "15m"))
            .merge(Serialized::default("access_token_lifetime", "15m"))
            .merge(Serialized::default("session_idle", "7d"))
            .merge(Serialized::default("session_longest", "30d"))
            .merge(Serialized::default("refresh_retry_within", "20s"))
            .merge(Serialized::default("cookie_secure", true))
            .merge(Serialized::default("max_wallets", 50))
            .merge(Serialized::default("max_beneficiaries", 50))
            .merge(Serialized::default("bank_lookup_max", 30))
            .merge(Serialized::default("bank_lookup_window", "1h"))
            .merge(Serialized::default("banks_lifetime", "24h"))
            .merge(Serialized::default("dojah_url", "https://sandbox.dojah.io"))
            .merge(Serialized::default("dojah_timeout", "6s"))
            .merge(Serialized::default("kyc_max_selfie_tries", 5))
            .merge(Serialized::default("kyc_checks_max", 10))
            .merge(Serialized::default("kyc_checks_window", "1h"))
            .merge(Serialized::default(
                "flw_url",
                "https://api.flutterwave.com",
            ))
            .merge(Serialized::default("flw_timeout", "6s"))
            .merge(Serialized::default("salary_account_opens_max", 5))
            .merge(Serialized::default("salary_account_opens_window", "1h"))
            .merge(Serialized::default("payment_wait", "1h"))
            .merge(Serialized::default("payment_check_every", "30s"))
            .merge(Serialized::default("flw_transfer_reference_suffix", ""))
            .merge(Serialized::default("payout_check_every", "30s"))
            .merge(Serialized::default("test_payments", false))
            .merge(Serialized::default("test_payments_max", 10))
            .merge(Serialized::default("test_payments_window", "1h"))
            .merge(Serialized::default("brevo_url", "https://api.brevo.com"))
            .merge(Serialized::default("email_from_name", "PaySplit"))
            .merge(Serialized::default("email_timeout", "10s"))
    }

    pub fn load() -> Result<Self, Box<figment::Error>> {
        Self::from_figment(&Self::defaults().merge(Env::raw()))
    }

    pub fn from_figment(figment: &Figment) -> Result<Self, Box<figment::Error>> {
        figment.extract().map_err(Box::new)
    }

    #[must_use]
    pub fn http(&self) -> HttpSettings {
        HttpSettings {
            request_timeout: self.request_timeout,
            max_body_bytes: self.max_body_bytes,
            max_selfie_bytes: self.max_selfie_bytes,
            trusted_proxies: self.trusted_proxies,
        }
    }

    #[must_use]
    pub fn pool(&self) -> PoolSettings {
        PoolSettings {
            max_connections: self.database_max_connections,
            acquire_timeout: self.database_acquire_timeout,
        }
    }

    #[must_use]
    pub fn redis(&self) -> RedisSettings {
        RedisSettings {
            connect_timeout: self.redis_connect_timeout,
            response_timeout: self.redis_response_timeout,
            retries: self.redis_retries,
        }
    }

    #[must_use]
    pub fn jobs(&self) -> JobSettings {
        JobSettings {
            max_workers: self.jobs_max_workers,
            stop_timeout: self.jobs_stop_timeout,
        }
    }

    #[must_use]
    pub fn lockout(&self) -> LockoutPolicy {
        LockoutPolicy {
            max_failures: self.lockout_max_failures,
            window: self.lockout_window,
            first_lock: self.lockout_first_lock,
            longest_lock: self.lockout_longest_lock,
            memory: self.lockout_memory,
        }
    }

    #[must_use]
    pub fn otp(&self) -> OtpSettings {
        OtpSettings {
            secret: self.otp_secret.clone(),
            lifetime: self.otp_lifetime,
            max_tries: self.otp_max_tries,
        }
    }

    #[must_use]
    pub fn resend_code(&self) -> Limit {
        Limit {
            max: 1,
            window: self.otp_resend_after,
        }
    }

    #[must_use]
    pub fn log_in_per_ip(&self) -> Limit {
        Limit {
            max: self.login_max_per_ip,
            window: self.login_window,
        }
    }

    #[must_use]
    pub fn access_tokens(&self) -> AccessTokenSettings {
        AccessTokenSettings {
            secret: self.token_secret.clone(),
            lifetime: self.access_token_lifetime,
        }
    }

    #[must_use]
    pub fn refresh_tokens(&self) -> RefreshSettings {
        RefreshSettings {
            secret: self.token_secret.clone(),
            lifetime: self.session_idle,
            retry_within: self.refresh_retry_within,
        }
    }

    #[must_use]
    pub fn sessions(&self) -> SessionSettings {
        SessionSettings {
            idle: self.session_idle,
            longest: self.session_longest,
        }
    }

    #[must_use]
    pub fn cookie(&self) -> CookieSettings {
        CookieSettings {
            secure: self.cookie_secure,
            lifetime: self.session_idle,
        }
    }

    #[must_use]
    pub fn brevo(&self) -> BrevoSettings {
        BrevoSettings {
            url: self.brevo_url.clone(),
            api_key: self.brevo_api_key.clone(),
            from: self.email_from.clone(),
            from_name: self.email_from_name.clone(),
            timeout: self.email_timeout,
        }
    }

    #[must_use]
    pub fn flutterwave(&self) -> FlutterwaveSettings {
        FlutterwaveSettings {
            url: self.flw_url.clone(),
            secret_key: self.flw_secret_key.clone(),
            timeout: self.flw_timeout,
            banks_lifetime: self.banks_lifetime,
            transfer_reference_suffix: self.flw_transfer_reference_suffix.clone(),
        }
    }

    #[must_use]
    pub fn dojah(&self) -> DojahSettings {
        DojahSettings {
            url: self.dojah_url.clone(),
            app_id: self.dojah_app_id.clone(),
            secret_key: self.dojah_secret_key.clone(),
            timeout: self.dojah_timeout,
        }
    }

    #[must_use]
    pub fn kyc(&self) -> crate::KycSettings {
        crate::KycSettings {
            max_selfie_tries: self.kyc_max_selfie_tries,
            checks: Limit {
                max: self.kyc_checks_max,
                window: self.kyc_checks_window,
            },
        }
    }

    #[must_use]
    pub fn payments(&self) -> crate::PaymentSettings {
        crate::PaymentSettings {
            opens: Limit {
                max: self.salary_account_opens_max,
                window: self.salary_account_opens_window,
            },
            test_payments: self.test_payments,
            test_payment_limit: Limit {
                max: self.test_payments_max,
                window: self.test_payments_window,
            },
        }
    }

    #[must_use]
    pub fn bank_lookups(&self) -> Limit {
        Limit {
            max: self.bank_lookup_max,
            window: self.bank_lookup_window,
        }
    }

    #[must_use]
    pub fn hash(&self) -> HashSettings {
        HashSettings {
            memory_kib: self.password_hash_memory_kib,
            iterations: self.password_hash_iterations,
            parallelism: self.password_hash_parallelism,
            max_at_once: self.password_hash_max_at_once,
        }
    }

    #[must_use]
    pub fn sign_up(&self) -> SignUpSettings {
        let limit = |max| Limit {
            max,
            window: self.sign_up_window,
        };
        SignUpSettings {
            password: PasswordPolicy {
                min_characters: self.password_min_characters,
            },
            per_email: limit(self.sign_up_max_per_email),
            per_ip: limit(self.sign_up_max_per_ip),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Config, Duration, Env, Figment};

    /// `.env.example`, with the commented-out settings switched on.
    fn example() -> BTreeMap<String, String> {
        include_str!("../../../.env.example")
            .lines()
            .filter_map(|line| line.trim_start_matches("# ").split_once('='))
            .map(|(name, value)| (name.to_lowercase(), value.to_owned()))
            .collect()
    }

    fn required() -> Figment {
        Config::defaults()
            .merge(("database_url", "postgres://db"))
            .merge(("database_app_url", "postgres://db"))
            .merge(("database_system_url", "postgres://db"))
            .merge(("redis_url", "redis://cache"))
            .merge(("otp_secret", "secret"))
            .merge(("token_secret", "secret"))
            .merge(("brevo_api_key", "key"))
            .merge(("email_from", "hello@paysplit.test"))
            .merge(("flw_secret_key", "key"))
            .merge(("dojah_app_id", "app"))
            .merge(("dojah_secret_key", "key"))
            .merge(("id_encryption_key", "11".repeat(32)))
    }

    #[test]
    fn the_defaults_are_valid() {
        let config = Config::from_figment(&required()).expect("valid");
        assert_eq!(config.lockout_max_failures, 5);
        assert_eq!(config.lockout_window, Duration::from_mins(15));
    }

    #[test]
    fn the_environment_beats_a_default() {
        // Cargo sets this variable for every test; pretend it's one of ours.
        let env = Env::raw().map(|name| {
            if name == "CARGO_PKG_VERSION_MAJOR" {
                "lockout_max_failures".into()
            } else {
                name.into()
            }
        });
        let cargos: u32 = env!("CARGO_PKG_VERSION_MAJOR").parse().expect("number");

        let config = Config::from_figment(&required().merge(env)).expect("valid");
        assert_ne!(cargos, 5, "must differ from the default");
        assert_eq!(config.lockout_max_failures, cargos);
    }

    #[test]
    fn a_required_setting_must_be_there() {
        assert!(Config::from_figment(&Config::defaults()).is_err());
    }

    #[test]
    fn a_duration_needs_a_unit() {
        let settings = required().merge(("lockout_window", 15));
        assert!(Config::from_figment(&settings).is_err());
    }

    #[test]
    fn the_example_file_shows_every_default() {
        let example = example();
        let defaults: BTreeMap<String, figment::value::Value> =
            Config::defaults().extract().expect("defaults");

        for (name, value) in defaults {
            let value = value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.to_i128().map(|n| n.to_string()))
                .or_else(|| value.to_bool().map(|b| b.to_string()));
            assert_eq!(example.get(&name), value.as_ref(), "{name}");
        }
    }
}
