//! Input written under the typing lease, and the count of inputs that voids a waiting Enter.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::oneshot;

use super::super::client::{FrameGuard, HcError};
use super::super::frame::FrameWriteFate;
use super::super::lease::{PaneInput, PrepareWrite, WriteOutcome};
use super::guarded::{CheckedWrite, StaleInput};
use super::io::broadcast_expiry;
use super::screen::ScreenRevision;
use super::{Attached, PaneControl, TerminalError, TerminalService, brain_holds};

/// What must still hold when the writer reaches an input.
#[derive(Debug, Clone, Copy)]
pub(super) struct InputCheck {
    pub(super) expected: ScreenRevision,
    /// Set for an Enter: nothing may have come since its paste.
    pub(super) since_paste: Option<InputCount>,
}

/// How much came to a terminal: inputs that were sent to the writer, and interrupts that arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct InputCount {
    pub(super) inputs: u64,
    pub(super) interrupts: u64,
}

impl PaneControl {
    /// Counts an input that is about to be written; the count with it.
    pub(super) fn count_input(&self) -> u64 {
        self.inputs.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Counts an interrupt when it arrives: it waits for the write gate like any input, and an Enter must not slip in
    /// before it. It keeps a count of its own, because the lease may still refuse it.
    pub(super) fn note_interrupt(&self, bytes: &[u8]) {
        if is_interrupt(bytes) {
            self.interrupts.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn input_count(&self) -> InputCount {
        InputCount {
            inputs: self.inputs.load(Ordering::Acquire),
            interrupts: self.interrupts.load(Ordering::Acquire),
        }
    }
}

/// Ctrl+C as a control byte, as a kitty keyboard key, as an xterm `modifyOtherKeys` key, or as a Windows console key.
fn is_interrupt(bytes: &[u8]) -> bool {
    const C: &str = "99";
    // The modifiers are sent as a bit set plus one, and the locks have bits of their own.
    let has_ctrl = |field: Option<&str>| {
        field
            .and_then(|field| field.split(':').next()?.parse::<u32>().ok())
            .is_some_and(|modifiers| modifiers.saturating_sub(1) & 4 != 0)
    };
    let is_key = |sequence: &[u8]| {
        let Some(len) = sequence.iter().position(|b| (0x40..=0x7e).contains(b)) else {
            return false;
        };
        let Ok(parameters) = std::str::from_utf8(&sequence[..len]) else {
            return false;
        };
        let fields: Vec<&str> = parameters.split(';').collect();
        match sequence[len] {
            // The key can have the codes of other layouts beside it.
            b'u' => fields[0].split(':').any(|code| code == C) && has_ctrl(fields.get(1).copied()),
            b'~' => {
                fields[0] == "27" && fields.get(2) == Some(&C) && has_ctrl(fields.get(1).copied())
            }
            b'_' => parameters.starts_with("67;46;3;1;"),
            _ => false,
        }
    };
    bytes.contains(&0x03)
        || (0..bytes.len()).any(|at| bytes[at..].strip_prefix(b"\x1b[").is_some_and(is_key))
}

impl TerminalService {
    /// Writes collaborative terminal input gated by `(client_id, lease_epoch, lease_token, input_seq)`.
    ///
    /// Enforces H-45 single-writer lease ownership, strict monotonic sequence contiguity with
    /// idempotent deduplication (`input_seq <= last_acked_seq`), single-frame atomic dispatch, and
    /// writer-side Drop-guarded fate tracking so disconnects or aborts after dispatch start are
    /// recorded as non-retryable [`WriteOutcome::OutcomeUnknown`] even if the caller is cancelled.
    pub async fn write_leased(
        &self,
        address: &str,
        input: PaneInput,
    ) -> Result<WriteOutcome, TerminalError> {
        let attached = self.live(address)?;
        match self.write_checked(&attached, input, None).await? {
            (CheckedWrite::Lease(outcome), _) => Ok(outcome),
            (CheckedWrite::Stale(_), _) => Err(HcError::Protocol(
                "an input without a screen check was refused by one".into(),
            )
            .into()),
        }
    }

    /// [Self::write_leased] with an optional check of the screen, made right before the bytes leave. Also returns the
    /// terminal's input count with this input, when it reached the writer.
    pub(super) async fn write_checked(
        &self,
        attached: &Arc<Attached>,
        input: PaneInput,
        check: Option<InputCheck>,
    ) -> Result<(CheckedWrite, Option<u64>), TerminalError> {
        brain_holds()?;
        let control = &attached.control;
        control.note_interrupt(&input.bytes);
        // Held until the writer settles this frame's fate (moved into `on_fate` below), even when
        // this caller is cancelled: no lease change lands while the frame may still be written.
        let gate = control.input_order.clone().lock_owned().await;

        // Before the ledger: input that came after the paste may have taken the Enter's sequence number, and the
        // ledger would then answer that the Enter was written.
        let since_paste = check.and_then(|check| check.since_paste);
        if since_paste.is_some_and(|count| count != control.input_count()) {
            return Ok((CheckedWrite::Stale(StaleInput::OtherInput), None));
        }

        let now_ms = self.lease_clock.now_ms();
        {
            let mut lease = control.lease.lock().unwrap_or_else(PoisonError::into_inner);
            broadcast_expiry(attached, &mut lease, now_ms);
            if let PrepareWrite::Immediate(outcome) = lease.prepare_write(&input, now_ms) {
                return Ok((CheckedWrite::Lease(outcome), None));
            }
        }
        // An Enter is not counted: the writer compares with the count of its paste.
        let counted = since_paste.map_or_else(|| control.count_input(), |count| count.inputs);

        let lease_for_guard = control.lease.clone();
        let clock_for_guard = self.lease_clock.clone();
        let attached_for_guard = attached.clone();
        let client_id = input.client_id.clone();
        let lease_epoch = input.lease_epoch;
        let lease_token = input.lease_token.clone();
        let stale: Arc<Mutex<Option<StaleInput>>> = Arc::default();
        let stale_for_guard = stale.clone();
        let guard: FrameGuard = Arc::new(move || {
            if attached_for_guard.revoked.load(Ordering::Acquire) {
                return false;
            }
            let now_ms = clock_for_guard.now_ms();
            {
                let mut lease = lease_for_guard
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                broadcast_expiry(&attached_for_guard, &mut lease, now_ms);
                if !lease.is_holder_valid(&client_id, lease_epoch, &lease_token, now_ms) {
                    return false;
                }
            }
            let Some(check) = check else {
                return true;
            };
            let interrupted = check
                .since_paste
                .is_some_and(|count| count != attached_for_guard.control.input_count());
            let found = if interrupted {
                Some(StaleInput::OtherInput)
            } else {
                attached_for_guard.stale_against(check.expected)
            };
            *stale_for_guard
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = found;
            found.is_none()
        });

        let (tx, rx) = oneshot::channel::<(FrameWriteFate, WriteOutcome)>();
        let lease_for_fate = control.lease.clone();
        let clock_for_fate = self.lease_clock.clone();
        let input_seq = input.input_seq;
        let on_fate = move |fate: FrameWriteFate| {
            let now_ms = clock_for_fate.now_ms();
            let outcome = lease_for_fate
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .complete_write(lease_epoch, input_seq, fate, now_ms);
            let _ = tx.send((fate, outcome));
            drop(gate);
        };

        attached
            .client
            .send_input_with_fate(attached.channel, &input.bytes, Some(guard), on_fate)
            .await?;

        let outcome = match rx.await {
            Ok((FrameWriteFate::NotWrittenClosed, _)) => return Err(HcError::Closed.into()),
            Ok((FrameWriteFate::NotWrittenBrainDeadline, _)) => {
                return Err(HcError::BrainDeadline.into());
            }
            Ok((FrameWriteFate::NotWrittenRejected, outcome)) => {
                match *stale.lock().unwrap_or_else(PoisonError::into_inner) {
                    Some(stale) => return Ok((CheckedWrite::Stale(stale), Some(counted))),
                    None => outcome,
                }
            }
            Ok((_, outcome)) => outcome,
            Err(_) => {
                // Should never happen because WriteFateGuard always fires in Drop; fail safe as
                // non-retryable OutcomeUnknown if the channel vanished unexpectedly.
                let now_ms = self.lease_clock.now_ms();
                control
                    .lease
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .complete_write(
                        lease_epoch,
                        input_seq,
                        FrameWriteFate::OutcomeUnknown,
                        now_ms,
                    )
            }
        };
        Ok((CheckedWrite::Lease(outcome), Some(counted)))
    }
}
