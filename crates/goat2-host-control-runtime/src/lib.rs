//! GOAT 2 host: control-plane runtime (approval gate, machine drain/placement, decommission,
//! provider/settings control handlers, fleet HTTP, REPL), moved up out of `goat2-host-core`
//! (P16-1 Wave C2.1).

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

use async_trait::async_trait;
use goat2_host_core::api::SurfaceResult;
use goat2_host_core::control::ControlRuntimePort;
use goat2_host_core::core::Host;
use goat2_host_peer::rpc::{
    MachineDecommissionStep, MachineDecommissionTargetRequest, MachineDrainAction,
};

pub mod control;

// Path aliases so moved files keep resolving `crate::...` paths cleanly.
pub(crate) use goat2_host_core::{
    api, control_plane, core, cua, engine, grants, http_guard, identity, mcp, pen_links, providers,
    screen, util, worktree,
};
#[cfg(test)]
pub(crate) use goat2_host_core::{gate_log, stall, store};

/// Installs the control-plane runtime on [HostOptions::with_control_runtime].
pub struct ControlRuntimeDispatch;

#[async_trait]
impl ControlRuntimePort for ControlRuntimeDispatch {
    fn apply_peer_drain_action(
        &self,
        host: &Host,
        action: MachineDrainAction,
        if_fence: Option<&str>,
    ) -> SurfaceResult {
        control::machine::apply_peer_drain_action(host, action, if_fence)
    }

    async fn handle_peer_decommission(
        &self,
        host: &Host,
        step: MachineDecommissionStep,
        confirm_device_id: &str,
        request: MachineDecommissionTargetRequest,
    ) -> SurfaceResult {
        control::decommission::handle_peer_decommission(host, step, confirm_device_id, request)
            .await
    }

    async fn handle_peer_forget(&self, host: &Host, device_id: &str) -> SurfaceResult {
        control::decommission::handle_peer_forget(host, device_id).await
    }
}
