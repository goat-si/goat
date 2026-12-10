//! GOAT's instructions in the OpenCode 2 session's "goat" instructions entry.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/goatEntry.ts:1-77` (P0-01.8, GOAT 1
//! #3973). The server's own background work for the session reads that entry, so the host replaces
//! it (`session.withdraw_memory`) when memory goes off instead of waiting for the next turn to
//! rewrite it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_engine_api::EngineError;

use super::session::api::{Api, ApiError};
use super::timing::{Delay, Signal};

/// How long a withdrawal may take to replace the entry (`goatEntry.ts:10`).
pub(super) const GOAT_ENTRY_WITHDRAW: Duration = Duration::from_secs(10);
/// How long a withdrawal waits before writing again after an abandoned write (`goatEntry.ts:12`).
pub(super) const GOAT_ENTRY_SETTLE: Duration = Duration::from_secs(1);

/// The instructions entry of one session (`goatEntry.ts:33-77` `GoatInstructionsEntry`).
pub(super) struct GoatEntry {
    api: Api,
    session_id: String,
    /// Writes go out one at a time, in call order (a fair lock queues them).
    order: tokio::sync::Mutex<()>,
    /// An earlier write was abandoned (aborted, timed out) before the server answered, so it may
    /// still land after a later one (review R1 P2-2).
    abandoned: Arc<AtomicBool>,
}

/// Marks the entry abandoned when a write in flight is dropped before its answer.
struct InFlight {
    abandoned: Arc<AtomicBool>,
    answered: bool,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if !self.answered {
            self.abandoned.store(true, Ordering::SeqCst);
        }
    }
}

/// Why a write did not land.
#[derive(Debug)]
pub(super) enum WriteError {
    Cancelled,
    Api(ApiError),
    /// The entry was rewritten, but an abandoned earlier write may still reach the server.
    MayLandLate,
}

impl WriteError {
    /// The server has no instructions entry endpoint (`isMissingEntryEndpoint`).
    pub(super) fn missing_entry_endpoint(&self) -> bool {
        matches!(self, Self::Api(error) if error.missing_entry_endpoint())
    }
}

impl GoatEntry {
    pub(super) fn new(api: Api, session_id: String) -> Self {
        Self {
            api,
            session_id,
            order: tokio::sync::Mutex::new(()),
            abandoned: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Writes `value` after any earlier write has settled, so the last call's value lands last;
    /// ends when `signal` fires (`goatEntry.ts:43-54` `write`).
    pub(super) async fn write(&self, value: &str, signal: &Signal) -> Result<(), WriteError> {
        let _turn = signal
            .guard(self.order.lock())
            .await
            .map_err(|_| WriteError::Cancelled)?;
        if signal.aborted() {
            return Err(WriteError::Cancelled);
        }
        let mut in_flight = InFlight {
            abandoned: self.abandoned.clone(),
            answered: false,
        };
        let put = self.api.instructions_put(&self.session_id, "goat", value);
        match signal.guard(put).await {
            Ok(answer) => {
                // Only a reply from the server settles the write. A transport failure (a reset
                // after the request went out) or a timeout leaves it uncertain: the server may still
                // apply it later, so it counts as abandoned (review R2 P1).
                in_flight.answered =
                    !matches!(answer, Err(ApiError::Transport | ApiError::Cancelled));
                answer.map_err(WriteError::Api)
            }
            Err(_) => Err(WriteError::Cancelled),
        }
    }

    /// Rewrites the entry with `value`, bounded at 10 s by `wait` (the session's timer) and
    /// cancelled with `parent`. When an earlier write was abandoned it may reach the server after
    /// this one: wait [GOAT_ENTRY_SETTLE] and write `value` again (`goatEntry.ts:60-76` `replace`).
    ///
    /// Fail-closed beyond the TS (review R1 P1-1): the server has no way to cancel the abandoned
    /// write, so it can still land after both rewrites and the settle and put the memory-bearing
    /// instructions back. After rewriting, a withdrawal that had an abandoned write in flight
    /// answers an error; the host then stops the session (`EngineSession::withdraw_memory`), which
    /// closes an owned server, and the next start writes the entry again before its first turn.
    pub(super) async fn replace(
        &self,
        value: &str,
        wait: &Delay,
        parent: &Signal,
    ) -> Result<(), EngineError> {
        let controller = Signal::new();
        let rewrite = async {
            self.write(value, &controller).await?;
            if !self.abandoned.load(Ordering::SeqCst) {
                return Ok(());
            }
            wait(GOAT_ENTRY_SETTLE, controller.clone())
                .await
                .map_err(|_| WriteError::Cancelled)?;
            self.write(value, &controller).await?;
            Err::<(), WriteError>(WriteError::MayLandLate)
        };
        let could_not =
            || EngineError::Transport("OpenCode 2 could not replace GOAT's instructions".into());
        let result = tokio::select! {
            written = rewrite => written.map_err(|error| match error {
                WriteError::MayLandLate => EngineError::Transport(
                    "OpenCode 2 replaced GOAT's instructions, but an earlier write may still land".into(),
                ),
                _ => could_not(),
            }),
            waited = wait(GOAT_ENTRY_WITHDRAW, controller.clone()) => match waited {
                Ok(()) => Err(EngineError::Transport(
                    "OpenCode 2 did not replace GOAT's instructions within 10 s".into(),
                )),
                Err(_) => Err(could_not()),
            },
            _ = parent.cancelled() => Err(could_not()),
        };
        controller.abort();
        result
    }
}

#[cfg(test)]
#[path = "goat_entry_tests.rs"]
mod tests;
