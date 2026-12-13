//! Sending payouts to beneficiaries, and following them until they arrive or fail.

use std::{sync::Arc, time::Duration};

use application::payouts::{Progress, TransferProvider, send_payout};
use domain::payouts::PayoutId;
use riverqueue::{Error, Job, JobArgs, WorkContext, WorkOutcome, Workers};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::payouts::PostgresPayouts;

/// Waiting for a transfer doesn't use up attempts; only errors, such as the provider
/// being down, do. Each attempt looks for the transfer before sending it, so a retry
/// never pays twice.
#[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
#[river(kind = "send_payout", max_attempts = 25)]
pub struct SendPayout {
    pub payout_id: Uuid,
}

#[derive(Debug)]
pub struct PayoutSender<Provider> {
    pub store: PostgresPayouts,
    pub provider: Provider,
    /// How long to wait between checks.
    pub every: Duration,
}

/// Teach `workers` to send payouts.
pub fn add_workers<P>(workers: &mut Workers, sender: PayoutSender<P>) -> Result<(), Error>
where
    P: TransferProvider + 'static,
{
    let sender = Arc::new(sender);
    workers.add_fn(move |_: WorkContext, job: Job<SendPayout>| {
        let sender = Arc::clone(&sender);
        async move {
            let payout = PayoutId(job.args.payout_id);
            match send_payout(&sender.store, &sender.provider, payout).await {
                Ok(Progress::Done) => Ok(WorkOutcome::Complete),
                Ok(Progress::Waiting) => Ok(WorkOutcome::Snooze(sender.every)),
                Err(err) => {
                    tracing::warn!(error = ?err, "can't send a payout");
                    Err(err)
                }
            }
        }
    })?;
    Ok(())
}
