//! Host methods filed with the MCP effects that code staying in host-core calls as well: the peer-side
//! executors of remote dispatch (schedules, thread list, diagnostics, organize and resend), the reply and
//! run waits, the screen surface policy and the thread.send refusal mapping. They live here so the MCP
//! effects (core::mcp_ops) can move up into goat2-host-mcp-dispatch.

use goat2_contracts::{Fold, HostSettings, RuntimeMode, ThreadId, ThreadStartMcpRole};
use serde_json::json;

use crate::api::{ErrorCode, SurfaceResult};
use crate::core::{ChildOutcome, Host};
use crate::diagnostics::{DEFAULT_RING_CAPACITY, HostDiagnosticsOptions, HostLogLevel};
use crate::screen::supervisor::DisabledScreenSurfaces;

mod thread_ops;
mod waits;

fn refusal_to_surface(r: crate::core::actor::Refusal) -> SurfaceResult {
    let e = crate::api::command_error(r.code, r.message);
    SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
}

impl Host {
    pub fn set_thread_parent(
        &self,
        id: &ThreadId,
        parent: Option<&ThreadId>,
        source_ceiling: Option<&RuntimeMode>,
        parent_ceiling: Option<&RuntimeMode>,
    ) -> SurfaceResult {
        match self.commit_display_parent(id, parent, source_ceiling, parent_ceiling) {
            Ok(sequence) => SurfaceResult::ok(json!({ "sequence": sequence })),
            Err(r) => refusal_to_surface(r),
        }
    }

    /// Checks `host.diagnostics` options (here and for a peer's read of this machine).
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type
    pub fn host_diagnostics_options(
        include_logs: Option<bool>,
        log_limit: Option<usize>,
        min_log_level: Option<HostLogLevel>,
        log_category: Option<String>,
        rescan_strays: bool,
        rescan_storage: bool,
    ) -> Result<HostDiagnosticsOptions, SurfaceResult> {
        let log_limit = match log_limit {
            Some(limit) if !(1..=DEFAULT_RING_CAPACITY).contains(&limit) => {
                return Err(err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!("logLimit must be between 1 and {DEFAULT_RING_CAPACITY} (got {limit})"),
                ));
            }
            Some(limit) => limit,
            None => 100,
        };
        if log_category
            .as_deref()
            .is_some_and(|category| category.trim().is_empty())
        {
            return Err(err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "logCategory must be a non-empty string when provided",
            ));
        }
        Ok(HostDiagnosticsOptions {
            include_logs: include_logs.unwrap_or(true),
            log_limit,
            min_log_level,
            log_category,
            rescan_strays,
            rescan_storage,
            probe_wsl: false,
        })
    }

    /// This machine's diagnostics snapshot as the `host.diagnostics` answer.
    pub async fn host_diagnostics_value(&self, opts: HostDiagnosticsOptions) -> SurfaceResult {
        let Some(snapshot) = crate::api::WsHost::diagnostics_snapshot(self, opts).await else {
            return err(
                ErrorCode::Unavailable,
                "diagnostics_unavailable",
                "Host diagnostics are not available on this host",
            );
        };
        match serde_json::to_value(&snapshot) {
            Ok(val) => SurfaceResult::ok(val),
            Err(_) => err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize host diagnostics snapshot",
            ),
        }
    }

    /// Installs the per-call screen surface check that reads the live built-in skill toggles, so
    /// a turned-off surface refuses calls in `screen.run` and `code.run` cells alike. Fails
    /// closed (every surface off) once the host is gone.
    pub fn install_screen_surface_policy(&self) {
        let inner = std::sync::Arc::downgrade(&self.inner);
        self.inner
            .screen
            .supervisor()
            .set_surface_policy(std::sync::Arc::new(move |_thread| {
                inner.upgrade().map_or(
                    DisabledScreenSurfaces {
                        tab: true,
                        phone: true,
                        app: true,
                    },
                    |inner| disabled_screen_surfaces(&inner.settings.get()),
                )
            }));
    }
}

