//! Start-up: settings, logging, database, server.

use std::net::{Ipv4Addr, SocketAddr};

use anyhow::Context;
use api::{AppState, config::Config, telemetry};
use infrastructure::{
    email::Brevo,
    flutterwave::Flutterwave,
    identity::PostgresContacts,
    jobs::{
        self,
        email::{Emailer, add_workers},
        payouts::PayoutSender,
        salary::PaymentChecker,
    },
    notifications::PostgresNotifications,
    otp::RedisOtpStore,
    payouts::PostgresPayouts,
    postgres::{self, AppPool, SystemPool},
    redis,
    salary::PostgresSalary,
};
use tokio::{net::TcpListener, signal};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok(); // `.env` only exists on your machine

    infrastructure::choose_tls();

    // `api make-admin <email>`: the only way to make an administrator.
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => run().await,
        Some("make-admin") => make_admin(args.next()).await,
        Some(other) => anyhow::bail!("unknown command {other:?}; the only one is make-admin"),
    }
}

/// Give an active user the admin role. Needs only `DATABASE_URL`, the owner's login.
async fn make_admin(email: Option<String>) -> anyhow::Result<()> {
    let email = email.context("usage: api make-admin <email>")?;
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL isn't set")?;
    let settings = postgres::PoolSettings {
        max_connections: 1,
        acquire_timeout: std::time::Duration::from_secs(10),
    };
    let owner = postgres::connect(&url.into(), &settings).context("invalid DATABASE_URL")?;
    postgres::migrate(&owner).await.context("migrating")?;
    let made = infrastructure::admin::make_admin(&owner, &email).await?;
    anyhow::ensure!(made, "no active user has the email {email}");
    println!("{email} is now an administrator.");
    Ok(())
}

async fn run() -> anyhow::Result<()> {
    let config = Config::load().context("invalid settings")?;
    telemetry::init(config.log_format);

    let owner =
        postgres::connect(&config.database_url, &config.pool()).context("invalid DATABASE_URL")?;
    postgres::migrate(&owner).await.context("migrating")?;
    owner.close().await;

    let db = postgres::connect(&config.database_app_url, &config.pool())
        .map(AppPool::new)
        .context("invalid DATABASE_APP_URL")?;
    db.check().await.context("DATABASE_APP_URL")?;

    let system = postgres::connect(&config.database_system_url, &config.pool())
        .map(SystemPool::new)
        .context("invalid DATABASE_SYSTEM_URL")?;
    system.check().await.context("DATABASE_SYSTEM_URL")?;

    let redis = redis::connect(&config.redis_url, &config.redis()).context("invalid REDIS_URL")?;
    let brevo = Brevo::new(config.brevo()).context("invalid BREVO_* or EMAIL_*")?;
    let emailer = Emailer {
        contacts: PostgresContacts(system.clone()),
        otps: RedisOtpStore::new(redis.clone(), config.otp()).context("invalid OTP_*")?,
        mailer: brevo.clone(),
        code_lifetime: config.otp_lifetime,
    };
    let mut workers = jobs::Workers::new();
    add_workers(&mut workers, emailer).context("job workers")?;
    let flutterwave =
        Flutterwave::new(&config.flutterwave(), redis.clone()).context("invalid FLW_SECRET_KEY")?;
    let checker = PaymentChecker {
        store: PostgresSalary::new(
            db.clone(),
            system.clone(),
            jobs::insert_only(&system).context("job client")?,
            config.payment_wait,
        ),
        provider: flutterwave.clone(),
        every: config.payment_check_every,
    };
    jobs::salary::add_workers(&mut workers, checker).context("job workers")?;
    let sender = PayoutSender {
        store: PostgresPayouts::new(
            system.clone(),
            jobs::insert_only(&system).context("job client")?,
        ),
        provider: flutterwave,
        every: config.payout_check_every,
    };
    jobs::payouts::add_workers(&mut workers, sender).context("job workers")?;
    let notifications = PostgresNotifications::new(db.clone(), system.clone());
    jobs::notifications::add_workers(&mut workers, notifications, brevo).context("job workers")?;
    let jobs = jobs::client(&system, workers, &config.jobs()).context("job client")?;

    let state = AppState::new(&config, db, system, redis)?;

    let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, config.port));

    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("can't listen on {addr}"))?;
    tracing::info!(%addr, "listening");

    let app = api::app(state, config.http());
    // Handlers can see the address each connection comes from.
    let app = app.into_make_service_with_connect_info::<SocketAddr>();

    let mut jobs = jobs.start().context("starting jobs")?;

    let server = axum::serve(listener, app).with_graceful_shutdown(shutdown_signal());
    tokio::select! {
        result = server => result.context("server error")?,
        // Without it no emails go out, so stop and let the host restart us.
        result = jobs.wait() => {
            result.context("jobs stopped")?;
            anyhow::bail!("jobs stopped");
        }
    }
    jobs.stop().await.context("stopping jobs")
}

/// Wait for Ctrl+C, or the SIGTERM a host sends before stopping us.
async fn shutdown_signal() {
    let terminate = async {
        match signal::unix::signal(signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };

    tokio::select! {
        _ = signal::ctrl_c() => {},
        () = terminate => {},
    }
    tracing::info!("shutting down");
}
