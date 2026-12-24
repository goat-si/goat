//! Plain answers of phones and linked machines. They go into the same record as sealed ones, so that removing the sender
//! blocks and deletes them the same way.

use std::future::Future;
use std::sync::Arc;

use goat2_contracts::{CommandError, CommandValue, RequestId, ThreadId};

use super::command::intake_error;
use super::{IntakeError, SecretIntake};

tokio::task_local! { static SENDER: PlainSender; }

/// Who sent a plain answer, as the authenticated connection states it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlainSender {
    /// A phone of this machine, by its pairing id.
    Phone(String),
    /// A linked machine. It does not say which of its phones the answer came from.
    Node(String),
}

impl PlainSender {
    /// Runs a command of this sender. The windows of this computer and its browsers run theirs without one, because
    /// nobody can remove them.
    pub async fn scope<F: Future>(self, command: F) -> F::Output {
        SENDER.scope(self, command).await
    }
}

/// A plain answer that is about to be stored.
pub struct PlainAnswer {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    /// Scope the value will be stored under. None: the thread is gone.
    pub scope: Option<String>,
    /// False for a refusal, which leaves nothing to delete.
    pub has_value: bool,
}

/// Stores an answer after its sender is on record. Without the record it is not stored, because a later removal could
/// not find it. The caller holds the answer as in progress from before this call. The row also stays when storing fails,
/// because an error does not prove that nothing was written.
pub async fn store_on_record(
    intake: Option<&Arc<SecretIntake>>,
    answer: PlainAnswer,
    now_ms: i64,
    store: impl Future<Output = Result<CommandValue, CommandError>>,
) -> Result<CommandValue, CommandError> {
    let sender = SENDER.try_with(Clone::clone).ok();
    if answer.has_value
        && let (Some(sender), Some(intake)) = (sender, intake.cloned())
    {
        tokio::task::spawn_blocking(move || intake.record_plain(&answer, &sender, now_ms))
            .await
            .unwrap_or(Err(IntakeError::LedgerUnavailable))
            .map_err(intake_error)?;
    }
    store.await
}

impl SecretIntake {
    /// Waits for the disk.
    pub(super) fn record_plain(
        &self,
        answer: &PlainAnswer,
        sender: &PlainSender,
        now_ms: i64,
    ) -> Result<(), IntakeError> {
        // A comparison takes this lock between learning the new list and reading the record, so a removal is either
        // seen here or finds this row.
        let _offers = self.lock();
        let known = match sender {
            PlainSender::Phone(id) => self.may_be_listed(id),
            PlainSender::Node(id) => self.may_be_member(id),
        };
        if !known {
            return Err(IntakeError::UnknownDevice);
        }
        let scope = answer.scope.as_deref().ok_or(IntakeError::NotOpen)?;
        self.ledger()?.record_plain(answer, scope, sender, now_ms)
    }
}
