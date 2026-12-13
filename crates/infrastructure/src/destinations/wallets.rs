use application::{
    Unavailable,
    destinations::wallets::{
        Direction, Wallet, WalletDetails, WalletError, WalletHistory, WalletMovement, Wallets,
    },
    ledger::PostError,
};
use domain::{
    destinations::{WalletCategory, WalletDescription, WalletId, WalletName},
    identity::UserId,
    ledger::{AccountId, AccountKind, Posting, Reference, TransactionId, TransactionKind},
    shared::{amount::Amount, money::Money},
    splitting::Destination,
};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    ledger::{self, CloseError},
    postgres::{AppPool, SystemPool, one_at_a_time},
    splitting::has_rule,
};

/// How many movements come with a wallet.
const RECENT: i64 = 10;

#[derive(Debug, Clone)]
pub struct PostgresWallets {
    app: AppPool,
    system: SystemPool,
    /// How many one user may have.
    max: u32,
}

impl PostgresWallets {
    #[must_use]
    pub fn new(app: AppPool, system: SystemPool, max: u32) -> Self {
        Self { app, system, max }
    }
}

impl Wallets for PostgresWallets {
    async fn create(&self, user: UserId, details: &WalletDetails) -> Result<Wallet, WalletError> {
        let mut tx = riverqueue::database::begin_postgres(self.system.pool())
            .await
            .map_err(Unavailable::new)?;

        one_at_a_time(&mut tx, user).await?;
        let has: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM wallets WHERE user_id = $1 AND removed_at IS NULL",
        )
        .bind(user.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        if has >= i64::from(self.max) {
            return Err(WalletError::TooMany);
        }

        let account = ledger::open_account(&mut tx, user, AccountKind::Wallet).await?;

        let (id, created_at): (Uuid, OffsetDateTime) = sqlx::query_as(
            "INSERT INTO wallets (user_id, account_id, name, category, target_kobo, description)
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING id, created_at",
        )
        .bind(user.0)
        .bind(account.0)
        .bind(details.name.as_str())
        .bind(details.category.as_str())
        .bind(details.target.map(Amount::kobo))
        .bind(details.description.as_ref().map(WalletDescription::as_str))
        .fetch_one(&mut *tx)
        .await
        .map_err(refused)?;
        tx.commit().await.map_err(Unavailable::new)?;

        Ok(Wallet {
            id: WalletId(id),
            details: details.clone(),
            balance: Money::from_kobo(0).map_err(Unavailable::new)?,
            created_at,
        })
    }

