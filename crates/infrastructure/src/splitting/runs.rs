//! Carrying out a split: the engine's plan, moved in the ledger and saved with its steps.

use application::Unavailable;
use domain::{
    identity::UserId,
    ledger::{AccountId, AccountKind, Posting, Reference, TransactionKind},
    notifications::NotificationKind,
    salary::PaymentId,
    shared::money::Money,
    splitting::{
        Destination, Priority, RuleId, RuleStatus, RunId, RunStatus, StepStatus, Trigger,
        engine::{self, Outcome, Plan, SplitRule, Step},
    },
};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{allocation, columns, destination};
use crate::{
    jobs::{Client, payouts::SendPayout},
    ledger,
    notifications::{Note, naira, notify},
};

/// What started a split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Started {
    Salary(PaymentId),
    /// The user asked for it.
    Manual,
}

/// A rule as it is now, with what the step keeps a copy of.
pub(crate) struct ActiveRule {
    pub(crate) rule: SplitRule,
    pub(crate) name: String,
    /// What the wallet or beneficiary is called now.
    pub(crate) destination_name: String,
    /// For a wallet: its account in the ledger.
    wallet_account: Option<Uuid>,
}

/// Split `available` of the user's salary account by their active rules, with
/// percentages taken of `base`. `None` when they have no active rules.
///
/// Call `one_at_a_time` first, so nothing else spends the salary account meanwhile.
/// **After an error, roll back.**
pub(crate) async fn run(
    tx: &mut Transaction<'static, Postgres>,
    jobs: &Client,
    user: UserId,
    started: Started,
    base: Money,
    available: Money,
) -> Result<Option<RunId>, Unavailable> {
    let rules = active_rules(tx, user).await?;
    if rules.is_empty() {
        return Ok(None);
    }
    let split: Vec<SplitRule> = rules.iter().map(|active| active.rule).collect();
    let plan = engine::plan(base, available, &split).map_err(Unavailable::new)?;

    let status = RunStatus::of(plan.steps.iter().map(step_status));
    let (trigger, payment) = match started {
        Started::Salary(payment) => (Trigger::Salary, Some(payment.0)),
        Started::Manual => (Trigger::Manual, None),
    };
    let run: Uuid = sqlx::query_scalar(
        "INSERT INTO split_runs (user_id, trigger, salary_payment_id, base_kobo, available_kobo,
                                 remainder_kobo, status, finished_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, CASE WHEN $7 = 'pending' THEN NULL ELSE now() END)
         RETURNING id",
    )
    .bind(user.0)
    .bind(trigger.as_str())
    .bind(payment)
    .bind(base.kobo())
    .bind(available.kobo())
    .bind(plan.remainder.kobo())
    .bind(status.as_str())
    .fetch_one(&mut **tx)
    .await
    .map_err(Unavailable::new)?;

    let salary = ledger::own_account(tx, user, AccountKind::Salary).await?;
    for (position, step) in (1_i16..).zip(&plan.steps) {
        let Some(active) = rules.iter().find(|active| active.rule.id == step.rule) else {
            return Err(Unavailable::new(sqlx::Error::RowNotFound));
        };
        let moved = match step.outcome {
            Outcome::Allocated(amount) => {
                let reference = format!("split:{run}:{position}");
                Some(take(tx, user, salary, active, &reference, amount).await?)
            }
            Outcome::InsufficientFunds { .. } | Outcome::TooSmall => None,
        };
        save_step(tx, user, run, position, active, step, moved).await?;
        if let (Outcome::Allocated(amount), Destination::Beneficiary(beneficiary)) =
            (step.outcome, step.destination)
        {
            let payout = start_payout(tx, user, (run, position), beneficiary.0, amount).await?;
            let job = jobs
                .insert(SendPayout { payout_id: payout })
                .tx(&mut *tx)
                .await;
            job.map_err(Unavailable::new)?;
        }
    }

    notify(
        tx,
        jobs,
        user,
        split_note(started, available, &plan, &rules),
    )
    .await?;
    Ok(Some(RunId(run)))
}

