//! Use cases for bank transfers to beneficiaries.

use domain::{payouts::PayoutId, shared::money::Money};

use crate::Unavailable;

/// A transfer to make: the same payout always has the same `reference`, so the provider
/// can never make it twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub reference: String,
    pub amount: Money,
    pub bank_code: String,
    pub account_number: String,
    pub narration: String,
}

/// What the provider says about a transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferState {
    /// Still on its way.
    Waiting,
    /// The beneficiary's bank has it. `fee` is what the provider charged us for it.
    Sent { provider_id: String, fee: Money },
    /// It won't arrive; nothing left the provider.
    Failed { provider_id: String },
}

/// The provider that moves money out.
pub trait TransferProvider: Send + Sync {
    /// The transfer made under `reference`, if there is one.
    fn find(
        &self,
        reference: &str,
    ) -> impl Future<Output = Result<Option<TransferState>, Unavailable>> + Send;

    /// Start it. `None`: refused, so no transfer was made. An error leaves it uncertain:
    /// look with `find` before trying again.
    fn send(
        &self,
        transfer: &Transfer,
    ) -> impl Future<Output = Result<Option<TransferState>, Unavailable>> + Send;
}

pub trait Payouts: Send + Sync {
    /// The transfer, while the payout is still on its way.
    fn waiting(
        &self,
        payout: PayoutId,
    ) -> impl Future<Output = Result<Option<Transfer>, Unavailable>> + Send;

    /// It arrived: the money has left. Saving it twice changes nothing.
    fn sent(
        &self,
        payout: PayoutId,
        provider_id: &str,
        fee: Money,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;

    /// It won't arrive: the money goes back to the salary account. Saving it twice
    /// changes nothing.
    fn failed(
        &self,
        payout: PayoutId,
        provider_id: Option<&str>,
    ) -> impl Future<Output = Result<(), Unavailable>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Done,
    /// Still on its way: look again later.
    Waiting,
}

/// Move a payout along: start its transfer, or see how it went.
pub async fn send_payout(
    store: &impl Payouts,
    provider: &impl TransferProvider,
    payout: PayoutId,
) -> Result<Progress, Unavailable> {
    let Some(transfer) = store.waiting(payout).await? else {
        return Ok(Progress::Done);
    };
    // Look first: an earlier try may have started it and then not heard back.
    let state = if let Some(state) = provider.find(&transfer.reference).await? {
        state
    } else if let Some(state) = provider.send(&transfer).await? {
        state
    } else {
        store.failed(payout, None).await?;
        return Ok(Progress::Done);
    };
    match state {
        TransferState::Waiting => return Ok(Progress::Waiting),
        TransferState::Sent { provider_id, fee } => store.sent(payout, &provider_id, fee).await?,
        TransferState::Failed { provider_id } => store.failed(payout, Some(&provider_id)).await?,
    }
    Ok(Progress::Done)
}

#[cfg(test)]
mod tests {
    use std::{future::ready, sync::Mutex};

    use domain::{payouts::PayoutId, shared::money::Money};
    use uuid::Uuid;

    use super::{Payouts, Progress, Transfer, TransferProvider, TransferState, send_payout};
    use crate::Unavailable;

    fn transfer() -> Transfer {
        Transfer {
            reference: "payout-1".to_owned(),
            amount: Money::from_kobo(5_000).expect("valid"),
            bank_code: "044".to_owned(),
            account_number: "0690000031".to_owned(),
            narration: "Rent".to_owned(),
        }
    }

    /// Remembers what it was told.
    #[derive(Default)]
    struct Store {
        done: bool,
        said: Mutex<Vec<String>>,
    }

    impl Payouts for Store {
        fn waiting(
            &self,
            _: PayoutId,
        ) -> impl Future<Output = Result<Option<Transfer>, Unavailable>> + Send {
            ready(Ok((!self.done).then(transfer)))
        }

        fn sent(
            &self,
            _: PayoutId,
            id: &str,
            fee: Money,
        ) -> impl Future<Output = Result<(), Unavailable>> + Send {
            let said = format!("sent {id} fee {}", fee.kobo());
            self.said.lock().expect("unpoisoned").push(said);
            ready(Ok(()))
        }

        fn failed(
            &self,
            _: PayoutId,
            id: Option<&str>,
        ) -> impl Future<Output = Result<(), Unavailable>> + Send {
            let said = format!("failed {id:?}");
            self.said.lock().expect("unpoisoned").push(said);
            ready(Ok(()))
        }
    }

    /// Answers `find` with `found`, and `send` with `sent`, counting the sends.
    struct Provider {
        found: Option<TransferState>,
        sent: Option<TransferState>,
        sends: Mutex<u32>,
    }

    impl Provider {
        fn new(found: Option<TransferState>, sent: Option<TransferState>) -> Self {
            Self {
                found,
                sent,
                sends: Mutex::new(0),
            }
        }
    }

    impl TransferProvider for Provider {
        fn find(
            &self,
            _: &str,
        ) -> impl Future<Output = Result<Option<TransferState>, Unavailable>> + Send {
            ready(Ok(self.found.clone()))
        }

        fn send(
            &self,
            _: &Transfer,
        ) -> impl Future<Output = Result<Option<TransferState>, Unavailable>> + Send {
            *self.sends.lock().expect("unpoisoned") += 1;
            ready(Ok(self.sent.clone()))
        }
    }

    fn id() -> PayoutId {
        PayoutId(Uuid::nil())
    }

    fn sent() -> TransferState {
        TransferState::Sent {
            provider_id: "7".to_owned(),
            fee: Money::from_kobo(1_075).expect("valid"),
        }
    }

    async fn outcome(store: &Store, provider: &Provider) -> (Progress, Vec<String>, u32) {
        let progress = send_payout(store, provider, id()).await.expect("moved");
        let said = store.said.lock().expect("unpoisoned").clone();
        let sends = *provider.sends.lock().expect("unpoisoned");
        (progress, said, sends)
    }

    #[tokio::test]
    async fn a_new_transfer_is_started_and_then_waited_for() {
        let provider = Provider::new(None, Some(TransferState::Waiting));
        let (progress, said, sends) = outcome(&Store::default(), &provider).await;
        assert_eq!((progress, said, sends), (Progress::Waiting, vec![], 1));
    }

    #[tokio::test]
    async fn a_transfer_that_exists_is_never_sent_again() {
        let provider = Provider::new(Some(sent()), Some(TransferState::Waiting));
        let (progress, said, sends) = outcome(&Store::default(), &provider).await;
        assert_eq!(progress, Progress::Done);
        assert_eq!((said, sends), (vec!["sent 7 fee 1075".to_owned()], 0));
    }

    #[tokio::test]
    async fn a_failed_or_refused_transfer_fails_the_payout() {
        let failed = TransferState::Failed {
            provider_id: "8".to_owned(),
        };
        let provider = Provider::new(Some(failed), None);
        let (_, said, _) = outcome(&Store::default(), &provider).await;
        assert_eq!(said, [r#"failed Some("8")"#]);

        let refused = Provider::new(None, None);
        let (progress, said, sends) = outcome(&Store::default(), &refused).await;
        assert_eq!(
            (progress, said, sends),
            (Progress::Done, vec!["failed None".to_owned()], 1)
        );
    }

    #[tokio::test]
    async fn a_finished_payout_is_left_alone() {
        let store = Store {
            done: true,
            ..Store::default()
        };
        let provider = Provider::new(None, Some(sent()));
        let (progress, said, sends) = outcome(&store, &provider).await;
        assert_eq!((progress, said, sends), (Progress::Done, vec![], 0));
    }
}