    async fn list(&self, user: UserId) -> Result<Vec<Wallet>, Unavailable> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT w.id, w.name, w.category, w.target_kobo, w.description, w.created_at,
                    b.balance_kobo
             FROM wallets w JOIN ledger_balances b ON b.account_id = w.account_id
             WHERE w.user_id = $1 AND w.removed_at IS NULL
             ORDER BY w.created_at, w.id",
        )
        .bind(user.0)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        rows.into_iter().map(Row::wallet).collect()
    }

    async fn find(&self, user: UserId, wallet: WalletId) -> Result<WalletHistory, WalletError> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        let found = read(&mut tx, user, wallet).await?;

        let account = "SELECT account_id FROM wallets WHERE id = $1 AND user_id = $2";
        let account: Uuid = sqlx::query_scalar(account)
            .bind(wallet.0)
            .bind(user.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(Unavailable::new)?;

        let (total_in, total_out): (i64, i64) = sqlx::query_as(
            "SELECT coalesce(sum(amount_kobo) FILTER (WHERE side = 'credit'), 0)::bigint,
                    coalesce(sum(amount_kobo) FILTER (WHERE side = 'debit'), 0)::bigint
             FROM ledger_entries WHERE account_id = $1",
        )
        .bind(account)
        .fetch_one(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let recent: Vec<(Uuid, bool, i64, OffsetDateTime)> = sqlx::query_as(
            "SELECT t.id, e.side = 'credit', e.amount_kobo, t.created_at
             FROM ledger_entries e JOIN ledger_transactions t ON t.id = e.transaction_id
             WHERE e.account_id = $1
             ORDER BY t.created_at DESC, t.id LIMIT $2",
        )
        .bind(account)
        .bind(RECENT)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let recent = recent.into_iter().map(|(id, is_in, kobo, at)| {
            Ok(WalletMovement {
                transaction: TransactionId(id),
                direction: if is_in { Direction::In } else { Direction::Out },
                amount: Money::from_kobo(kobo).map_err(Unavailable::new)?,
                at,
            })
        });
        Ok(WalletHistory {
            wallet: found,
            total_in: Money::from_kobo(total_in).map_err(Unavailable::new)?,
            total_out: Money::from_kobo(total_out).map_err(Unavailable::new)?,
            recent: recent.collect::<Result<_, Unavailable>>()?,
        })
    }

    async fn update(
        &self,
        user: UserId,
        wallet: WalletId,
        details: &WalletDetails,
    ) -> Result<Wallet, WalletError> {
        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        sqlx::query(
            "UPDATE wallets SET name = $3, category = $4, target_kobo = $5, description = $6,
                    updated_at = now()
             WHERE id = $1 AND user_id = $2 AND removed_at IS NULL",
        )
        .bind(wallet.0)
        .bind(user.0)
        .bind(details.name.as_str())
        .bind(details.category.as_str())
        .bind(details.target.map(Amount::kobo))
        .bind(details.description.as_ref().map(WalletDescription::as_str))
        .execute(&mut *tx)
        .await
        .map_err(refused)?;

        let updated = read(&mut tx, user, wallet).await?;

        tx.commit().await.map_err(Unavailable::new)?;
        Ok(updated)
    }

    async fn remove(&self, user: UserId, wallet: WalletId) -> Result<(), WalletError> {
        let mut tx = riverqueue::database::begin_postgres(self.system.pool())
            .await
            .map_err(Unavailable::new)?;
        one_at_a_time(&mut tx, user).await?;
        let account: Option<Uuid> = sqlx::query_scalar(
            "UPDATE wallets SET removed_at = now()
             WHERE id = $1 AND user_id = $2 AND removed_at IS NULL RETURNING account_id",
        )
        .bind(wallet.0)
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let account = AccountId(account.ok_or(WalletError::NotFound)?);
        if has_rule(&mut tx, Destination::Wallet(wallet)).await? {
            return Err(WalletError::HasRule);
        }

        ledger::close_account(&mut tx, user, account)
            .await
            .map_err(|err| match err {
                CloseError::NotEmpty => WalletError::NotEmpty,
                CloseError::Unavailable(err) => err.into(),
            })?;
        tx.commit().await.map_err(Unavailable::new)?;
        Ok(())
    }

    async fn withdraw(
        &self,
        user: UserId,
        wallet: WalletId,
        amount: Amount,
        request: Uuid,
    ) -> Result<Wallet, WalletError> {
        let mut tx = riverqueue::database::begin_postgres(self.system.pool())
            .await
            .map_err(Unavailable::new)?;
        one_at_a_time(&mut tx, user).await?;
        let account: Option<Uuid> = sqlx::query_scalar(
            "SELECT account_id FROM wallets
             WHERE id = $1 AND user_id = $2 AND removed_at IS NULL",
        )
        .bind(wallet.0)
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let account = AccountId(account.ok_or(WalletError::NotFound)?);
        let salary = ledger::own_account(&mut tx, user, AccountKind::Salary).await?;

        // The request's id names the movement, so the same request can only move it once.
        let reference = Reference::parse(&format!("wallet-return:{request}"));
        let reference = reference.map_err(Unavailable::new)?;
        let posting = Posting::transfer(
            user,
            TransactionKind::WalletReturn,
            reference,
            (account, salary),
            amount.money(),
        );
        let posting = posting.map_err(Unavailable::new)?;
        ledger::post(&mut tx, &posting)
            .await
            .map_err(|err| match err {
                PostError::InsufficientFunds => WalletError::NotEnough,
                PostError::ReferenceReused => WalletError::RequestReused,
                PostError::AccountUnusable => WalletError::NotFound,
                PostError::Unavailable(err) => err.into(),
            })?;
        tx.commit().await.map_err(Unavailable::new)?;

        let mut tx = self.app.begin(user).await.map_err(Unavailable::new)?;
        read(&mut tx, user, wallet).await
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    category: String,
    target_kobo: Option<i64>,
    description: Option<String>,
    created_at: OffsetDateTime,
    balance_kobo: i64,
}

impl Row {
    fn wallet(self) -> Result<Wallet, Unavailable> {
        let target = self.target_kobo.map(Amount::from_kobo).transpose();
        let description = self.description.as_deref().map(WalletDescription::parse);
        Ok(Wallet {
            id: WalletId(self.id),
            details: WalletDetails {
                name: WalletName::parse(&self.name).map_err(Unavailable::new)?,
                category: WalletCategory::parse(&self.category).map_err(Unavailable::new)?,
                target: target.map_err(Unavailable::new)?,
                description: description.transpose().map_err(Unavailable::new)?,
            },
            balance: Money::from_kobo(self.balance_kobo).map_err(Unavailable::new)?,
            created_at: self.created_at,
        })
    }
}

async fn read(
    db: &mut PgConnection,
    user: UserId,
    wallet: WalletId,
) -> Result<Wallet, WalletError> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT w.id, w.name, w.category, w.target_kobo, w.description, w.created_at,
                b.balance_kobo
         FROM wallets w JOIN ledger_balances b ON b.account_id = w.account_id
         WHERE w.id = $1 AND w.user_id = $2 AND w.removed_at IS NULL",
    )
    .bind(wallet.0)
    .bind(user.0)
    .fetch_optional(db)
    .await
    .map_err(Unavailable::new)?;

    Ok(row.ok_or(WalletError::NotFound)?.wallet()?)
}