/// Save the transfer to make, with a copy of the beneficiary's bank details as they are.
async fn start_payout(
    tx: &mut Transaction<'_, Postgres>,
    user: UserId,
    (run, position): (Uuid, i16),
    beneficiary: Uuid,
    amount: Money,
) -> Result<Uuid, Unavailable> {
    sqlx::query_scalar(
        "INSERT INTO payouts (user_id, run_id, position, beneficiary_id, reference, amount_kobo,
                              bank_code, bank_name, account_number, account_name, narration)
         SELECT $1, $2, $3, id, 'payout-' || gen_random_uuid(), $4,
                bank_code, bank_name, account_number, account_name,
                coalesce(narration, 'PaySplit transfer')
         FROM beneficiaries WHERE id = $5 AND user_id = $1
         RETURNING id",
    )
    .bind(user.0)
    .bind(run)
    .bind(position)
    .bind(amount.kobo())
    .bind(beneficiary)
    .fetch_one(&mut **tx)
    .await
    .map_err(Unavailable::new)
}

/// Work out a run's status again from its steps, once a transfer has ended.
pub(crate) async fn settle(
    tx: &mut Transaction<'_, Postgres>,
    run: Uuid,
) -> Result<(), Unavailable> {
    let steps: Vec<String> = sqlx::query_scalar("SELECT status FROM split_steps WHERE run_id = $1")
        .bind(run)
        .fetch_all(&mut **tx)
        .await
        .map_err(Unavailable::new)?;
    let steps = steps.iter().map(|step| StepStatus::parse(step));
    let steps: Vec<StepStatus> = steps.collect::<Result<_, _>>().map_err(Unavailable::new)?;
    let status = RunStatus::of(steps);
    sqlx::query(
        "UPDATE split_runs
         SET status = $2, finished_at = CASE WHEN $2 = 'pending' THEN NULL ELSE now() END
         WHERE id = $1",
    )
    .bind(run)
    .bind(status.as_str())
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(Unavailable::new)
}

/// What the user is told about a split. The email leaves out the names they typed.
fn split_note(started: Started, available: Money, plan: &Plan, rules: &[ActiveRule]) -> Note {
    let (mut wallets, mut beneficiaries) = (0, 0);
    let mut skipped = Vec::new();
    for step in &plan.steps {
        match (step.outcome, step.destination) {
            (Outcome::Allocated(amount), Destination::Wallet(_)) => wallets += amount.kobo(),
            (Outcome::Allocated(amount), Destination::Beneficiary(_)) => {
                beneficiaries += amount.kobo();
            }
            _ => {
                let name = rules.iter().find(|active| active.rule.id == step.rule);
                skipped.extend(name.map(|active| active.name.clone()));
            }
        }
    }
    let shared = format!(
        "{} went to your wallets and {} is on its way to your beneficiaries. {} stayed in \
         your salary account.",
        naira(wallets),
        naira(beneficiaries),
        naira(plan.remainder.kobo()),
    );
    let (kind, title, opening) = match started {
        Started::Salary(_) => (
            NotificationKind::SalarySplit,
            "Your salary was split",
            format!(
                "{} arrived in your salary account.",
                naira(available.kobo())
            ),
        ),
        Started::Manual => (
            NotificationKind::SplitRun,
            "Your split ran",
            format!("You split {}.", naira(available.kobo())),
        ),
    };
    let email_body = match skipped.len() {
        0 => format!("{opening} {shared}"),
        1 => format!("{opening} {shared} 1 rule was skipped."),
        many => format!("{opening} {shared} {many} rules were skipped."),
    };
    let body = if skipped.is_empty() {
        format!("{opening} {shared}")
    } else {
        format!("{opening} {shared} Skipped: {}.", skipped.join(", "))
    };
    Note {
        kind,
        title: title.to_owned(),
        body,
        email_body,
    }
}

pub(crate) fn step_status(step: &Step) -> StepStatus {
    match (step.outcome, step.destination) {
        (Outcome::Allocated(_), Destination::Wallet(_)) => StepStatus::Allocated,
        (Outcome::Allocated(_), Destination::Beneficiary(_)) => StepStatus::Pending,
        (Outcome::InsufficientFunds { .. }, _) => StepStatus::InsufficientFunds,
        (Outcome::TooSmall, _) => StepStatus::TooSmall,
    }
}

