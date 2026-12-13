//! The ledger, in Postgres. Call these inside the transaction that does the rest of the
//! work, so that either all of it is saved or none.

mod movements;

use application::{Unavailable, ledger::PostError};
use domain::{
    identity::UserId,
    ledger::{AccountId, AccountKind, Posting, Side, TransactionId},
    shared::money::Money,
};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

pub use movements::PostgresMovements;

pub async fn open_account(
    db: &mut PgConnection,
    user: UserId,
    kind: AccountKind,
) -> Result<AccountId, Unavailable> {
    sqlx::query_scalar("INSERT INTO ledger_accounts (kind, user_id) VALUES ($1, $2) RETURNING id")
        .bind(kind.as_str())
        .bind(user.0)
        .fetch_one(db)
        .await
        .map(AccountId)
        .map_err(Unavailable::new)
}

/// The user's one account of this kind, opened if they have none yet. Not for wallets,
/// which a user can have many of. Call `one_at_a_time` first, or two may be opened.
pub async fn own_account(
    db: &mut PgConnection,
    user: UserId,
    kind: AccountKind,
) -> Result<AccountId, Unavailable> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM ledger_accounts WHERE user_id = $1 AND kind = $2")
            .bind(user.0)
            .bind(kind.as_str())
            .fetch_optional(&mut *db)
            .await
            .map_err(Unavailable::new)?;
    match found {
        Some(id) => Ok(AccountId(id)),
        None => open_account(db, user, kind).await,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CloseError {
    #[error("the account has money in it")]
    NotEmpty,
    #[error(transparent)]
    Unavailable(#[from] Unavailable),
}

/// Stop `user`'s account being used. **After an error, roll back.**
pub async fn close_account(
    tx: &mut Transaction<'_, Postgres>,
    user: UserId,
    account: AccountId,
) -> Result<(), CloseError> {
    // Waits for any movement using it now, and makes later ones see that it's closed.
    sqlx::query("UPDATE ledger_accounts SET closed_at = now() WHERE id = $1 AND user_id = $2")
        .bind(account.0)
        .bind(user.0)
        .execute(&mut **tx)
        .await
        .map_err(Unavailable::new)?;

    match balance(tx, user, account).await? {
        Some(left) if left.kobo() > 0 => Err(CloseError::NotEmpty),
        _ => Ok(()),
    }
}

/// How much of `user`'s money is in `account`. `None` if it isn't theirs.
pub async fn balance(
    db: &mut PgConnection,
    user: UserId,
    account: AccountId,
) -> Result<Option<Money>, Unavailable> {
    let kobo: Option<i64> = sqlx::query_scalar(
        "SELECT balance_kobo FROM ledger_balances WHERE account_id = $1 AND user_id = $2",
    )
    .bind(account.0)
    .bind(user.0)
    .fetch_optional(db)
    .await
    .map_err(Unavailable::new)?;

    kobo.map(Money::from_kobo)
        .transpose()
        .map_err(Unavailable::new)
}

/// Save a movement of money. Saving the same one again changes nothing, and returns the
/// first one's id. **After an error, roll back.**
pub async fn post(
    tx: &mut Transaction<'_, Postgres>,
    posting: &Posting,
) -> Result<TransactionId, PostError> {
    // Claims the reference. If another request is saving it now, this waits for that one.
    let new: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO ledger_transactions (user_id, kind, reference, entry_count)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (reference) DO NOTHING RETURNING id",
    )
    .bind(posting.user().0)
    .bind(posting.kind().as_str())
    .bind(posting.reference().as_str())
    .bind(i32::try_from(posting.entries().len()).unwrap_or(i32::MAX))
    .fetch_optional(&mut **tx)
    .await
    .map_err(Unavailable::new)?;
    let Some(id) = new else {
        return already_saved(tx, posting).await;
    };

    lock_accounts(tx, posting).await?;
    check_funds(tx, posting).await?;

    let (accounts, sides, amounts) = columns(posting);
    sqlx::query(
        "INSERT INTO ledger_entries (transaction_id, account_id, side, amount_kobo)
         SELECT $1, * FROM unnest($2::uuid[], $3::text[], $4::bigint[])",
    )
    .bind(id)
    .bind(accounts)
    .bind(sides)
    .bind(amounts)
    .execute(&mut **tx)
    .await
    .map_err(Unavailable::new)?;

    Ok(TransactionId(id))
}

fn columns(posting: &Posting) -> (Vec<Uuid>, Vec<&'static str>, Vec<i64>) {
    let entries = posting.entries().iter();
    let account = entries.clone().map(|entry| entry.account.0).collect();

    let side = entries.clone().map(|entry| entry.side.as_str()).collect();

    let amount = entries.map(|entry| entry.amount.kobo()).collect();
    (account, side, amount)
}

/// The movement saved under this reference, if it's really the same one.
async fn already_saved(
    tx: &mut Transaction<'_, Postgres>,
    posting: &Posting,
) -> Result<TransactionId, PostError> {
    let (accounts, sides, amounts) = columns(posting);
    let same: Option<Uuid> = sqlx::query_scalar(
        "SELECT t.id FROM ledger_transactions t
         JOIN ledger_entries e ON e.transaction_id = t.id
         WHERE t.reference = $1 AND t.user_id = $2 AND t.kind = $3
         GROUP BY t.id
         HAVING array_agg(e.account_id ORDER BY e.account_id) = $4::uuid[]
            AND array_agg(e.side ORDER BY e.account_id) = $5::text[]
            AND array_agg(e.amount_kobo ORDER BY e.account_id) = $6::bigint[]",
    )
    .bind(posting.reference().as_str())
    .bind(posting.user().0)
    .bind(posting.kind().as_str())
    .bind(accounts)
    .bind(sides)
    .bind(amounts)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Unavailable::new)?;

    same.map(TransactionId).ok_or(PostError::ReferenceReused)
}

