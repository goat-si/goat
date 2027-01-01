//! The full-access shortcut of the control-plane write gate (owner 2026-12-18): which gates
//! full-access lifts only for a run the person stands behind, and the same-run Decline and mode
//! re-checks every full-access shortcut makes before a write passes without a card.

use tokio::sync::OwnedMutexGuard;

use super::{GatePolicy, declined, request_id_for_scope, unavailable};
use crate::api::{Caller, SurfaceResult};
use crate::core::Host;

/// Re-checks live-write preconditions while the caller holds the thread's run fence.
#[allow(clippy::result_large_err)] // reason: the SurfaceResult goes back to the MCP caller unchanged
pub fn verify_live_write_fenced(
    host: &Host,
    caller: &Caller,
    path: &str,
    _fenced: &OwnedMutexGuard<()>,
) -> Result<(), SurfaceResult> {
    super::check_preconditions(host, caller)?;
    if host.is_thread_in_plan_mode(&caller.thread_id) {
        return Err(super::plan_mode_read_only(path));
    }
    Ok(())
}

/// The gates `RuntimeMode::FullAccess` lifted on 2026-12-18 and 2026-12-31 skip the approval card only
/// for a run the person stands behind ([crate::grants::full_access_person_run]), so a scheduled
/// run, an unattended wake, an untrusted bot or an unverified agent dispatch in full-access still
/// asks. Gates that already ran directly in full-access keep doing so for every full-access
/// caller.
pub(super) fn lifted_for_person(path: &str, target: Option<&str>) -> bool {
    use goat2_host_ports::mcp::{pen_pairing, provider_lifecycle};
    match path {
        "bot.create" | "bot.update" | "goat_apps.manage" | "machine.trust" | "machine.forget"
        | "storage.clean" => true,
        "provider.login" => target.is_some_and(|t| t.starts_with("aside:")),
        "provider.update" => target.is_some_and(provider_lifecycle::is_aside_thread_mcp_target),
        "workflow.run" => target.is_some_and(provider_lifecycle::workflow_target_has_asks),
        _ => pen_pairing::is_write_path(path),
    }
}

/// Passes a full-access write without a card unless the person declined this tool earlier in the
/// run (before raising the thread to full-access, inside a code cell, or for another payload or
/// `clientRequestId`), or the thread left full-access while this was checked.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the gate's refusal type, as in gate.rs
pub(super) async fn shortcut(
    host: &Host,
    caller: &Caller,
    path: &str,
    policy: &GatePolicy,
    fenced: OwnedMutexGuard<()>,
) -> Result<OwnedMutexGuard<()>, SurfaceResult> {
    let cloned_host = host.clone();
    let thread = caller.thread_id.clone();
    let run = caller.run_id.clone();
    let base = request_id_for_scope(&thread, &run, &policy.scope);
    let summary = policy.summary.clone();
    let tool = path.to_owned();
    let (fenced, is_declined) = tokio::task::spawn_blocking(move || {
        // The gate view keeps request ids, runs and code-cell paths but drops card titles, so the
        // title match reads the full log, and only when this run declined anything.
        let declined = cloned_host
            .gate_logs()
            .with_events(cloned_host.store().as_ref(), &thread, |events| {
                (
                    crate::grants::declined_in_run(
                        events.iter().copied(),
                        &run,
                        &base,
                        None,
                        |p| p == tool,
                    ),
                    crate::grants::run_declined_any_approval(events.iter().copied(), &run),
                )
            })
            .map_err(|_| ())
            .and_then(|(by_scope, any)| {
                if by_scope || !any {
                    return Ok(by_scope);
                }
                let lines = cloned_host.store().read_after(&thread, 0).map_err(|_| ())?;
                Ok(crate::grants::declined_in_run(
                    lines.iter().map(|l| &l.event),
                    &run,
                    &base,
                    Some(&summary),
                    |p| p == tool,
                ))
            });
        (fenced, declined)
    })
    .await
    .map_err(|_| unavailable())?;
    if is_declined.map_err(|_| unavailable())? {
        return Err(declined(&policy.scope));
    }
    if !crate::grants::full_access_mode_now(host, &caller.thread_id) {
        return Err(crate::grants::mode_changed());
    }
    Ok(fenced)
}
