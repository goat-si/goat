//! Shared cross-thread history gating helpers for `goat2-host-mcp-dispatch` (#5975).

use goat2_contracts::ThreadId;

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;
use goat2_host_ports::core::mcp_ops::outside_client_for_caller;

/// Checks whether `caller` may read another thread's history (or a remote thread when
/// `remote_host` is true). Returns `Ok(used_override)` when permitted (`used_override == true`
/// means authorization relied on the `#5975` owner-interactive remote-launch override rather than
/// raw `effective_thread_capabilities(..).history`), or `Err(SurfaceError)` when denied.
pub(crate) async fn authorize_history_access(
    host: &Host,
    caller: &Caller,
    target: &ThreadId,
    remote_host: bool,
    remote_wording: bool,
) -> Result<bool, SurfaceError> {
    if outside_client_for_caller(caller).is_some() || (!remote_host && &caller.thread_id == target)
    {
        return Ok(false);
    }
    if crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id).history {
        return Ok(false);
    }
    if crate::bot::capabilities::owner_interactive_remote_launch_cross_thread(
        host,
        &caller.thread_id,
        &caller.run_id,
    )
    .await
    {
        return Ok(true);
    }
    let message = if remote_host && remote_wording {
        "This thread cannot read remote conversation history."
    } else {
        "This thread cannot read other conversation history."
    };
    Err(SurfaceError::new(
        ErrorCode::PermissionDenied,
        "capability_denied",
        message,
        false,
    ))
}

/// Post-wait recheck (A-Gate Sec P2-2): when a wait was authorized solely via the remote-launch
/// override, re-verify eligibility before returning the waited payload so a run tainted or
/// downgraded while parked does not receive cross-thread history.
pub(crate) async fn gate_wait_result_if_override(
    host: &Host,
    caller: &Caller,
    used_override: bool,
    remote_host: bool,
    result: SurfaceResult,
) -> SurfaceResult {
    if !used_override || !matches!(result, SurfaceResult::Ok { .. }) {
        return result;
    }
    let still_ok = crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
        .history
        || crate::bot::capabilities::owner_interactive_remote_launch_cross_thread(
            host,
            &caller.thread_id,
            &caller.run_id,
        )
        .await;
    if still_ok {
        return result;
    }
    let message = if remote_host {
        "This thread cannot read remote conversation history."
    } else {
        "This thread cannot read other conversation history."
    };
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "capability_denied",
        message,
        false,
    )
}
