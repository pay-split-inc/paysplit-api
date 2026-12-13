//! Salary accounts and payments, in Postgres. Users can read their own; only the system
//! opens accounts and records payments.

use std::time::Duration;

use application::{
    Unavailable,
    salary::{
        AccountHolder, CollectionAccount, Paid, PayDay, SalaryAccount, SalaryAccounts,
        SalaryPayment, Waiting,
    },
};
use domain::{
    identity::UserId,
    ledger::{AccountId, AccountKind, Entry, Posting, Reference, Side, TransactionKind},
    notifications::NotificationKind,
    salary::{PaymentId, PaymentStatus},
    shared::{amount::Amount, money::Money},
};
use sqlx::{PgConnection, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    jobs::{Client, salary::ConfirmSalaryPayment},
    ledger,
    notifications::{Note, naira, notify},
    postgres::{AppPool, SystemPool},
    splitting::{self, runs::Started},
};

/// How many payments a user sees.
const RECENT: i64 = 50;

#[derive(Debug, Clone)]
pub struct PostgresSalary {
    app: AppPool,
    system: SystemPool,
    jobs: Client,
    /// How long a payment is waited for before it's given up on.
    wait: Duration,
}

impl PostgresSalary {
    #[must_use]
    pub fn new(app: AppPool, system: SystemPool, jobs: Client, wait: Duration) -> Self {
        Self {
            app,
            system,
            jobs,
            wait,
        }
    }

    async fn system_tx(&self) -> Result<Transaction<'static, Postgres>, Unavailable> {
        riverqueue::database::begin_postgres(self.system.pool())
            .await
            .map_err(Unavailable::new)
    }
}

type AccountRow = (String, String, i64, OffsetDateTime, Option<i16>);
type PaymentRow = (Uuid, String, i64, Option<i64>, OffsetDateTime);

