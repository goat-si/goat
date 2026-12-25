//! `machine.hide` and `machine.unhide`: which bound machines this hub shows.

use super::*;

/// Hide (`hidden: true`) or show a bound machine on this hub (#4438). A hidden machine keeps its binding,
/// link and history; it is left out of `thread.list` with `allHosts`, `host.status`, placement and machine
/// pickers, and `machine.status` still lists it with `hidden: true`.
pub fn set_machine_hidden(host: &Host, node_id: &str, hidden: bool) -> SurfaceResult {
    if !validate_device_id(node_id) {
        return drain_registry_error_to_surface(DrainRegistryError::InvalidNodeId);
    }
    let links = host.mesh_state().pen_links();
    let Some(links) = links else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "Remote machines are not available on this host now.",
            true,
        );
    };
    match links.set_machine_hidden(node_id, hidden) {
        Ok(()) => {
            host.scheduler().touch();
            SurfaceResult::ok(json!({ "nodeId": node_id, "hidden": hidden }))
        }
        Err(crate::pen_links::MachineEnableError::NotFound) => SurfaceResult::err(
            ErrorCode::NotFound,
            "machine_not_found",
            "No remote machine is bound to that device id.",
            false,
        ),
        Err(crate::pen_links::MachineEnableError::Persist(err)) => SurfaceResult::err(
            ErrorCode::Internal,
            "persist_failed",
            format!("Could not save the machine's visibility: {err}"),
            true,
        ),
    }
}

async fn hide_call(
    host: &Host,
    caller: &Caller,
    path: &'static str,
    args: MachineHideArgs,
    hidden: bool,
) -> SurfaceResult {
    if !validate_device_id(&args.node_id) {
        return drain_registry_error_to_surface(DrainRegistryError::InvalidNodeId);
    }
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, path, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };
    let mut res = set_machine_hidden(host, &args.node_id, hidden);
    if let SurfaceResult::Ok { ref mut value, .. } = res {
        crate::control::redact_host_value(host, value);
    }
    res
}

/// `machine.hide`: hide a bound (often retired or powered-off) machine from this hub's fleet views.
pub async fn hide(host: &Host, caller: &Caller, args: MachineHideArgs) -> SurfaceResult {
    hide_call(host, caller, "machine.hide", args, true).await
}

/// `machine.unhide`: show a hidden machine again (the reverse of `machine.hide`).
pub async fn unhide(host: &Host, caller: &Caller, args: MachineHideArgs) -> SurfaceResult {
    hide_call(host, caller, "machine.unhide", args, false).await
}
