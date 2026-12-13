//! A user's money history, as they may read it.

use application::{
    Unavailable,
    ledger::{DayFlow, Movement, MovementDetail, Movements},
};
use domain::{
    identity::UserId,
    ledger::{TransactionId, TransactionKind},
    shared::money::Money,
    splitting::RunId,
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

type DetailRow = (
    String,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<String>,
);

type DayRow = (Date, i64, i64, i64);

impl Movements for PostgresMovements {
    async fn daily(&self, user: UserId, from: Date, to: Date) -> Result<Vec<DayFlow>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        // Each of these credits one of the user's accounts with the whole amount.
        let rows: Vec<DayRow> = sqlx::query_as(
            "SELECT (t.created_at AT TIME ZONE 'Africa/Lagos')::date AS day,
                    coalesce(sum(e.amount_kobo) FILTER (WHERE t.kind = 'salary_received'), 0)::bigint,
                    coalesce(sum(e.amount_kobo) FILTER (WHERE t.kind = 'wallet_allocation'), 0)::bigint,
                    coalesce(sum(e.amount_kobo) FILTER (WHERE t.kind = 'payout_started'), 0)::bigint
             FROM ledger_transactions t
             JOIN ledger_entries e ON e.transaction_id = t.id AND e.side = 'credit'
             JOIN ledger_accounts a ON a.id = e.account_id AND a.user_id = t.user_id
             WHERE t.user_id = $1
               AND t.kind IN ('salary_received', 'wallet_allocation', 'payout_started')
               AND t.created_at >= $2::date AT TIME ZONE 'Africa/Lagos'
               AND t.created_at < ($3::date + 1) AT TIME ZONE 'Africa/Lagos'
             GROUP BY day
             ORDER BY day",
        )
        .bind(user.0)
        .bind(from)
        .bind(to)
        .fetch_all(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let money = |kobo| Money::from_kobo(kobo).map_err(Unavailable::new);
        rows.into_iter()
            .map(|(day, received, wallets, beneficiaries)| {
                Ok(DayFlow {
                    day,
                    received: money(received)?,
                    to_wallets: money(wallets)?,
                    to_beneficiaries: money(beneficiaries)?,
                })
            })
            .collect()
    }

    async fn list(&self, user: UserId) -> Result<Vec<Movement>, Unavailable> {
        self.read(user, None, None, Some(RECENT), None).await
    }

    async fn find(
        &self,
        user: UserId,
        id: TransactionId,
    ) -> Result<Option<MovementDetail>, Unavailable> {
        let Some(movement) = self.read(user, None, None, None, Some(id)).await?.pop() else {
            return Ok(None);
        };
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        // A split step points at the movement out of the salary account; a payout at the
        // movement that ended it. Either leads to the run, the rule and the transfer.
        let row: DetailRow = sqlx::query_as(
            "SELECT t.reference,
                    coalesce(s.run_id, ps.run_id),
                    coalesce(s.rule_name, ps.rule_name),
                    coalesce(p.status, pe.status),
                    coalesce(p.provider_id, pe.provider_id, sp.provider_id)
             FROM ledger_transactions t
             LEFT JOIN split_steps s ON s.ledger_transaction_id = t.id
             LEFT JOIN payouts p ON p.run_id = s.run_id AND p.position = s.position
             LEFT JOIN payouts pe ON pe.ledger_transaction_id = t.id
             LEFT JOIN split_steps ps ON ps.run_id = pe.run_id AND ps.position = pe.position
             LEFT JOIN salary_payments sp ON sp.ledger_transaction_id = t.id
             WHERE t.id = $1 AND t.user_id = $2",
        )
        .bind(id.0)
        .bind(user.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let (reference, run, rule_name, transfer_status, provider_reference) = row;
        Ok(Some(MovementDetail {
            movement,
            reference,
            run: run.map(RunId),
            rule_name,
            transfer_status,
            provider_reference,
        }))
    }

    async fn statement(
        &self,
        user: UserId,
        from: Option<Date>,
        to: Option<Date>,
    ) -> Result<Vec<Movement>, Unavailable> {
        let mut oldest_first = self.read(user, from, to, None, None).await?;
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
        only: Option<TransactionId>,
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
             WHERE t.user_id = $1 AND ($5::uuid IS NULL OR t.id = $5)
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
        .bind(only.map(|id| id.0))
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