impl SalaryAccounts for PostgresSalary {
    async fn find(&self, user: UserId) -> Result<Option<SalaryAccount>, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        let row: Option<AccountRow> = sqlx::query_as(
            "SELECT s.account_number, s.bank_name, b.balance_kobo, s.created_at, s.expected_pay_day
             FROM salary_accounts s JOIN ledger_balances b ON b.account_id = s.ledger_account_id
             WHERE s.user_id = $1",
        )
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        row.map(
            |(account_number, bank_name, balance, created_at, pay_day)| {
                let pay_day = pay_day.map(|day| PayDay::parse(day.into())).transpose();
                Ok(SalaryAccount {
                    account_number,
                    bank_name,
                    balance: Money::from_kobo(balance).map_err(Unavailable::new)?,
                    created_at,
                    expected_pay_day: pay_day.map_err(Unavailable::new)?,
                })
            },
        )
        .transpose()
    }

    async fn set_pay_day(
        &self,
        user: UserId,
        day: Option<PayDay>,
    ) -> Result<Option<SalaryAccount>, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        sqlx::query("UPDATE salary_accounts SET expected_pay_day = $2 WHERE user_id = $1")
            .bind(user.0)
            .bind(day.map(|day| i16::from(day.get())))
            .execute(&mut *tx)
            .await
            .map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)?;
        self.find(user).await
    }

    async fn holder(&self, user: UserId) -> Result<AccountHolder, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        let (first_name, last_name, email): (String, String, String) =
            sqlx::query_as("SELECT first_name, last_name, email::text FROM users WHERE id = $1")
                .bind(user.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(Unavailable::new)?;
        Ok(AccountHolder {
            first_name,
            last_name,
            email,
        })
    }

    async fn save(
        &self,
        user: UserId,
        account: &CollectionAccount,
        reference: &str,
    ) -> Result<SalaryAccount, Unavailable> {
        let mut tx = self.system_tx().await?;
        crate::postgres::one_at_a_time(&mut tx, user).await?;

        let has: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM salary_accounts WHERE user_id = $1)")
                .bind(user.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(Unavailable::new)?;
        if !has {
            let ledger_account = ledger::own_account(&mut tx, user, AccountKind::Salary).await?;
            sqlx::query(
                "INSERT INTO salary_accounts
                    (user_id, ledger_account_id, provider_reference, account_number, bank_name)
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(user.0)
            .bind(ledger_account.0)
            .bind(reference)
            .bind(&account.account_number)
            .bind(&account.bank_name)
            .execute(&mut *tx)
            .await
            .map_err(Unavailable::new)?;
        }
        tx.commit().await.map_err(Unavailable::new)?;

        let saved = self.find(user).await?;
        saved.ok_or_else(|| Unavailable::new(sqlx::Error::RowNotFound))
    }

    async fn start_payment(
        &self,
        user: UserId,
        amount: Amount,
    ) -> Result<(SalaryPayment, String), Unavailable> {
        let reference = format!("test-{}", Uuid::new_v4());
        let wait = time::Duration::try_from(self.wait).map_err(Unavailable::new)?;

        let mut tx = self.system_tx().await?;
        let (id, created_at): (Uuid, OffsetDateTime) = sqlx::query_as(
            "INSERT INTO salary_payments (user_id, reference, requested_kobo, expires_at)
             VALUES ($1, $2, $3, now() + $4) RETURNING id, created_at",
        )
        .bind(user.0)
        .bind(&reference)
        .bind(amount.money().kobo())
        .bind(wait)
        .fetch_one(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let job = ConfirmSalaryPayment { payment_id: id };
        let job = self.jobs.insert(job).tx(&mut tx).await;
        job.map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)?;

        let payment = SalaryPayment {
            id: PaymentId(id),
            status: PaymentStatus::Pending,
            requested: amount,
            amount: None,
            created_at,
        };

        Ok((payment, reference))
    }

    async fn waiting(&self, payment: PaymentId) -> Result<Option<Waiting>, Unavailable> {
        let row: Option<(Uuid, String, String, OffsetDateTime)> = sqlx::query_as(
            "SELECT user_id, reference, status, expires_at FROM salary_payments WHERE id = $1",
        )
        .bind(payment.0)
        .fetch_optional(self.system.pool())
        .await
        .map_err(Unavailable::new)?;

        row.map(|(user, reference, status, expires_at)| {
            Ok(Waiting {
                user: UserId(user),
                reference,
                status: PaymentStatus::parse(&status).map_err(Unavailable::new)?,
                expires_at,
            })
        })
        .transpose()
    }

    async fn receive(&self, payment: PaymentId, paid: &Paid) -> Result<(), Unavailable> {
        let mut tx = self.system_tx().await?;
        // Two checks of the same payment at once: the second waits, then sees it's done.
        let row: Option<(Uuid, String)> =
            sqlx::query_as("SELECT user_id, status FROM salary_payments WHERE id = $1 FOR UPDATE")
                .bind(payment.0)
                .fetch_optional(&mut *tx)
                .await
                .map_err(Unavailable::new)?;
        let Some((user, status)) = row else {
            return Ok(());
        };
        if status != PaymentStatus::Pending.as_str() {
            return Ok(());
        }
        let user = UserId(user);
        // A split started by the user waits for this one, and then sees the money.
        crate::postgres::one_at_a_time(&mut tx, user).await?;

        let salary: Uuid =
            sqlx::query_scalar("SELECT ledger_account_id FROM salary_accounts WHERE user_id = $1")
                .bind(user.0)
                .fetch_one(&mut *tx)
                .await
                .map_err(Unavailable::new)?;
        let posting = salary_posting(&mut tx, user, AccountId(salary), paid).await?;
        let transaction = ledger::post(&mut tx, &posting)
            .await
            .map_err(Unavailable::new)?;

        sqlx::query(
            "UPDATE salary_payments
             SET status = 'received', amount_kobo = $2, fee_kobo = $3, provider_id = $4,
                 ledger_transaction_id = $5, finished_at = now()
             WHERE id = $1",
        )
        .bind(payment.0)
        .bind(paid.amount.kobo())
        .bind(paid.fee.kobo())
        .bind(&paid.provider_id)
        .bind(transaction.0)
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        // Shared out at once, so the money is never there unsplit for something else to use.
        let started = Started::Salary(payment);
        let jobs = &self.jobs;
        let split = splitting::runs::run(&mut tx, jobs, user, started, paid.amount, paid.amount);
        if split.await?.is_none() {
            let text = format!(
                "{} arrived in your salary account. No split rule is on, so all of it is still \
                 there.",
                naira(paid.amount.kobo())
            );
            let note = Note {
                kind: NotificationKind::SalaryReceived,
                title: "Your salary arrived".to_owned(),
                body: text.clone(),
                email_body: text,
            };
            notify(&mut tx, jobs, user, note).await?;
        }
        tx.commit().await.map_err(Unavailable::new)
    }

    async fn fail(&self, payment: PaymentId) -> Result<(), Unavailable> {
        sqlx::query(
            "UPDATE salary_payments SET status = 'failed', finished_at = now()
             WHERE id = $1 AND status = 'pending'",
        )
        .bind(payment.0)
        .execute(self.system.pool())
        .await
        .map(|_| ())
        .map_err(Unavailable::new)
    }

    async fn payments(&self, user: UserId) -> Result<Vec<SalaryPayment>, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        let rows: Vec<PaymentRow> = sqlx::query_as(
            "SELECT id, status, requested_kobo, amount_kobo, created_at FROM salary_payments
             WHERE user_id = $1 ORDER BY created_at DESC, id LIMIT $2",
        )
        .bind(user.0)
        .bind(RECENT)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let payment = |(id, status, requested, amount, created_at): PaymentRow| {
            Ok(SalaryPayment {
                id: PaymentId(id),
                status: PaymentStatus::parse(&status).map_err(Unavailable::new)?,
                requested: Amount::from_kobo(requested).map_err(Unavailable::new)?,
                amount: amount
                    .map(Money::from_kobo)
                    .transpose()
                    .map_err(Unavailable::new)?,
                created_at,
            })
        };
        rows.into_iter().map(payment).collect()
    }
}