/// Move a rule's share out of the salary account: into its wallet, or into the user's
/// payout account until the transfer to the beneficiary is done.
async fn take(
    tx: &mut Transaction<'_, Postgres>,
    user: UserId,
    salary: AccountId,
    active: &ActiveRule,
    reference: &str,
    amount: Money,
) -> Result<Uuid, Unavailable> {
    let (to, kind) = match (active.rule.destination, active.wallet_account) {
        (Destination::Wallet(_), Some(account)) => {
            (AccountId(account), TransactionKind::WalletAllocation)
        }
        (Destination::Beneficiary(_), _) => (
            ledger::own_account(tx, user, AccountKind::Payout).await?,
            TransactionKind::PayoutStarted,
        ),
        (Destination::Wallet(_), None) => {
            return Err(Unavailable::new(sqlx::Error::RowNotFound));
        }
    };
    let reference = Reference::parse(reference).map_err(Unavailable::new)?;
    let posting = Posting::transfer(user, kind, reference, (salary, to), amount);
    let posting = posting.map_err(Unavailable::new)?;
    let transaction = ledger::post(tx, &posting).await;
    transaction.map(|id| id.0).map_err(Unavailable::new)
}

async fn save_step(
    tx: &mut Transaction<'_, Postgres>,
    user: UserId,
    run: Uuid,
    position: i16,
    active: &ActiveRule,
    step: &Step,
    moved: Option<Uuid>,
) -> Result<(), Unavailable> {
    let (requested, left) = match step.outcome {
        Outcome::Allocated(amount) => (amount.kobo(), None),
        Outcome::InsufficientFunds {
            requested,
            available,
        } => (requested.kobo(), Some(available.kobo())),
        Outcome::TooSmall => (0, None),
    };
    let (wallet, beneficiary) = columns(step.destination);
    sqlx::query(
        "INSERT INTO split_steps (run_id, position, user_id, rule_id, rule_name, priority,
                                  wallet_id, beneficiary_id, requested_kobo, available_kobo,
                                  status, ledger_transaction_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(run)
    .bind(position)
    .bind(user.0)
    .bind(step.rule.0)
    .bind(&active.name)
    .bind(i16::from(active.rule.priority.get()))
    .bind(wallet)
    .bind(beneficiary)
    .bind(requested)
    .bind(left)
    .bind(step_status(step).as_str())
    .bind(moved)
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(Unavailable::new)
}

type RuleRow = (
    Uuid,
    String,
    Option<Uuid>,
    Option<Uuid>,
    Option<i64>,
    Option<i32>,
    i16,
    Option<Uuid>,
    String,
);

/// Oldest first, which settles ties in priority.
pub(crate) async fn active_rules(
    tx: &mut Transaction<'_, Postgres>,
    user: UserId,
) -> Result<Vec<ActiveRule>, Unavailable> {
    let rows: Vec<RuleRow> = sqlx::query_as(
        "SELECT r.id, r.name, r.wallet_id, r.beneficiary_id, r.fixed_kobo, r.basis_points,
                r.priority, w.account_id, coalesce(w.name, b.name)
         FROM split_rules r
         LEFT JOIN wallets w ON w.id = r.wallet_id
         LEFT JOIN beneficiaries b ON b.id = r.beneficiary_id
         WHERE r.user_id = $1 AND r.status = 'active' AND r.removed_at IS NULL
         ORDER BY r.created_at, r.id",
    )
    .bind(user.0)
    .fetch_all(&mut **tx)
    .await
    .map_err(Unavailable::new)?;

    rows.into_iter()
        .map(
            |(id, name, wallet, beneficiary, fixed, points, priority, account, called)| {
                Ok(ActiveRule {
                    rule: SplitRule {
                        id: RuleId(id),
                        destination: destination(wallet, beneficiary)?,
                        allocation: allocation(fixed, points)?,
                        priority: Priority::parse(priority.into()).map_err(Unavailable::new)?,
                        status: RuleStatus::Active,
                    },
                    name,
                    destination_name: called,
                    wallet_account: account,
                })
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use application::payouts::Payouts;
    use domain::{
        identity::UserId,
        ledger::{AccountId, AccountKind, Posting, Reference, TransactionKind},
        payouts::PayoutId,
        salary::PaymentId,
        shared::money::Money,
        splitting::RunId,
    };
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::{Started, run};
    use crate::{
        jobs::{Client, insert_only},
        ledger,
        payouts::PostgresPayouts,
        postgres::{self, AppPool, SystemPool, log_in, one_at_a_time},
    };

    fn money(kobo: i64) -> Money {
        Money::from_kobo(kobo).expect("valid")
    }

    fn jobs(system: &SystemPool) -> Client {
        insert_only(system).expect("valid")
    }

    /// A user with `kobo` in their salary account. With River's tables too.
    async fn user_paid(pool: &PgPool, kobo: i64) -> UserId {
        postgres::migrate(pool).await.expect("migrations");
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, first_name, last_name)
             VALUES ($1, 'Ada', 'Obi') RETURNING id",
        )
        .bind(format!("{}@x.com", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("added");
        let user = UserId(id);

        let system = SystemPool::for_tests(pool).await;
        let mut tx = system.pool().begin().await.expect("begun");
        let salary = ledger::own_account(&mut tx, user, AccountKind::Salary).await;
        let provider: Uuid =
            sqlx::query_scalar("SELECT id FROM ledger_accounts WHERE kind = 'provider'")
                .fetch_one(&mut *tx)
                .await
                .expect("ours");
        let reference = Reference::parse(&format!("salary:test:{id}")).expect("valid");
        let posting = Posting::transfer(
            user,
            TransactionKind::SalaryReceived,
            reference,
            (AccountId(provider), salary.expect("opened")),
            money(kobo),
        );
        let posting = posting.expect("balanced");
        ledger::post(&mut tx, &posting).await.expect("posted");
        tx.commit().await.expect("committed");
        user
    }

    /// Its id, and its account in the ledger.
    async fn wallet(pool: &PgPool, user: UserId, name: &str) -> (Uuid, AccountId) {
        let system = SystemPool::for_tests(pool).await;
        let mut db = system.pool().acquire().await.expect("connection");
        let account = ledger::open_account(&mut db, user, AccountKind::Wallet).await;
        let account = account.expect("opened");
        let id = sqlx::query_scalar(
            "INSERT INTO wallets (user_id, account_id, name, category)
             VALUES ($1, $2, $3, 'savings') RETURNING id",
        )
        .bind(user.0)
        .bind(account.0)
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("added");
        (id, account)
    }

    async fn beneficiary(pool: &PgPool, user: UserId) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO beneficiaries
                (user_id, name, category, bank_code, bank_name, account_number, account_name)
             VALUES ($1, 'Mum', 'family', '044', 'Access Bank', '0690000031', 'Ngozi Obi')
             RETURNING id",
        )
        .bind(user.0)
        .fetch_one(pool)
        .await
        .expect("added")
    }

    /// How much a rule takes: a fixed number of kobo, or basis points.
    enum Takes {
        Kobo(i64),
        Points(i32),
    }

    async fn rule(
        pool: &PgPool,
        user: UserId,
        name: &str,
        to: (Option<Uuid>, Option<Uuid>),
        takes: Takes,
        priority: i16,
        status: &str,
    ) {
        let (fixed, points) = match takes {
            Takes::Kobo(kobo) => (Some(kobo), None),
            Takes::Points(points) => (None, Some(points)),
        };
        sqlx::query(
            "INSERT INTO split_rules (user_id, name, wallet_id, beneficiary_id, fixed_kobo,
                                      basis_points, priority, status)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(user.0)
        .bind(name)
        .bind(to.0)
        .bind(to.1)
        .bind(fixed)
        .bind(points)
        .bind(priority)
        .bind(status)
        .execute(pool)
        .await
        .expect("added");
    }

    async fn payment(pool: &PgPool, user: UserId) -> PaymentId {
        let id = sqlx::query_scalar(
            "INSERT INTO salary_payments (user_id, reference, requested_kobo, expires_at)
             VALUES ($1, $2, 100, now()) RETURNING id",
        )
        .bind(user.0)
        .bind(format!("test-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await;
        PaymentId(id.expect("added"))
    }

    /// Split `kobo` of a payment's money, as the system does once it has arrived.
    async fn split(pool: &PgPool, user: UserId, paid: PaymentId, kobo: i64) -> Option<RunId> {
        let system = SystemPool::for_tests(pool).await;
        let mut tx = system.pool().begin().await.expect("begun");
        one_at_a_time(&mut tx, user).await.expect("locked");
        let started = Started::Salary(paid);
        let jobs = jobs(&system);
        let done = run(&mut tx, &jobs, user, started, money(kobo), money(kobo)).await;
        let done = done.expect("split");
        tx.commit().await.expect("committed");
        done
    }

    async fn balance(pool: &PgPool, user: UserId, account: AccountId) -> i64 {
        let mut db = pool.acquire().await.expect("connection");
        let money = ledger::balance(&mut db, user, account).await.expect("read");
        money.expect("theirs").kobo()
    }

    async fn own(pool: &PgPool, user: UserId, kind: AccountKind) -> AccountId {
        let mut db = pool.acquire().await.expect("connection");
        ledger::own_account(&mut db, user, kind)
            .await
            .expect("found")
    }

    type StepRow = (i16, String, String, i64, Option<i64>, bool);

    async fn steps(pool: &PgPool, run: RunId) -> Vec<StepRow> {
        sqlx::query_as(
            "SELECT position, rule_name, status, requested_kobo, available_kobo,
                    ledger_transaction_id IS NOT NULL
             FROM split_steps WHERE run_id = $1 ORDER BY position",
        )
        .bind(run.0)
        .fetch_all(pool)
        .await
        .expect("read")
    }

    async fn run_row(pool: &PgPool, run: RunId) -> (String, String, i64, bool) {
        sqlx::query_as(
            "SELECT trigger, status, remainder_kobo, finished_at IS NOT NULL
             FROM split_runs WHERE id = $1",
        )
        .bind(run.0)
        .fetch_one(pool)
        .await
        .expect("read")
    }

    #[sqlx::test(migrations = false)]
    async fn a_salary_is_shared_out_and_each_step_is_kept(pool: PgPool) {
        let ada = user_paid(&pool, 100_000).await;
        let (rent, rent_account) = wallet(&pool, ada, "Rent").await;
        let (trips, trips_account) = wallet(&pool, ada, "Trips").await;
        let (spare, spare_account) = wallet(&pool, ada, "Spare").await;
        let mum = beneficiary(&pool, ada).await;
        rule(
            &pool,
            ada,
            "Rent",
            (Some(rent), None),
            Takes::Kobo(30_000),
            1,
            "active",
        )
        .await;
        rule(
            &pool,
            ada,
            "Mum",
            (None, Some(mum)),
            Takes::Points(5_000),
            2,
            "active",
        )
        .await;
        rule(
            &pool,
            ada,
            "Trips",
            (Some(trips), None),
            Takes::Kobo(40_000),
            3,
            "active",
        )
        .await;
        rule(
            &pool,
            ada,
            "Spare",
            (Some(spare), None),
            Takes::Kobo(1_000),
            1,
            "paused",
        )
        .await;

        let paid = payment(&pool, ada).await;
        let done = split(&pool, ada, paid, 100_000).await.expect("a run");

        assert_eq!(
            steps(&pool, done).await,
            [
                (1, "Rent".into(), "allocated".into(), 30_000, None, true),
                (2, "Mum".into(), "pending".into(), 50_000, None, true),
                (
                    3,
                    "Trips".into(),
                    "insufficient_funds".into(),
                    40_000,
                    Some(20_000),
                    false
                ),
            ]
        );
        // The transfer to Mum hasn't gone yet.
        assert_eq!(
            run_row(&pool, done).await,
            ("salary".into(), "pending".into(), 20_000, false)
        );

        let salary = own(&pool, ada, AccountKind::Salary).await;
        let payout = own(&pool, ada, AccountKind::Payout).await;
        assert_eq!(balance(&pool, ada, salary).await, 20_000);
        assert_eq!(balance(&pool, ada, rent_account).await, 30_000);
        assert_eq!(balance(&pool, ada, payout).await, 50_000);
        assert_eq!(balance(&pool, ada, trips_account).await, 0);
        assert_eq!(balance(&pool, ada, spare_account).await, 0);
    }

    #[sqlx::test(migrations = false)]
    async fn without_active_rules_nothing_runs(pool: PgPool) {
        let ada = user_paid(&pool, 100_000).await;
        let (rent, _) = wallet(&pool, ada, "Rent").await;
        rule(
            &pool,
            ada,
            "Rent",
            (Some(rent), None),
            Takes::Kobo(30_000),
            1,
            "paused",
        )
        .await;

        let paid = payment(&pool, ada).await;
        assert_eq!(split(&pool, ada, paid, 100_000).await, None);
        let salary = own(&pool, ada, AccountKind::Salary).await;
        assert_eq!(balance(&pool, ada, salary).await, 100_000);
    }

    #[sqlx::test(migrations = false)]
    async fn a_run_where_nothing_fits_has_failed_and_moves_nothing(pool: PgPool) {
        let ada = user_paid(&pool, 100_000).await;
        let (rent, _) = wallet(&pool, ada, "Rent").await;
        rule(
            &pool,
            ada,
            "Rent",
            (Some(rent), None),
            Takes::Kobo(200_000),
            1,
            "active",
        )
        .await;

        let paid = payment(&pool, ada).await;
        let done = split(&pool, ada, paid, 100_000).await.expect("a run");
        assert_eq!(
            run_row(&pool, done).await,
            ("salary".into(), "failed".into(), 100_000, true)
        );
        let salary = own(&pool, ada, AccountKind::Salary).await;
        assert_eq!(balance(&pool, ada, salary).await, 100_000);
    }

    #[sqlx::test(migrations = false)]
    async fn a_payment_is_split_only_once(pool: PgPool) {
        let ada = user_paid(&pool, 100_000).await;
        let (rent, rent_account) = wallet(&pool, ada, "Rent").await;
        rule(
            &pool,
            ada,
            "Rent",
            (Some(rent), None),
            Takes::Kobo(30_000),
            1,
            "active",
        )
        .await;
        let paid = payment(&pool, ada).await;
        split(&pool, ada, paid, 100_000).await.expect("a run");

        let system = SystemPool::for_tests(&pool).await;
        let mut tx = system.pool().begin().await.expect("begun");
        let jobs = jobs(&system);
        let again = run(
            &mut tx,
            &jobs,
            ada,
            Started::Salary(paid),
            money(100_000),
            money(100_000),
        );
        assert!(again.await.is_err());
        drop(tx);
        assert_eq!(balance(&pool, ada, rent_account).await, 30_000);
    }

    /// Ada's ₦1,000 split: ₦300 to her rent wallet, half to Mum. The payout's id.
    async fn split_with_a_payout(pool: &PgPool) -> (UserId, PayoutId, RunId) {
        let ada = user_paid(pool, 100_000).await;
        let (rent, _) = wallet(pool, ada, "Rent").await;
        let mum = beneficiary(pool, ada).await;
        let to_rent = (Some(rent), None);
        rule(pool, ada, "Rent", to_rent, Takes::Kobo(30_000), 1, "active").await;
        let to_mum = (None, Some(mum));
        rule(pool, ada, "Mum", to_mum, Takes::Points(5_000), 2, "active").await;
        let paid = payment(pool, ada).await;
        let done = split(pool, ada, paid, 100_000).await.expect("a run");

        let queued: Vec<String> = sqlx::query_scalar(
            "SELECT args->>'payout_id' FROM river_job WHERE kind = 'send_payout'",
        )
        .fetch_all(pool)
        .await
        .expect("read");
        assert_eq!(queued.len(), 1);
        let payout = PayoutId(queued[0].parse().expect("an id"));
        (ada, payout, done)
    }

    async fn statuses(pool: &PgPool, run: RunId) -> (String, Vec<String>) {
        let (_, status, ..) = run_row(pool, run).await;
        let steps = steps(pool, run).await;
        (status, steps.into_iter().map(|step| step.2).collect())
    }

    #[sqlx::test(migrations = false)]
    async fn a_payout_that_arrives_finishes_the_run(pool: PgPool) {
        let (ada, payout, done) = split_with_a_payout(&pool).await;
        let system = SystemPool::for_tests(&pool).await;
        let store = PostgresPayouts::new(system.clone(), jobs(&system));

        let transfer = store.waiting(payout).await.expect("read").expect("waiting");
        assert_eq!(transfer.amount, money(50_000));
        assert_eq!(
            (
                transfer.bank_code.as_str(),
                transfer.account_number.as_str()
            ),
            ("044", "0690000031")
        );
        for _ in 0..2 {
            store.sent(payout, "7", money(1_075)).await.expect("saved");
        }

        assert_eq!(
            statuses(&pool, done).await,
            ("successful".into(), vec!["allocated".into(), "sent".into()])
        );
        assert!(store.waiting(payout).await.expect("read").is_none());
        let payouts = own(&pool, ada, AccountKind::Payout).await;
        assert_eq!(balance(&pool, ada, payouts).await, 0);
        let fees: i64 = sqlx::query_scalar(
            "SELECT balance_kobo FROM ledger_balances b JOIN ledger_accounts a
             ON a.id = b.account_id WHERE a.kind = 'fees'",
        )
        .fetch_one(&pool)
        .await
        .expect("read");
        assert_eq!(fees, 1_075);
        // Once sent, a late failure changes nothing.
        store.failed(payout, Some("7")).await.expect("ignored");
        assert_eq!(balance(&pool, ada, payouts).await, 0);
    }

    #[sqlx::test(migrations = false)]
    async fn a_failed_payout_goes_back_to_the_salary_account(pool: PgPool) {
        let (ada, payout, done) = split_with_a_payout(&pool).await;
        let system = SystemPool::for_tests(&pool).await;
        let store = PostgresPayouts::new(system.clone(), jobs(&system));
        let salary = own(&pool, ada, AccountKind::Salary).await;
        assert_eq!(balance(&pool, ada, salary).await, 20_000);

        for _ in 0..2 {
            store.failed(payout, Some("8")).await.expect("saved");
        }
        assert_eq!(balance(&pool, ada, salary).await, 70_000);
        let payouts = own(&pool, ada, AccountKind::Payout).await;
        assert_eq!(balance(&pool, ada, payouts).await, 0);
        assert_eq!(
            statuses(&pool, done).await,
            (
                "partially_completed".into(),
                vec!["allocated".into(), "failed".into()]
            )
        );
    }

    #[sqlx::test(migrations = false)]
    async fn users_see_their_own_runs_and_cannot_write_them(pool: PgPool) {
        let ada = user_paid(&pool, 100_000).await;
        let obi = user_paid(&pool, 100_000).await;
        let (rent, _) = wallet(&pool, ada, "Rent").await;
        rule(
            &pool,
            ada,
            "Rent",
            (Some(rent), None),
            Takes::Kobo(30_000),
            1,
            "active",
        )
        .await;
        let paid = payment(&pool, ada).await;
        split(&pool, ada, paid, 100_000).await.expect("a run");

        let app = AppPool::new(log_in(&pool, "paysplit_app").await);
        let count = async |user, table: &str| -> i64 {
            let mut tx = app.begin(user).await.expect("begun");
            let query = format!("SELECT count(*) FROM {table}");
            sqlx::query_scalar(sqlx::AssertSqlSafe(query))
                .fetch_one(&mut *tx)
                .await
                .expect("counted")
        };
        assert_eq!(
            (
                count(ada, "split_runs").await,
                count(ada, "split_steps").await
            ),
            (1, 1)
        );
        assert_eq!(
            (
                count(obi, "split_runs").await,
                count(obi, "split_steps").await
            ),
            (0, 0)
        );

        for forbidden in [
            "UPDATE split_runs SET status = 'successful'",
            "UPDATE split_steps SET status = 'sent'",
            "INSERT INTO split_runs (user_id, trigger, base_kobo, available_kobo,
                                     remainder_kobo, status)
             VALUES (current_app_user(), 'manual', 1, 1, 1, 'failed')",
        ] {
            let mut tx = app.begin(ada).await.expect("begun");
            let result = sqlx::query(sqlx::AssertSqlSafe(forbidden))
                .execute(&mut *tx)
                .await;
            assert!(result.is_err(), "{forbidden}");
        }
    }
}