/// Why Postgres wouldn't save it.
fn refused(err: sqlx::Error) -> WalletError {
    let constraint = err.as_database_error().and_then(|err| err.constraint());
    if constraint == Some("wallets_one_name") {
        return WalletError::NameTaken;
    }
    Unavailable::new(err).into()
}

#[cfg(test)]
mod tests {
    use domain::ledger::{Posting, Reference, TransactionKind};
    use sqlx::PgPool;

    use super::{
        AccountId, AccountKind, Amount, AppPool, Direction, Money, PostgresWallets, SystemPool,
        UserId, Uuid, Wallet, WalletCategory, WalletDetails, WalletError, WalletId, WalletName,
        Wallets, ledger,
    };
    use crate::postgres::log_in;

    async fn wallets(pool: &PgPool) -> PostgresWallets {
        let app = AppPool::new(log_in(pool, "paysplit_app").await);
        PostgresWallets::new(app, SystemPool::for_tests(pool).await, 3)
    }

    async fn add_user(pool: &PgPool) -> UserId {
        let id = "INSERT INTO users (email, first_name, last_name)
                  VALUES (gen_random_uuid() || '@x.com', 'Ada', 'Obi') RETURNING id";
        UserId(sqlx::query_scalar(id).fetch_one(pool).await.expect("added"))
    }

    fn named(name: &str) -> WalletDetails {
        WalletDetails {
            name: WalletName::parse(name).expect("valid"),
            category: WalletCategory::Rent,
            target: Some(Amount::from_kobo(500).expect("valid")),
            description: None,
        }
    }

    async fn account(pool: &PgPool, wallet: &Wallet) -> AccountId {
        let id = "SELECT account_id FROM wallets WHERE id = $1";
        let id = sqlx::query_scalar(id).bind(wallet.id.0);
        AccountId(id.fetch_one(pool).await.expect("found"))
    }