/// Make other movements of this user's money wait until ours is done, so two can't spend
/// the same balance. Always in the same order, so two can't end up waiting for each other.
async fn lock_accounts(
    tx: &mut Transaction<'_, Postgres>,
    posting: &Posting,
) -> Result<(), PostError> {
    let (accounts, ..) = columns(posting);
    let theirs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM ledger_accounts
         WHERE id = ANY($1) AND user_id = $2 AND closed_at IS NULL
         ORDER BY id FOR NO KEY UPDATE",
    )
    .bind(&accounts)
    .bind(posting.user().0)
    .fetch_all(&mut **tx)
    .await
    .map_err(Unavailable::new)?;

    // Ours aren't locked: every user's salary goes through them.
    let ours: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM ledger_accounts
         WHERE id = ANY($1) AND user_id IS NULL AND closed_at IS NULL",
    )
    .bind(&accounts)
    .fetch_all(&mut **tx)
    .await
    .map_err(Unavailable::new)?;

    if theirs.len() + ours.len() == accounts.len() {
        Ok(())
    } else {
        Err(PostError::AccountUnusable)
    }
}

/// The accounts must be locked first.
async fn check_funds(
    tx: &mut Transaction<'_, Postgres>,
    posting: &Posting,
) -> Result<(), PostError> {
    for entry in posting.entries() {
        if entry.side == Side::Credit {
            continue;
        }
        // `None`: one of our own accounts, which may go below zero.
        let available = balance(tx, posting.user(), entry.account).await?;
        if available.is_some_and(|available| available < entry.amount) {
            return Err(PostError::InsufficientFunds);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use domain::ledger::{Entry, Reference, TransactionKind};
    use sqlx::PgPool;

    use super::{
        AccountId, AccountKind, Money, PostError, Posting, Side, TransactionId, UserId, Uuid,
        balance, open_account, post,
    };
    use crate::postgres::{AppPool, SystemPool, log_in};

    struct User {
        id: UserId,
        salary: AccountId,
        wallet: AccountId,
    }

    /// A user with `salary` kobo in their salary account, and an empty wallet.
    async fn add_user(pool: &PgPool, salary: i64) -> User {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, first_name, last_name)
             VALUES ($1, 'Ada', 'Obi') RETURNING id",
        )
        .bind(format!("{}@x.com", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("added");
        let id = UserId(id);

        let system = SystemPool::for_tests(pool).await;
        let mut db = system.pool().acquire().await.expect("connection");
        let mut open = async |kind| open_account(&mut db, id, kind).await.expect("opened");
        let user = User {
            id,
            salary: open(AccountKind::Salary).await,
            wallet: open(AccountKind::Wallet).await,
        };
        pay_salary(pool, &user, salary).await;
        user
    }

    async fn pay_salary(pool: &PgPool, user: &User, kobo: i64) {
        let provider: Uuid =
            sqlx::query_scalar("SELECT id FROM ledger_accounts WHERE kind = 'provider'")
                .fetch_one(pool)
                .await
                .expect("ours");
        let amount = Money::from_kobo(kobo).expect("valid");
        let entry = |account, side| Entry {
            account,
            side,
            amount,
        };
        let posting = Posting::new(
            user.id,
            TransactionKind::SalaryReceived,
            Reference::parse(&format!("salary:{}", Uuid::new_v4())).expect("valid"),
            vec![
                entry(AccountId(provider), Side::Debit),
                entry(user.salary, Side::Credit),
            ],
        );
        save(pool, &posting.expect("balanced")).await.expect("paid");
    }

    fn transfer(user: &User, reference: &str, to: AccountId, kobo: i64) -> Posting {
        Posting::transfer(
            user.id,
            TransactionKind::WalletAllocation,
            Reference::parse(reference).expect("valid"),
            (user.salary, to),
            Money::from_kobo(kobo).expect("valid"),
        )
        .expect("balanced")
    }

    /// Save it on its own, as the API's login.
    async fn save(pool: &PgPool, posting: &Posting) -> Result<TransactionId, PostError> {
        let system = SystemPool::for_tests(pool).await;
        let mut tx = system.pool().begin().await.expect("begun");
        let id = post(&mut tx, posting).await?;
        tx.commit().await.expect("committed");
        Ok(id)
    }

    /// What's in the salary account and the wallet.
    async fn balances(pool: &PgPool, user: &User) -> (i64, i64) {
        let mut db = pool.acquire().await.expect("connection");
        let mut kobo = async |account| {
            let money = balance(&mut db, user.id, account).await.expect("read");
            money.expect("theirs").kobo()
        };
        (kobo(user.salary).await, kobo(user.wallet).await)
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn money_moves_from_one_account_to_another(pool: PgPool) {
        let ada = add_user(&pool, 1_000).await;
        assert_eq!(balances(&pool, &ada).await, (1_000, 0));

        let first = transfer(&ada, "split:1", ada.wallet, 300);
        save(&pool, &first).await.expect("saved");
        assert_eq!(balances(&pool, &ada).await, (700, 300));

        // All of it can go, but not a kobo more.
        let rest = transfer(&ada, "split:2", ada.wallet, 700);
        save(&pool, &rest).await.expect("saved");
        assert_eq!(balances(&pool, &ada).await, (0, 1_000));
        let more = transfer(&ada, "split:3", ada.wallet, 1);
        assert!(matches!(
            save(&pool, &more).await,
            Err(PostError::InsufficientFunds)
        ));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_same_movement_is_saved_once(pool: PgPool) {
        let ada = add_user(&pool, 1_000).await;
        // Twice would be more than there is, but a repeat isn't a second movement.
        let posting = transfer(&ada, "split:1", ada.wallet, 600);

        let (a, b, c) = tokio::join!(
            save(&pool, &posting),
            save(&pool, &posting),
            save(&pool, &posting)
        );
        let id = a.expect("saved");
        assert_eq!((b.expect("same"), c.expect("same")), (id, id));
        assert_eq!(balances(&pool, &ada).await, (400, 600));

        // The same reference on anything else is a mistake.
        let obi = add_user(&pool, 1_000).await;
        for different in [
            transfer(&ada, "split:1", ada.wallet, 599),
            transfer(&obi, "split:1", obi.wallet, 600),
        ] {
            assert!(matches!(
                save(&pool, &different).await,
                Err(PostError::ReferenceReused)
            ));
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn two_requests_cannot_spend_the_same_money(pool: PgPool) {
        let ada = add_user(&pool, 1_000).await;
        let system = SystemPool::for_tests(&pool).await;

        let mut first = system.pool().begin().await.expect("begun");
        let mut second = system.pool().begin().await.expect("begun");

        // The first has spent it but not committed, so the second must wait, not guess.
        let posting = transfer(&ada, "split:1", ada.wallet, 800);
        post(&mut first, &posting).await.expect("saved");
        let posting = transfer(&ada, "split:2", ada.wallet, 800);
        let second = tokio::spawn(async move { post(&mut second, &posting).await });
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(!second.is_finished(), "it didn't wait");

        first.commit().await.expect("committed");
        let second = second.await.expect("finished");
        assert!(matches!(second, Err(PostError::InsufficientFunds)));
        assert_eq!(balances(&pool, &ada).await, (200, 800));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn only_your_own_open_accounts_can_be_used(pool: PgPool) {
        let ada = add_user(&pool, 1_000).await;
        let obi = add_user(&pool, 1_000).await;
        sqlx::query("UPDATE ledger_accounts SET closed_at = now() WHERE id = $1")
            .bind(ada.wallet.0)
            .execute(&pool)
            .await
            .expect("closed");

        for bad in [ada.wallet, obi.wallet, AccountId(Uuid::new_v4())] {
            let posting = transfer(&ada, "split:1", bad, 100);
            assert!(matches!(
                save(&pool, &posting).await,
                Err(PostError::AccountUnusable)
            ));
        }
        assert_eq!(balances(&pool, &ada).await, (1_000, 0));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn postgres_refuses_bad_bookkeeping_by_itself(pool: PgPool) {
        let ada = add_user(&pool, 1_000).await;
        let obi = add_user(&pool, 1_000).await;
        let (salary, wallet, theirs) = (ada.salary.0, ada.wallet.0, obi.wallet.0);

        for (entries, count, rule) in [
            (
                vec![(salary, "debit", 5), (wallet, "credit", 4)],
                2,
                "balance",
            ),
            (
                vec![(salary, "debit", 5), (theirs, "credit", 5)],
                2,
                "another user",
            ),
            (
                vec![(wallet, "debit", 5), (salary, "credit", 5)],
                2,
                "more than there is",
            ),
            (
                vec![(salary, "debit", 5), (wallet, "credit", 5)],
                3,
                "number of entries",
            ),
            (vec![], 2, "number of entries"),
        ] {
            let mut tx = pool.begin().await.expect("begun");
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO ledger_transactions (user_id, kind, reference, entry_count)
                 VALUES ($1, 'wallet_allocation', 'bad', $2) RETURNING id",
            )
            .bind(ada.id.0)
            .bind(count)
            .fetch_one(&mut *tx)
            .await
            .expect("added");
            for (account, side, kobo) in entries {
                sqlx::query("INSERT INTO ledger_entries VALUES ($1, $2, $3, $4)")
                    .bind(id)
                    .bind(account)
                    .bind(side)
                    .bind(kobo)
                    .execute(&mut *tx)
                    .await
                    .expect("added");
            }
            let error = tx.commit().await.expect_err(rule);
            assert!(error.to_string().contains(rule), "{error}");
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn history_cannot_be_rewritten(pool: PgPool) {
        let ada = add_user(&pool, 1_000).await;
        for change in [
            "UPDATE ledger_entries SET amount_kobo = 1",
            "DELETE FROM ledger_entries",
            "TRUNCATE ledger_entries",
            "UPDATE ledger_transactions SET reference = 'x'",
            "DELETE FROM ledger_transactions",
        ] {
            let error = sqlx::query(change).execute(&pool).await.expect_err(change);
            assert!(error.to_string().contains("append-only"), "{error}");
        }
        // Nor added to.
        let late = "INSERT INTO ledger_entries
                    SELECT id, $1, 'debit', 5 FROM ledger_transactions";
        let late = sqlx::query(late).bind(ada.wallet.0).execute(&pool).await;
        let error = late.expect_err("refused").to_string();
        assert!(error.contains("number of entries"), "{error}");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn users_see_only_their_own_money_and_cannot_move_it(pool: PgPool) {
        let ada = add_user(&pool, 1_000).await;
        let obi = add_user(&pool, 2_000).await;
        let app = AppPool::new(log_in(&pool, "paysplit_app").await);

        let mut tx = app.begin(ada.id).await.expect("begun");
        for (table, rows) in [
            ("ledger_accounts", 2),
            ("ledger_transactions", 1),
            ("ledger_entries", 1), // not our own side of it
            ("ledger_balances", 2),
        ] {
            let count = sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}"));
            let count: i64 = sqlx::query_scalar(count)
                .fetch_one(&mut *tx)
                .await
                .expect("allowed");
            assert_eq!(count, rows, "{table}");
        }
        let mine = balance(&mut tx, ada.id, ada.salary).await.expect("read");
        assert_eq!(mine.map(Money::kobo), Some(1_000));
        // Even when the code asks for someone else's.
        let theirs = balance(&mut tx, obi.id, obi.salary).await.expect("read");
        assert_eq!(theirs, None);

        for forbidden in [
            "INSERT INTO ledger_accounts (kind, user_id) SELECT 'wallet', current_app_user()",
            "INSERT INTO ledger_transactions (user_id, kind, reference, entry_count)
             SELECT current_app_user(), 'salary_received', 'free money', 2",
            "INSERT INTO ledger_entries SELECT transaction_id, account_id, 'credit', 1
             FROM ledger_entries",
            "UPDATE ledger_accounts SET closed_at = now()",
        ] {
            let mut tx = app.begin(ada.id).await.expect("begun");
            let result = sqlx::query(forbidden).execute(&mut *tx).await;
            let error = result.expect_err(forbidden).to_string();
            assert!(error.contains("permission denied"), "{error}");
        }
    }
}
