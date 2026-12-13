//! Payouts to beneficiaries, in Postgres. Users can read their own; only the system sends
//! them.

use application::{
    Unavailable,
    payouts::{Payouts, Transfer},
};
use domain::{
    identity::UserId,
    ledger::{AccountId, AccountKind, Entry, Posting, Reference, Side, TransactionKind},
    payouts::PayoutId,
    shared::money::Money,
    splitting::StepStatus,
};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{
    ledger,
    postgres::{SystemPool, one_at_a_time},
    splitting::runs::settle,
};

#[derive(Debug, Clone)]
pub struct PostgresPayouts {
    system: SystemPool,
}

impl PostgresPayouts {
    #[must_use]
    pub fn new(system: SystemPool) -> Self {
        Self { system }
    }

    /// Lock a pending payout, after its owner's other money moves. `None` once it's done.
    async fn lock(
        &self,
        payout: PayoutId,
    ) -> Result<Option<(Transaction<'static, Postgres>, Pending)>, Unavailable> {
        let mut tx = self.system.pool().begin().await.map_err(Unavailable::new)?;
        let user: Option<Uuid> = sqlx::query_scalar("SELECT user_id FROM payouts WHERE id = $1")
            .bind(payout.0)
            .fetch_optional(&mut *tx)
            .await
            .map_err(Unavailable::new)?;
        let Some(user) = user else {
            return Ok(None);
        };
        one_at_a_time(&mut tx, UserId(user)).await?;

        let row: Option<(Uuid, i16, i64)> = sqlx::query_as(
            "SELECT run_id, position, amount_kobo FROM payouts
             WHERE id = $1 AND status = 'pending' FOR UPDATE",
        )
        .bind(payout.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        let Some((run, position, amount)) = row else {
            return Ok(None);
        };
        let pending = Pending {
            user: UserId(user),
            run,
            position,
            amount: Money::from_kobo(amount).map_err(Unavailable::new)?,
        };
        Ok(Some((tx, pending)))
    }
}

struct Pending {
    user: UserId,
    run: Uuid,
    position: i16,
    amount: Money,
}

impl Payouts for PostgresPayouts {
    async fn waiting(&self, payout: PayoutId) -> Result<Option<Transfer>, Unavailable> {
        let row: Option<(String, i64, String, String, String)> = sqlx::query_as(
            "SELECT reference, amount_kobo, bank_code, account_number, narration FROM payouts
             WHERE id = $1 AND status = 'pending'",
        )
        .bind(payout.0)
        .fetch_optional(self.system.pool())
        .await
        .map_err(Unavailable::new)?;

        row.map(
            |(reference, amount, bank_code, account_number, narration)| {
                Ok(Transfer {
                    reference,
                    amount: Money::from_kobo(amount).map_err(Unavailable::new)?,
                    bank_code,
                    account_number,
                    narration,
                })
            },
        )
        .transpose()
    }

    async fn sent(
        &self,
        payout: PayoutId,
        provider_id: &str,
        fee: Money,
    ) -> Result<(), Unavailable> {
        let Some((mut tx, pending)) = self.lock(payout).await? else {
            return Ok(());
        };
        let user = pending.user;
        let from = ledger::own_account(&mut tx, user, AccountKind::Payout).await?;
        let (provider, fees) = ours(&mut tx).await?;
        // The user's money leaves; what the provider charged on top is our cost.
        let paid_out = pending.amount.checked_add(fee).map_err(Unavailable::new)?;
        let entries = [
            (from, Side::Debit, pending.amount),
            (fees, Side::Debit, fee),
            (provider, Side::Credit, paid_out),
        ];
        let entries = entries
            .into_iter()
            .filter(|(_, _, amount)| amount.kobo() > 0);
        let entries = entries.map(|(account, side, amount)| Entry {
            account,
            side,
            amount,
        });
        let reference = reference(&format!("payout:{}:sent", payout.0))?;
        let posting = Posting::new(
            user,
            TransactionKind::PayoutCompleted,
            reference,
            entries.collect(),
        );
        let posting = posting.map_err(Unavailable::new)?;
        let moved = ledger::post(&mut tx, &posting)
            .await
            .map_err(Unavailable::new)?;

        sqlx::query(
            "UPDATE payouts SET status = 'sent', provider_id = $2, fee_kobo = $3,
                                ledger_transaction_id = $4, finished_at = now()
             WHERE id = $1",
        )
        .bind(payout.0)
        .bind(provider_id)
        .bind(fee.kobo())
        .bind(moved.0)
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        finish_step(&mut tx, &pending, StepStatus::Sent).await?;
        tx.commit().await.map_err(Unavailable::new)
    }

    async fn failed(&self, payout: PayoutId, provider_id: Option<&str>) -> Result<(), Unavailable> {
        let Some((mut tx, pending)) = self.lock(payout).await? else {
            return Ok(());
        };
        let user = pending.user;
        let from = ledger::own_account(&mut tx, user, AccountKind::Payout).await?;
        let salary = ledger::own_account(&mut tx, user, AccountKind::Salary).await?;
        let reference = reference(&format!("payout:{}:returned", payout.0))?;
        let posting = Posting::transfer(
            user,
            TransactionKind::PayoutFailed,
            reference,
            (from, salary),
            pending.amount,
        );
        let posting = posting.map_err(Unavailable::new)?;
        let moved = ledger::post(&mut tx, &posting)
            .await
            .map_err(Unavailable::new)?;

        sqlx::query(
            "UPDATE payouts SET status = 'failed', provider_id = $2, ledger_transaction_id = $3,
                                finished_at = now()
             WHERE id = $1",
        )
        .bind(payout.0)
        .bind(provider_id)
        .bind(moved.0)
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        finish_step(&mut tx, &pending, StepStatus::Failed).await?;
        tx.commit().await.map_err(Unavailable::new)
    }
}

fn reference(raw: &str) -> Result<Reference, Unavailable> {
    Reference::parse(raw).map_err(Unavailable::new)
}

/// Our accounts: what the provider holds for us, and what it has charged us.
async fn ours(tx: &mut Transaction<'_, Postgres>) -> Result<(AccountId, AccountId), Unavailable> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, kind FROM ledger_accounts WHERE user_id IS NULL AND kind IN ('provider', 'fees')",
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(Unavailable::new)?;
    let account = |kind: &str| {
        rows.iter()
            .find(|(_, found)| found == kind)
            .map(|(id, _)| AccountId(*id))
    };
    match (account("provider"), account("fees")) {
        (Some(provider), Some(fees)) => Ok((provider, fees)),
        _ => Err(Unavailable::new(sqlx::Error::RowNotFound)),
    }
}

/// Mark the payout's split step, and work out its run's status again.
async fn finish_step(
    tx: &mut Transaction<'_, Postgres>,
    pending: &Pending,
    status: StepStatus,
) -> Result<(), Unavailable> {
    sqlx::query(
        "UPDATE split_steps SET status = $3, updated_at = now()
         WHERE run_id = $1 AND position = $2",
    )
    .bind(pending.run)
    .bind(pending.position)
    .bind(status.as_str())
    .execute(&mut **tx)
    .await
    .map_err(Unavailable::new)?;
    settle(tx, pending.run).await
}