/// The user is owed all that was paid. What the provider kept is our cost, not theirs.
async fn salary_posting(
    db: &mut PgConnection,
    user: UserId,
    salary: AccountId,
    paid: &Paid,
) -> Result<Posting, Unavailable> {
    let ours: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, kind FROM ledger_accounts WHERE user_id IS NULL AND kind IN ('provider', 'fees')",
    )
    .fetch_all(db)
    .await
    .map_err(Unavailable::new)?;

    let account = |kind: &str| {
        let found = ours.iter().find(|(_, found)| found == kind);
        found.map(|(id, _)| AccountId(*id))
    };
    let (Some(provider), Some(fees)) = (account("provider"), account("fees")) else {
        return Err(Unavailable::new(sqlx::Error::RowNotFound));
    };

    let settled = paid
        .amount
        .checked_sub(paid.fee)
        .map_err(Unavailable::new)?;
    let entries = [
        (salary, Side::Credit, paid.amount),
        (provider, Side::Debit, settled),
        (fees, Side::Debit, paid.fee),
    ];
    let entries = entries
        .into_iter()
        .filter(|(_, _, amount)| amount.kobo() > 0);
    let entries = entries.map(|(account, side, amount)| Entry {
        account,
        side,
        amount,
    });
    // The provider's id, so the same payment can never be credited twice.
    let reference = format!("salary:flw:{}", paid.provider_id);
    let reference = Reference::parse(&reference).map_err(Unavailable::new)?;
    let posting = Posting::new(
        user,
        TransactionKind::SalaryReceived,
        reference,
        entries.collect(),
    );
    posting.map_err(Unavailable::new)
}

#[cfg(test)]
mod tests {
    use application::salary::{CollectionAccount, Paid, SalaryAccounts};
    use domain::{
        identity::UserId,
        salary::{PaymentId, PaymentStatus},
        shared::{amount::Amount, money::Money},
    };
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::{Duration, PostgresSalary};
    use crate::{
        jobs::insert_only,
        postgres::{self, AppPool, SystemPool, log_in},
    };

    /// With River's tables too.
    async fn store(pool: &PgPool, wait: Duration) -> PostgresSalary {
        postgres::migrate(pool).await.expect("migrations");
        let system = SystemPool::for_tests(pool).await;
        let app = AppPool::new(log_in(pool, "paysplit_app").await);
        let jobs = insert_only(&system).expect("valid client");
        PostgresSalary::new(app, system, jobs, wait)
    }

    async fn add_user(pool: &PgPool) -> UserId {
        let id = sqlx::query_scalar(
            "INSERT INTO users (email, first_name, last_name)
             VALUES ($1, 'Ada', 'Obi') RETURNING id",
        )
        .bind(format!("{}@x.com", Uuid::new_v4()))
        .fetch_one(pool)
        .await;
        UserId(id.expect("added"))
    }