    /// Give `user` a salary account with `kobo` in it.
    async fn pay(pool: &PgPool, user: UserId, kobo: i64) -> AccountId {
        let mut tx = pool.begin().await.expect("begun");
        let salary = ledger::open_account(&mut tx, user, AccountKind::Salary).await;
        let salary = salary.expect("opened");
        let ours = "SELECT id FROM ledger_accounts WHERE kind = 'provider'";
        let ours: Uuid = sqlx::query_scalar(ours)
            .fetch_one(&mut *tx)
            .await
            .expect("ours");
        sqlx::query(
            "WITH t AS (
                INSERT INTO ledger_transactions (user_id, kind, reference, entry_count)
                VALUES ($1, 'salary_received', 'salary', 2) RETURNING id
             )
             INSERT INTO ledger_entries
             SELECT t.id, v.* FROM t, (VALUES ($2, 'debit', $4), ($3, 'credit', $4))
                AS v (account, side, kobo)",
        )
        .bind(user.0)
        .bind(ours)
        .bind(salary.0)
        .bind(kobo)
        .execute(&mut *tx)
        .await
        .expect("paid");
        tx.commit().await.expect("committed");
        salary
    }

    async fn transfer(
        pool: &PgPool,
        user: UserId,
        (kind, reference): (TransactionKind, &str),
        accounts: (AccountId, AccountId),
        kobo: i64,
    ) {
        let posting = Posting::transfer(
            user,
            kind,
            Reference::parse(reference).expect("valid"),
            accounts,
            Money::from_kobo(kobo).expect("valid"),
        );
        let mut tx = pool.begin().await.expect("begun");
        let saved = ledger::post(&mut tx, &posting.expect("balanced")).await;
        saved.expect("saved");
        tx.commit().await.expect("committed");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_wallet_is_private_to_its_owner(pool: PgPool) {
        let (wallets, ada, obi) = (
            wallets(&pool).await,
            add_user(&pool).await,
            add_user(&pool).await,
        );
        let wallet = wallets.create(ada, &named("Rent")).await.expect("made");
        assert_eq!(wallet.balance.kobo(), 0);

        assert_eq!(wallets.list(ada).await.expect("read").len(), 1);
        assert_eq!(wallets.list(obi).await.expect("read").len(), 0);
        let (id, new) = (wallet.id, named("Mine"));
        for refused in [
            wallets.find(obi, id).await.err(),
            wallets.update(obi, id, &new).await.err(),
            wallets.remove(obi, id).await.err(),
            wallets.find(ada, WalletId(Uuid::new_v4())).await.err(),
        ] {
            assert!(matches!(refused, Some(WalletError::NotFound)));
        }
        let still = wallets.find(ada, id).await.expect("found");
        assert_eq!(still.wallet.details.name.as_str(), "Rent");
    }

    /// Without the API's own checks on whose wallet it is.
    #[sqlx::test(migrations = "../../migrations")]
    async fn postgres_hides_other_peoples_wallets_by_itself(pool: PgPool) {
        let (wallets, ada, obi) = (
            wallets(&pool).await,
            add_user(&pool).await,
            add_user(&pool).await,
        );
        wallets.create(ada, &named("Rent")).await.expect("made");

        for (user, rows) in [(ada, 1), (obi, 0)] {
            let mut tx = wallets.app.begin(user).await.expect("begun");
            let renamed = sqlx::query("UPDATE wallets SET name = 'x'");
            let renamed = renamed.execute(&mut *tx).await.expect("allowed");
            assert_eq!(renamed.rows_affected(), rows);
        }
        for forbidden in [
            "UPDATE wallets SET user_id = gen_random_uuid()",
            "UPDATE wallets SET removed_at = now()",
            "DELETE FROM wallets",
        ] {
            let mut tx = wallets.app.begin(ada).await.expect("begun");
            let result = sqlx::query(forbidden).execute(&mut *tx).await;
            assert!(result.is_err(), "{forbidden}");
        }
        // Nor can it hold its money in someone else's account.
        let steal = "INSERT INTO wallets (user_id, account_id, name, category)
                     SELECT $1, account_id, 'x', 'rent' FROM wallets";
        let steal = sqlx::query(steal).bind(obi.0).execute(&pool).await;
        assert!(steal.is_err());
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn names_are_not_repeated(pool: PgPool) {
        let (wallets, ada, obi) = (
            wallets(&pool).await,
            add_user(&pool).await,
            add_user(&pool).await,
        );
        let rent = wallets.create(ada, &named("Rent")).await.expect("made");
        let food = wallets.create(ada, &named("Food")).await.expect("made");

        for refused in [
            wallets.create(ada, &named("rent")).await.err(),
            wallets.update(ada, food.id, &named("RENT")).await.err(),
        ] {
            assert!(matches!(refused, Some(WalletError::NameTaken)));
        }
        // Its own name, someone else's name, and a removed wallet's name are all free.
        let same = wallets.update(ada, rent.id, &named("rent")).await;
        assert_eq!(same.expect("updated").details.name.as_str(), "rent");
        wallets.create(obi, &named("Rent")).await.expect("made");
        wallets.remove(ada, rent.id).await.expect("removed");
        wallets.create(ada, &named("Rent")).await.expect("made");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn nobody_has_too_many(pool: PgPool) {
        let (wallets, ada) = (wallets(&pool).await, add_user(&pool).await);
        let names = [named("1"), named("2"), named("3"), named("4"), named("5")];
        let [a, b, c, d, e] = &names;

        let (a, b, c, d, e) = tokio::join!(
            wallets.create(ada, a),
            wallets.create(ada, b),
            wallets.create(ada, c),
            wallets.create(ada, d),
            wallets.create(ada, e),
        );
        let made: Vec<Wallet> = [a, b, c, d, e].into_iter().filter_map(Result::ok).collect();
        assert_eq!(made.len(), 3);

        let more = wallets.create(ada, &named("6")).await;
        assert!(matches!(more, Err(WalletError::TooMany)));
        wallets.remove(ada, made[0].id).await.expect("removed");
        wallets.create(ada, &named("6")).await.expect("room again");
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_wallet_with_money_stays(pool: PgPool) {
        let (wallets, ada) = (wallets(&pool).await, add_user(&pool).await);
        let wallet = wallets.create(ada, &named("Rent")).await.expect("made");
        let (salary, pot) = (pay(&pool, ada, 1_000).await, account(&pool, &wallet).await);
        let split = (TransactionKind::WalletAllocation, "split");
        transfer(&pool, ada, split, (salary, pot), 600).await;

        let refused = wallets.remove(ada, wallet.id).await;
        assert!(matches!(refused, Err(WalletError::NotEmpty)));
        let history = wallets.find(ada, wallet.id).await.expect("still there");
        assert_eq!(history.wallet.balance.kobo(), 600);

        let back = (TransactionKind::WalletReturn, "back");
        transfer(&pool, ada, back, (pot, salary), 600).await;
        wallets.remove(ada, wallet.id).await.expect("removed");
        let gone = wallets.remove(ada, wallet.id).await;
        assert!(matches!(gone, Err(WalletError::NotFound)));
        assert_eq!(wallets.list(ada).await.expect("read").len(), 0);

        // Its history stays, and nothing more can be paid into it.
        let entries = "SELECT count(*) FROM ledger_entries WHERE account_id = $1";
        let entries = sqlx::query_scalar(entries).bind(pot.0);
        let entries: i64 = entries.fetch_one(&pool).await.expect("counted");
        assert_eq!(entries, 2);
        let closed = "SELECT closed_at IS NOT NULL FROM ledger_accounts WHERE id = $1";
        let closed = sqlx::query_scalar(closed).bind(pot.0);
        let closed: bool = closed.fetch_one(&pool).await.expect("found");
        assert!(closed);
    }

    /// Money arriving while the wallet is being removed must not be lost in it.
    #[sqlx::test(migrations = "../../migrations")]
    async fn removing_waits_for_money_on_its_way_in(pool: PgPool) {
        let (wallets, ada) = (wallets(&pool).await, add_user(&pool).await);
        let wallet = wallets.create(ada, &named("Rent")).await.expect("made");
        let (salary, pot) = (pay(&pool, ada, 1_000).await, account(&pool, &wallet).await);

        let mut tx = pool.begin().await.expect("begun");
        let posting = Posting::transfer(
            ada,
            TransactionKind::WalletAllocation,
            Reference::parse("split").expect("valid"),
            (salary, pot),
            Money::from_kobo(600).expect("valid"),
        );
        let saved = ledger::post(&mut tx, &posting.expect("balanced")).await;
        saved.expect("saved");
        let removing = {
            let wallets = wallets.clone();
            tokio::spawn(async move { wallets.remove(ada, wallet.id).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(!removing.is_finished(), "it didn't wait");

        tx.commit().await.expect("committed");
        let removed = removing.await.expect("finished");
        assert!(matches!(removed, Err(WalletError::NotEmpty)));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_history_adds_up(pool: PgPool) {
        let (wallets, ada) = (wallets(&pool).await, add_user(&pool).await);
        let wallet = wallets.create(ada, &named("Rent")).await.expect("made");
        let (salary, pot) = (pay(&pool, ada, 1_000).await, account(&pool, &wallet).await);
        for (reference, kobo) in [("one", 300), ("two", 200)] {
            let split = (TransactionKind::WalletAllocation, reference);
            transfer(&pool, ada, split, (salary, pot), kobo).await;
        }
        let back = (TransactionKind::WalletReturn, "back");
        transfer(&pool, ada, back, (pot, salary), 50).await;

        let history = wallets.find(ada, wallet.id).await.expect("found");
        let totals = (history.total_in.kobo(), history.total_out.kobo());
        assert_eq!((history.wallet.balance.kobo(), totals), (450, (500, 50)));
        let recent: Vec<_> = history
            .recent
            .iter()
            .map(|m| (m.direction, m.amount.kobo()))
            .collect();
        assert_eq!(
            recent,
            [
                (Direction::Out, 50),
                (Direction::In, 200),
                (Direction::In, 300)
            ]
        );
    }
}
