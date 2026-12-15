//! Infrastructure layer: databases, queues and outside providers.

pub mod admin;
pub mod destinations;
pub mod dojah;
pub mod email;
pub mod flutterwave;
pub mod identity;
pub mod jobs;
pub mod ledger;
pub mod lockout;
pub mod notifications;
pub mod otp;
pub mod payouts;
pub mod postgres;
pub mod rate_limit;
pub mod redis;
pub mod refresh;
pub mod salary;
pub mod splitting;
pub mod verification;

/// Use one TLS library for every connection. Our dependencies bring in two, and some
/// panic when nobody has chosen. Call it once, before connecting to anything.
pub fn choose_tls() {
    // Fails only if one is already chosen.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}