    fn account(number: &str) -> CollectionAccount {
        CollectionAccount {
            account_number: number.to_owned(),
            bank_name: "Mock Bank".to_owned(),
        }
    }

    fn money(kobo: i64) -> Money {
        Money::from_kobo(kobo).expect("valid")
    }

    fn paid(provider_id: &str, kobo: i64, fee: i64) -> Paid {
        Paid {
            provider_id: provider_id.to_owned(),
            amount: money(kobo),
            fee: money(fee),
        }
    }

    /// Our own accounts' balances: what the provider holds, and what it has charged.
    async fn ours(pool: &PgPool) -> (i64, i64) {
        sqlx::query_as(
            "SELECT sum(balance_kobo) FILTER (WHERE a.kind = 'provider')::bigint,
                    sum(balance_kobo) FILTER (WHERE a.kind = 'fees')::bigint
             FROM ledger_balances b JOIN ledger_accounts a ON a.id = b.account_id
             WHERE a.user_id IS NULL",
        )
        .fetch_one(pool)
        .await
        .expect("balances")
    }

    #[sqlx::test(migrations = false)]
    async fn a_user_has_one_salary_account_and_sees_only_their_own(pool: PgPool) {
        let store = store(&pool, Duration::from_hours(1)).await;
        let (ada, obi) = (add_user(&pool).await, add_user(&pool).await);
        assert_eq!(store.find(ada).await.expect("found"), None);

        let first = store.save(ada, &account("0067100155"), "account-1").await;
        let first = first.expect("saved");
        assert_eq!(first.account_number, "0067100155");
        assert_eq!(first.balance, money(0));
        // A second one, such as from two clicks at once, keeps the first.
        let again = store.save(ada, &account("0067100156"), "account-2").await;
        assert_eq!(again.expect("saved"), first);

        assert_eq!(store.find(obi).await.expect("found"), None);
        let holder = store.holder(ada).await.expect("found");
        assert_eq!(
            (holder.first_name.as_str(), holder.last_name.as_str()),
            ("Ada", "Obi")
        );
    }

    #[sqlx::test(migrations = false)]
    async fn a_payment_is_credited_once_with_the_fee_as_our_cost(pool: PgPool) {
        let store = store(&pool, Duration::from_hours(1)).await;
        let ada = add_user(&pool).await;
        store
            .save(ada, &account("0067100155"), "account-1")
            .await
            .expect("saved");

        let amount = Amount::from_kobo(250_000).expect("valid");
        let (payment, reference) = store.start_payment(ada, amount).await.expect("started");
        assert_eq!(payment.status, PaymentStatus::Pending);
        let job: String = sqlx::query_scalar("SELECT args->>'payment_id' FROM river_job")
            .fetch_one(&pool)
            .await
            .expect("a job");
        assert_eq!(job, payment.id.0.to_string());

        let waiting = store
            .waiting(payment.id)
            .await
            .expect("found")
            .expect("there");
        assert_eq!((waiting.user, waiting.reference), (ada, reference));

        let paid_in = paid("10670223", 250_000, 3_500);
        for _ in 0..2 {
            store.receive(payment.id, &paid_in).await.expect("received");
        }
        let account = store.find(ada).await.expect("found").expect("there");
        assert_eq!(account.balance, money(250_000));
        assert_eq!(ours(&pool).await, (246_500, 3_500));

        let payments = store.payments(ada).await.expect("listed");
        assert_eq!(payments.len(), 1);
        assert_eq!(
            (payments[0].status, payments[0].amount),
            (PaymentStatus::Received, Some(money(250_000)))
        );
        // Too late to fail once it's received.
        store.fail(payment.id).await.expect("ignored");
        let payments = store.payments(ada).await.expect("listed");
        assert_eq!(payments[0].status, PaymentStatus::Received);
    }

