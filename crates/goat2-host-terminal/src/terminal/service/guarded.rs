//! Typing that is allowed only on the screen it was decided on.
//!
//! A paste and the Enter that submits it are two writes under the typing lease. The socket writer checks each of them
//! against a [ScreenRevision] right before its bytes leave, so output, a resize or a new attach that arrived meanwhile
//! refuses it and nothing is typed. The Enter gets a revision of its own, read after the paste was drawn: the caller looks
//! at the screen again and sees its text in the input field, not a prompt that would take the Enter as its answer.
//!
//! An Enter also dies with any other input to the terminal. An interrupt voids it on arrival, before it waits for the write
//! gate and even when the lease refuses it, and the delay before an Enter never holds that gate.
//!
//! What is left: the CLI may have printed something that has not reached this host when the writer checks. herdr-core has
//! no write that depends on a position, so this window (the output still in the CLI's pty, the core and the socket) cannot
//! be closed here. Callers keep it harmless by reading the screen after every answer.

use std::sync::atomic::Ordering;
use std::time::Duration;

use super::super::lease::{PaneInput, WriteOutcome};
use super::leased::{InputCheck, InputCount};
use super::screen::ScreenRevision;
use super::{TerminalError, TerminalService};

/// The longest wait before an Enter.
pub const MAX_ENTER_DELAY: Duration = Duration::from_secs(10);

/// What changed since the screen was read. Nothing was typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleInput {
    /// Another attach, or the terminal ended.
    Attach,
    Grid,
    /// New output, also when it has arrived but is not in the buffer yet.
    Output,
    /// An interrupt or other input came after the paste.
    OtherInput,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckedWrite {
    /// The lease and its ledger decided, as for [`TerminalService::write_leased`].
    Lease(WriteOutcome),
    /// Refused, and the input's sequence number is still free.
    Stale(StaleInput),
}

impl CheckedWrite {
    /// The bytes were written by this call.
    pub fn is_written(&self) -> bool {
        matches!(
            self,
            Self::Lease(WriteOutcome::Acked {
                deduplicated: false,
                ..
            })
        )
    }
}

/// The one Enter that may follow a paste. It is spent by [`TerminalService::enter_at_revision`], whatever comes of it.
pub struct PendingEnter {
    attach_id: u64,
    /// The inputs up to the paste, itself included, and the interrupts up to the call that asked for it.
    count: InputCount,
    input: PaneInput,
}

impl std::fmt::Debug for PendingEnter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingEnter")
            .field("attach_id", &self.attach_id)
            .field("input_seq", &self.input.input_seq)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct CheckedPaste {
    pub outcome: CheckedWrite,
    /// Set when the paste was written.
    pub enter: Option<PendingEnter>,
}

impl TerminalService {
    /// Writes `input` (framed text without an Enter) only while the terminal still shows `expected`.
    pub async fn paste_at_revision(
        &self,
        address: &str,
        input: PaneInput,
        expected: ScreenRevision,
    ) -> Result<CheckedPaste, TerminalError> {
        let attached = self.live(address)?;
        // Before the paste waits for the write gate: an interrupt pressed meanwhile is meant for it.
        let interrupts = attached.control.interrupts.load(Ordering::Acquire);
        let enter_input = PaneInput {
            bytes: b"\r".to_vec(),
            input_seq: input.input_seq.saturating_add(1),
            ..input.clone()
        };
        let check = InputCheck {
            expected,
            since_paste: None,
        };
        let (outcome, inputs) = self.write_checked(&attached, input, Some(check)).await?;
        let enter = inputs
            .filter(|_| outcome.is_written())
            .map(|inputs| PendingEnter {
                attach_id: attached.id,
                count: InputCount { inputs, interrupts },
                input: enter_input,
            });
        Ok(CheckedPaste { outcome, enter })
    }

    /// Waits `delay` (at most [MAX_ENTER_DELAY]), then presses Enter only while the terminal still shows `expected` and
    /// got no input since the paste.
    pub async fn enter_at_revision(
        &self,
        address: &str,
        pending: PendingEnter,
        expected: ScreenRevision,
        delay: Duration,
    ) -> Result<CheckedWrite, TerminalError> {
        tokio::time::sleep(delay.min(MAX_ENTER_DELAY)).await;
        let attached = self.live(address)?;
        if attached.id != pending.attach_id {
            return Ok(CheckedWrite::Stale(StaleInput::Attach));
        }
        let check = InputCheck {
            expected,
            since_paste: Some(pending.count),
        };
        let (outcome, _) = self
            .write_checked(&attached, pending.input, Some(check))
            .await?;
        Ok(outcome)
    }
}

impl super::Attached {
    /// What about the terminal is no longer as `expected`.
    pub(super) fn stale_against(&self, expected: ScreenRevision) -> Option<StaleInput> {
        if self.id != expected.attach_id
            || self.revoked.load(Ordering::Acquire)
            || self.exited().is_some()
        {
            return Some(StaleInput::Attach);
        }
        match self.revision() {
            Some((now, _)) if now.grid_seq != expected.grid_seq => Some(StaleInput::Grid),
            Some((now, _)) if now.output_seq == expected.output_seq => None,
            _ => Some(StaleInput::Output),
        }
    }
}
