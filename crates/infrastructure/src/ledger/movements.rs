//! A user's money history, as they may read it.

use application::{
    Unavailable,
    ledger::{Movement, Movements},
};
use domain::{
    identity::UserId,
    ledger::{TransactionId, TransactionKind},
    shared::money::Money,
};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use crate::postgres::AppPool;

/// How many movements a user sees.
const RECENT: i64 = 100;

#[derive(Debug, Clone)]
pub struct PostgresMovements(pub AppPool);

type Row = (
    Uuid,
    String,
    i64,
    Option<String>,
    Option<String>,
    OffsetDateTime,
);

impl Movements for PostgresMovements {
    async fn list(&self, user: UserId) -> Result<Vec<Movement>, Unavailable> {
        self.read(user, None, None, Some(RECENT)).await
    }

    async fn statement(
        &self,
        user: UserId,
        from: Option<Date>,
        to: Option<Date>,
    ) -> Result<Vec<Movement>, Unavailable> {
        let mut oldest_first = self.read(user, from, to, None).await?;
        oldest_first.reverse();
        Ok(oldest_first)
    }
}

impl PostgresMovements {
    /// Newest first. Days are in Nigeria, where the users are.
    async fn read(
        &self,
        user: UserId,
        from: Option<Date>,
        to: Option<Date>,
        limit: Option<i64>,
    ) -> Result<Vec<Movement>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        // Only the user's own entries: what they gained or lost is the larger side, since
        // money from or to outside touches only one of their accounts.
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT t.id, t.kind,
                    greatest(coalesce(sum(e.amount_kobo) FILTER (WHERE e.side = 'credit'), 0),
                             coalesce(sum(e.amount_kobo) FILTER (WHERE e.side = 'debit'), 0))::bigint,
                    max(w.name),
                    (SELECT b.name FROM payouts p
                     JOIN split_steps s ON s.run_id = p.run_id AND s.position = p.position
                     JOIN beneficiaries b ON b.id = p.beneficiary_id
                     WHERE p.ledger_transaction_id = t.id OR s.ledger_transaction_id = t.id
                     LIMIT 1),
                    t.created_at
             FROM ledger_transactions t
             JOIN ledger_entries e ON e.transaction_id = t.id
             JOIN ledger_accounts a ON a.id = e.account_id AND a.user_id = t.user_id
             LEFT JOIN wallets w ON w.account_id = a.id
             WHERE t.user_id = $1
               AND ($2::date IS NULL OR t.created_at >= $2::date AT TIME ZONE 'Africa/Lagos')
               AND ($3::date IS NULL OR t.created_at < ($3::date + 1) AT TIME ZONE 'Africa/Lagos')
             GROUP BY t.id
             ORDER BY t.created_at DESC, t.id DESC
             LIMIT $4",
        )
        .bind(user.0)
        .bind(from)
        .bind(to)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let movement = |(id, kind, amount, wallet, beneficiary, created_at): Row| {
            Ok(Movement {
                id: TransactionId(id),
                kind: TransactionKind::parse(&kind).map_err(Unavailable::new)?,
                amount: Money::from_kobo(amount).map_err(Unavailable::new)?,
                wallet,
                beneficiary,
                created_at,
            })
        };
        rows.into_iter().map(movement).collect()
    }
}