    #[sqlx::test(migrations = false)]
    async fn a_received_payment_is_split_once_by_the_active_rules(pool: PgPool) {
        let store = store(&pool, Duration::from_hours(1)).await;
        let ada = add_user(&pool).await;
        store
            .save(ada, &account("0067100155"), "account-1")
            .await
            .expect("saved");
        let wallet: Uuid = sqlx::query_scalar(
            "WITH account AS (INSERT INTO ledger_accounts (kind, user_id)
                              VALUES ('wallet', $1) RETURNING id)
             INSERT INTO wallets (user_id, account_id, name, category)
             SELECT $1, id, 'Rent', 'rent' FROM account RETURNING id",
        )
        .bind(ada.0)
        .fetch_one(&pool)
        .await
        .expect("added");
        sqlx::query(
            "INSERT INTO split_rules (user_id, name, wallet_id, basis_points, priority, status)
             VALUES ($1, 'Rent', $2, 1000, 1, 'active')",
        )
        .bind(ada.0)
        .bind(wallet)
        .execute(&pool)
        .await
        .expect("added");

        let amount = Amount::from_kobo(250_000).expect("valid");
        let (payment, _) = store.start_payment(ada, amount).await.expect("started");
        for _ in 0..2 {
            let paid_in = paid("10670223", 250_000, 3_500);
            store.receive(payment.id, &paid_in).await.expect("received");
        }

        // A tenth went to the wallet; the rest stays.
        let account = store.find(ada).await.expect("found").expect("there");
        assert_eq!(account.balance, money(225_000));
        let runs: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT salary_payment_id, status FROM split_runs")
                .fetch_all(&pool)
                .await
                .expect("read");
        assert_eq!(runs, [(payment.id.0, "successful".to_owned())]);
    }

    #[sqlx::test(migrations = false)]
    async fn one_provider_payment_cannot_be_credited_to_two_payments(pool: PgPool) {
        let store = store(&pool, Duration::from_hours(1)).await;
        let ada = add_user(&pool).await;
        store
            .save(ada, &account("0067100155"), "account-1")
            .await
            .expect("saved");
        let amount = Amount::from_kobo(100).expect("valid");
        let (one, _) = store.start_payment(ada, amount).await.expect("started");
        let (two, _) = store.start_payment(ada, amount).await.expect("started");

        store
            .receive(one.id, &paid("1", 100, 0))
            .await
            .expect("received");
        assert!(store.receive(two.id, &paid("1", 100, 0)).await.is_err());
        let account = store.find(ada).await.expect("found").expect("there");
        assert_eq!(account.balance, money(100));
    }

    #[sqlx::test(migrations = false)]
    async fn a_failed_payment_moves_no_money(pool: PgPool) {
        let store = store(&pool, Duration::from_hours(1)).await;
        let ada = add_user(&pool).await;
        store
            .save(ada, &account("0067100155"), "account-1")
            .await
            .expect("saved");
        let amount = Amount::from_kobo(100).expect("valid");
        let (payment, _) = store.start_payment(ada, amount).await.expect("started");

        store.fail(payment.id).await.expect("failed");
        // A late confirmation of a failed payment changes nothing.
        store
            .receive(payment.id, &paid("1", 100, 0))
            .await
            .expect("ignored");

        let payments = store.payments(ada).await.expect("listed");
        assert_eq!(payments[0].status, PaymentStatus::Failed);
        let account = store.find(ada).await.expect("found").expect("there");
        assert_eq!(account.balance, money(0));
        assert!(
            store
                .waiting(PaymentId(Uuid::new_v4()))
                .await
                .expect("ok")
                .is_none()
        );
    }

    #[sqlx::test(migrations = false)]
    async fn users_cannot_open_accounts_or_record_payments_themselves(pool: PgPool) {
        postgres::migrate(&pool).await.expect("migrations");
        let ada = add_user(&pool).await;
        let app = AppPool::new(log_in(&pool, "paysplit_app").await);
        for forbidden in [
            "INSERT INTO salary_payments (user_id, reference, requested_kobo, expires_at)
             VALUES (current_app_user(), 'mine', 100, now())",
            "UPDATE salary_payments SET status = 'received'",
            "INSERT INTO salary_accounts
                (user_id, ledger_account_id, provider_reference, account_number, bank_name)
             VALUES (current_app_user(), gen_random_uuid(), 'mine', '0000000000', 'Bank')",
        ] {
            let mut tx = app.begin(ada).await.expect("begun");
            let result = sqlx::query(sqlx::AssertSqlSafe(forbidden))
                .execute(&mut *tx)
                .await;
            assert!(result.is_err(), "{forbidden}");
        }
    }
}
