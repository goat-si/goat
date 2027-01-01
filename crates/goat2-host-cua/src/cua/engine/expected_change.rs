//! Prove dismissal by absence from a complete process window list. Reconfiguration requires
//! `committed: "committed"` on this write (ActionCommit::Committed confirms the edit ended with
//! the value in place). Otherwise keep the ambiguous driver result.

use super::*;
use crate::cua::desktop::expected_change::{
    COMMITTED_EVIDENCE, ExpectedChange, WINDOW_CLOSED_EVIDENCE, driver_committed_the_edit,
};
use crate::cua::desktop::window_closure::authoritative_ids;

/// Bounded settle intervals after an intentional dismissal whose window tears down asynchronously
/// (e.g., Windows 11 WinUI3 Notepad CloseButton returning UIA Invoke before HWND teardown).
const CLOSE_SETTLE_DELAYS_MS: [u64; 3] = [60, 120, 200];

impl CuaAppEngine {
    /// The evidence of the expected change when it happened; None means unproven (a read failed,
    /// came back incomplete, still lists the window, or the driver did not report a commit).
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn prove_expected_change(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        change: ExpectedChange,
        reply: &Value,
        pid: u64,
        window_id: u64,
        before_window_ids: Option<&[u64]>,
    ) -> Result<Option<Vec<String>>, AppError> {
        if change == ExpectedChange::Reconfiguration {
            return Ok(
                driver_committed_the_edit(reply).then(|| vec![COMMITTED_EVIDENCE.to_owned()])
            );
        }
        let Ok(pid_i64) = i64::try_from(pid) else {
            return Ok(None);
        };
        for attempt in 0..=CLOSE_SETTLE_DELAYS_MS.len() {
            if attempt > 0 {
                let remaining = ctx
                    .deadline
                    .saturating_duration_since(tokio::time::Instant::now());
                if remaining < Duration::from_millis(50) {
                    break;
                }
                let delay = Duration::from_millis(CLOSE_SETTLE_DELAYS_MS[attempt - 1])
                    .min(remaining.saturating_sub(Duration::from_millis(25)));
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
            }
            if self.is_emergency_stopped() || self.pause().is_paused() {
                return Ok(None);
            }
            let Some(driver) = inner.driver.as_ref() else {
                return Ok(None);
            };
            if driver.is_connection_lost() {
                return Ok(None);
            }
            let generation = inner.generation.to_string();
            let listing = driver
                .call_envelope("list_windows", json!({"pid": pid}), ctx.deadline)
                .await;
            if driver_envelope_wedge_kind(&listing.envelope) == DriverWedgeKind::Immediate {
                inner.timeout_suspect = true;
            }
            let person_stopped = self.dispatch_embedded_daemon_signals(inner, &listing.envelope);
            Self::record_driver_call_outcome(inner, &listing.envelope);
            if is_driver_connection_lost(&listing.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
                return Ok(None);
            }
            if person_stopped {
                return Err(AppError::new(
                    "stopped_by_person",
                    "A person stopped computer use.",
                    Effect::Unknown,
                ));
            }
            if driver_error(&listing.envelope, Some("list_windows"), None).is_some()
                || inner.generation.to_string() != generation
            {
                return Ok(None);
            }
            let listed = driver_value(&listing.envelope);
            match window_closure(listed, pid_i64, window_id) {
                WindowClosure::Closed => return Ok(Some(vec![WINDOW_CLOSED_EVIDENCE.to_owned()])),
                WindowClosure::Unproven => return Ok(None),
                WindowClosure::Present => {
                    // Abort extra settle polls immediately if a new dialog (e.g. "Save changes?")
                    // appeared for this process while the bound window remained open.
                    let new_dialog_appeared = before_window_ids.is_some_and(|before| {
                        authoritative_ids(listed, pid_i64).is_some_and(|ids| {
                            ids.iter()
                                .any(|id| *id != window_id && !before.contains(id))
                        })
                    });
                    if new_dialog_appeared {
                        return Ok(None);
                    }
                }
            }
        }
        Ok(None)
    }
}
