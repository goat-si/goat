//! Prove dismissal by absence from a complete process window list. Reconfiguration requires
//! `committed: "committed"` on this write (ActionCommit::Committed confirms the edit ended with
//! the value in place). Otherwise keep the ambiguous driver result.

use super::*;
use crate::cua::desktop::expected_change::{
    COMMITTED_EVIDENCE, ExpectedChange, WINDOW_CLOSED_EVIDENCE, driver_committed_the_edit,
};

impl CuaAppEngine {
    /// The evidence of the expected change when it happened; None means unproven (a read failed,
    /// came back incomplete, still lists the window, or the driver did not report a commit).
    pub(super) async fn prove_expected_change(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        change: ExpectedChange,
        reply: &Value,
        pid: u64,
        window_id: u64,
    ) -> Result<Option<Vec<String>>, AppError> {
        if change == ExpectedChange::Reconfiguration {
            return Ok(
                driver_committed_the_edit(reply).then(|| vec![COMMITTED_EVIDENCE.to_owned()])
            );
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
        Ok(i64::try_from(pid)
            .ok()
            .is_some_and(|p| {
                window_closure(driver_value(&listing.envelope), p, window_id)
                    == WindowClosure::Closed
            })
            .then(|| vec![WINDOW_CLOSED_EVIDENCE.to_owned()]))
    }
}
