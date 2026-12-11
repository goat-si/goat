//! The host's own proof of an input's expected change (desktop/expected_change.rs): a dismissal
//! is proven by a complete listing of the bound process without the bound window, a
//! reconfiguration by a fresh read of the window whose changed rows hold the written value.
//! Without that proof the input keeps the driver's ambiguous answer.

use super::*;
use crate::cua::desktop::expected_change::{
    ExpectedChange, WINDOW_CLOSED_EVIDENCE, committed_value,
};
use crate::cua::desktop::tree_effect::written_value_committed;

impl CuaAppEngine {
    /// Reads what the expected change needs and returns its evidence when it happened. None means
    /// unproven (a read failed, came back incomplete, or shows something else).
    #[allow(
        clippy::too_many_arguments,
        reason = "the bound window, its baseline and the written value are separate inputs of one proof"
    )]
    pub(super) async fn prove_expected_change(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        change: ExpectedChange,
        pid: u64,
        window_id: u64,
        baseline: Option<&TreeBaseline>,
        target_token: Option<&str>,
        written: Option<&str>,
    ) -> Result<Option<Vec<String>>, AppError> {
        if self.is_emergency_stopped() || self.pause().is_paused() {
            return Ok(None);
        }
        let (tool, args) = match change {
            ExpectedChange::Dismissal => ("list_windows", json!({"pid": pid})),
            ExpectedChange::Reconfiguration => {
                let ready = baseline.is_some_and(|b| {
                    b.window_id == window_id
                        && b.connection_generation == inner.generation.to_string()
                }) && written.is_some()
                    && target_token.is_some()
                    && deadline_ms(ctx.deadline) - now_ms() >= 1500;
                if !ready {
                    return Ok(None);
                }
                (
                    "get_window_state",
                    crate::cua::desktop::bound::build_desktop_read_args(
                        pid,
                        window_id,
                        false,
                        false,
                        false,
                        crate::cua::desktop::observe_read::READ_BOUNDS[0],
                        None,
                        None,
                    ),
                )
            }
        };
        let Some(driver) = inner.driver.as_ref() else {
            return Ok(None);
        };
        if driver.is_connection_lost() {
            return Ok(None);
        }
        let generation = inner.generation.to_string();
        let reply = driver.call_envelope(tool, args, ctx.deadline).await;
        if driver_envelope_wedge_kind(&reply.envelope) == DriverWedgeKind::Immediate {
            inner.timeout_suspect = true;
        }
        let person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
        if is_driver_connection_lost(&reply.envelope)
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
        if driver_error(&reply.envelope, Some(tool), None).is_some()
            || inner.generation.to_string() != generation
        {
            return Ok(None);
        }
        let value = driver_value(&reply.envelope);
        Ok(match change {
            ExpectedChange::Dismissal => i64::try_from(pid)
                .ok()
                .is_some_and(|p| window_closure(value, p, window_id) == WindowClosure::Closed)
                .then(|| vec![WINDOW_CLOSED_EVIDENCE.to_owned()]),
            ExpectedChange::Reconfiguration => {
                let (Some(baseline), Some(written), Some(target)) =
                    (baseline, written, target_token)
                else {
                    return Ok(None);
                };
                let Some(state) = value.and_then(Value::as_object) else {
                    return Ok(None);
                };
                let whole = state.get("window_id").and_then(Value::as_u64) == Some(window_id)
                    && state.get("degraded") != Some(&Value::Bool(true))
                    && state.get("truncated") != Some(&Value::Bool(true))
                    && state.get("elements_complete") != Some(&Value::Bool(false));
                if !whole {
                    return Ok(None);
                }
                let after = parse_desktop_tree_state(state, false, None, false);
                written_value_committed(
                    &baseline.rows,
                    &after.rows,
                    target,
                    committed_value(written),
                )
                .map(|change| vec![change])
            }
        })
    }
}
