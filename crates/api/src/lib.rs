//! API layer: HTTP in, HTTP out. `main.rs` wires every layer together.

pub mod body;
mod caller;
pub mod config;
pub mod error;
mod fields;
pub mod limits;
pub mod middleware;
mod path_id;
pub mod routes;
pub mod signed_in;
pub mod telemetry;

use std::time::Duration;

use anyhow::{Context, ensure};
use axum::{Router, extract::DefaultBodyLimit};
use infrastructure::{
    admin::PostgresAdmin,
    destinations::{PostgresBeneficiaries, PostgresWallets},
    dojah::Dojah,
    flutterwave::Flutterwave,
    identity::{AccessTokens, Argon2Hasher, PostgresAccounts, PostgresProfiles, PostgresSessions},
    jobs,
    ledger::PostgresMovements,
    lockout::Lockout,
    notifications::PostgresNotifications,
    otp::RedisOtpStore,
    postgres::{AppPool, SystemPool},
    rate_limit::RateLimiter,
    redis::ConnectionManager,
    refresh::RedisRefreshTokens,
    salary::PostgresSalary,
    splitting::{PostgresRules, PostgresRunNow, PostgresSplitHistory},
    verification::{IdCipher, PostgresVerifications},
};

use crate::{
    config::Config,
    error::ApiError,
    limits::Limit,
    middleware::HttpSettings,
    routes::auth::{cookie::CookieSettings, sign_up::SignUpSettings},
};

/// Everything handlers need. Cloned per request, so fields must be cheap to clone.
#[derive(Debug, Clone)]
pub struct AppState {
    pub db: AppPool,
    pub system: SystemPool,
    pub limiter: RateLimiter,
    pub lockout: Lockout,
    pub otps: RedisOtpStore,
    pub accounts: PostgresAccounts,
    pub hasher: Argon2Hasher,
    pub sign_up: SignUpSettings,
    /// The wait between one code and the next.
    pub resend_code: Limit,
    pub log_in_per_ip: Limit,
    pub access_tokens: AccessTokens,
    pub refresh_tokens: RedisRefreshTokens,
    pub sessions: PostgresSessions,
    pub profiles: PostgresProfiles,
    pub wallets: PostgresWallets,
    pub beneficiaries: PostgresBeneficiaries,
    pub rules: PostgresRules,
    pub split_runs: PostgresSplitHistory,
    pub run_now: PostgresRunNow,
    pub movements: PostgresMovements,
    pub notifications: PostgresNotifications,
    pub admin: PostgresAdmin,
    pub verifications: PostgresVerifications,
    pub dojah: Dojah,
    pub kyc: KycSettings,
    pub flutterwave: Flutterwave,
    pub salary: PostgresSalary,
    pub payments: PaymentSettings,
    pub bank_lookups: Limit,
    pub cookie: CookieSettings,
}

impl AppState {
    pub fn new(
        config: &Config,
        db: AppPool,
        system: SystemPool,
        redis: ConnectionManager,
    ) -> anyhow::Result<Self> {
        ensure!(
            config.password_min_characters >= 8,
            "PASSWORD_MIN_CHARACTERS must be at least 8"
        );
        ensure!(
            config.otp_resend_after >= Duration::from_secs(1),
            "OTP_RESEND_AFTER must be at least 1s"
        );
        ensure!(
            config.access_token_lifetime <= config.session_idle
                && config.session_idle <= config.session_longest,
            "ACCESS_TOKEN_LIFETIME, SESSION_IDLE and SESSION_LONGEST must go from short to long"
        );
        let jobs = jobs::insert_only(&system).context("job client")?;

        Ok(Self {
            lockout: Lockout::new(redis.clone(), config.lockout()).context("invalid LOCKOUT_*")?,
            otps: RedisOtpStore::new(redis.clone(), config.otp()).context("invalid OTP_*")?,
            hasher: Argon2Hasher::new(&config.hash()).context("invalid PASSWORD_HASH_*")?,
            accounts: PostgresAccounts::new(system.clone(), jobs.clone()),
            salary: PostgresSalary::new(
                db.clone(),
                system.clone(),
                jobs.clone(),
                config.payment_wait,
            ),
            run_now: PostgresRunNow::new(db.clone(), system.clone(), jobs),
            payments: config.payments(),
            sign_up: config.sign_up(),
            resend_code: config.resend_code(),
            log_in_per_ip: config.log_in_per_ip(),
            access_tokens: AccessTokens::new(&config.access_tokens())
                .context("invalid TOKEN_SECRET or ACCESS_TOKEN_LIFETIME")?,
            refresh_tokens: RedisRefreshTokens::new(redis.clone(), config.refresh_tokens())
                .context("invalid TOKEN_SECRET or SESSION_IDLE")?,
            sessions: PostgresSessions::new(db.clone(), system.clone(), config.sessions()),
            profiles: PostgresProfiles(db.clone()),
            wallets: PostgresWallets::new(db.clone(), system.clone(), config.max_wallets),
            beneficiaries: PostgresBeneficiaries::new(db.clone(), config.max_beneficiaries),
            rules: PostgresRules(db.clone()),
            split_runs: PostgresSplitHistory(db.clone()),
            movements: PostgresMovements(db.clone()),
            notifications: PostgresNotifications::new(db.clone(), system.clone()),
            admin: PostgresAdmin(system.clone()),
            verifications: PostgresVerifications::new(
                db.clone(),
                system.clone(),
                IdCipher::new(&config.id_encryption_key).context("invalid ID_ENCRYPTION_KEY")?,
            ),
            dojah: Dojah::new(&config.dojah()).context("invalid DOJAH_*")?,
            kyc: config.kyc(),
            flutterwave: Flutterwave::new(&config.flutterwave(), redis.clone())
                .context("invalid FLW_SECRET_KEY")?,
            bank_lookups: config.bank_lookups(),
            cookie: config.cookie(),
            limiter: RateLimiter::new(redis),
            db,
            system,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct KycSettings {
    /// Selfies a user may send before they're rejected.
    pub max_selfie_tries: u32,
    /// Checks of either kind, per person.
    pub checks: Limit,
}

#[derive(Debug, Clone, Copy)]
pub struct PaymentSettings {
    /// Tries at opening a salary account, per person.
    pub opens: Limit,
    /// Whether the provider's test bank may be asked to pay in. Sandbox only.
    pub test_payments: bool,
    pub test_payment_limit: Limit,
}

/// Build the whole HTTP app.
pub fn app(state: AppState, settings: HttpSettings) -> Router {
    let mut router = Router::new();
    for route in routes::all() {
        let mut handler = route.handler;
        if route.path == routes::users::verification::SELFIE_PATH {
            handler = handler.layer(DefaultBodyLimit::max(settings.max_selfie_bytes));
        }
        router = router.route(route.path, handler);
    }

    let router = router
        .fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async { ApiError::MethodNotAllowed })
        .with_state(state);
    middleware::protect(router, settings)
}