/// A target actor's refusal of a `thread.send` (local or from a peer): an argument it could not
/// take is `invalid_params` / `invalid_request` / `payload_too_large` (nothing was written and the
/// thread still takes sends); anything else is `thread_not_sendable`.
pub fn thread_send_refusal(r: crate::core::actor::Refusal) -> SurfaceResult {
    use crate::api::Reason;
    match r.code {
        Reason::InvalidParams => err(ErrorCode::InvalidRequest, "invalid_params", r.message),
        Reason::InvalidRequest => err(ErrorCode::InvalidRequest, "invalid_request", r.message),
        Reason::PayloadTooLarge => err(ErrorCode::InvalidRequest, "payload_too_large", r.message),
        Reason::BrainFenced => err(ErrorCode::FailedPrecondition, "brain_fenced", r.message),
        // Accepted, but the Hub did not confirm it: never report it as unsendable.
        Reason::UnknownOutcome => err(ErrorCode::UnknownOutcome, "unknown_outcome", r.message),
        _ => err(ErrorCode::Conflict, "thread_not_sendable", r.message),
    }
}

pub fn err(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

pub fn internal(e: impl std::fmt::Display) -> SurfaceResult {
    err(ErrorCode::Internal, "internal", e.to_string())
}

/// Screen surfaces turned off by a built-in skill toggle in Settings: `browser` turns off tabs,
/// `phone-use` the phone surface and `computer-use` desktop apps.
pub fn disabled_screen_surfaces(settings: &HostSettings) -> DisabledScreenSurfaces {
    let off = |skill: &str| settings.disabled_built_in_skills.iter().any(|s| s == skill);
    DisabledScreenSurfaces {
        tab: off("browser"),
        phone: off("phone-use"),
        app: off("computer-use"),
    }
}

pub fn task_with_role_prefix(task: &str, role: Option<ThreadStartMcpRole>) -> String {
    let role_str = match role {
        None | Some(ThreadStartMcpRole::General) => return task.to_owned(),
        Some(ThreadStartMcpRole::Implementation) => "implementation",
        Some(ThreadStartMcpRole::Research) => "research",
        Some(ThreadStartMcpRole::Review) => "review",
        Some(ThreadStartMcpRole::Design) => "design",
        Some(ThreadStartMcpRole::Test) => "test",
    };
    format!("Act as the {role_str} sub-agent for this task.\n\n{task}")
}

#[cfg(any(test, feature = "test-support"))]
pub type PromotionRaceHook = (ThreadId, Box<dyn FnOnce() + Send>);

#[cfg(any(test, feature = "test-support"))]
pub static PROMOTION_RACE_HOOK: std::sync::Mutex<Option<PromotionRaceHook>> =
    std::sync::Mutex::new(None);

#[cfg(any(test, feature = "test-support"))]
pub fn run_promotion_race_hook(child: &ThreadId) {
    let hook = {
        let mut slot = PROMOTION_RACE_HOOK.lock().unwrap();
        if slot.as_ref().is_some_and(|(id, _)| id == child) {
            slot.take()
        } else {
            None
        }
    };
    if let Some((_, hook)) = hook {
        hook();
    }
}

/// Whether a thread's fold has nothing in flight for a reply wait: no run, and no input queued,
/// held for a resend, steering, steered, or starting a run.
pub fn fold_is_idle(fold: &Fold) -> bool {
    fold.active_run_id.is_none()
        && fold.queued_inputs.is_empty()
        && fold.held_inputs.is_empty()
        && fold.pending_steers.is_empty()
        && fold.steered_inputs.is_empty()
        && fold.starting_input_ids.is_empty()
}

pub fn outcome_json(o: &ChildOutcome) -> serde_json::Value {
    json!({
        "childThreadId": o.child_thread_id,
        "childRunId": o.child_run_id,
        "status": o.status,
        "summary": o.summary,
        "cursor": o.cursor,
    })
}
