//! Emailing notifications.

use std::sync::Arc;

use application::notifications::{Mailer, send_notification_email};
use domain::notifications::NotificationId;
use riverqueue::{Error, Job, JobArgs, WorkContext, WorkOutcome, Workers};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::notifications::PostgresNotifications;

/// Six attempts take about a quarter of an hour; after that the notification is only in
/// the app.
#[derive(Clone, Debug, Deserialize, JobArgs, Serialize)]
#[river(kind = "send_notification_email", max_attempts = 6)]
pub struct SendNotificationEmail {
    pub notification_id: Uuid,
}

/// Teach `workers` to email notifications.
pub fn add_workers<M>(
    workers: &mut Workers,
    store: PostgresNotifications,
    mailer: M,
) -> Result<(), Error>
where
    M: Mailer + 'static,
{
    let shared = Arc::new((store, mailer));
    
    workers.add_fn(move |_: WorkContext, job: Job<SendNotificationEmail>| {
        let shared = Arc::clone(&shared);
        async move {
            let (store, mailer) = &*shared;
            let id = NotificationId(job.args.notification_id);
            match send_notification_email(store, mailer, id).await {
                Ok(()) => Ok(WorkOutcome::Complete),
                Err(err) => {
                    tracing::warn!(error = ?err, "can't email a notification");
                    Err(err)
                }
            }
        }
    })?;
    Ok(())
}
