//! Host control-plane redaction and upward runtime seam (`goat2-host-control-runtime`, P16-1 C2.1).

use std::cmp::Reverse;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_host_peer::rpc::{
    MachineDecommissionStep, MachineDecommissionTargetRequest, MachineDrainAction,
};
use serde_json::Value;

use crate::api::{Caller, CommandError, SurfaceError, SurfaceResult};
use crate::core::{Host, HostOptions};
#[cfg(any(test, feature = "test-support"))]
pub use crate::secrets::redact::redact_value;
use crate::secrets::redact::{redact_text_with_sorted, redact_value_with_sorted};

pub use goat2_host_ports::control::machine::{DrainRegistryError, MachineDrainRegistry};

const NO_CONTROL_RUNTIME: &str =
    "This host was opened without its control-plane runtime (goat2-host installs it).";

/// Peer control-plane operations implemented by `goat2-host-control-runtime` (L6): the Pen RPC
/// handlers host-core's peer dispatch answers with.
#[async_trait]
pub trait ControlRuntimePort: Send + Sync + 'static {
    fn apply_peer_drain_action(
        &self,
        host: &Host,
        action: MachineDrainAction,
        if_fence: Option<&str>,
    ) -> SurfaceResult;

    async fn handle_peer_decommission(
        &self,
        host: &Host,
        step: MachineDecommissionStep,
        confirm_device_id: &str,
        request: MachineDecommissionTargetRequest,
    ) -> SurfaceResult;

    fn handle_peer_forget(&self, host: &Host, device_id: &str) -> SurfaceResult;
}

impl HostOptions {
    /// Installs the control-plane runtime (`goat2-host-control-runtime`).
    pub fn with_control_runtime(mut self, runtime: Arc<dyn ControlRuntimePort>) -> Self {
        self.control_runtime = Some(runtime);
        self
    }
}

pub mod machine {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex, OnceLock};

    use goat2_fleet::admission::{
        AdmitContext, AdmitDecision, DrainState, PlacementKey, Reservation, admit_with_drain_state,
    };
    use goat2_host_peer::rpc::MachineDrainAction;

    pub use goat2_host_ports::control::machine::{DrainRegistryError, MachineDrainRegistry};

    use super::NO_CONTROL_RUNTIME;
    use crate::api::{ErrorCode, SurfaceResult};
    use crate::core::Host;

    /// Per-data-dir host drain registries so concurrent test hosts stay isolated and production
    /// hosts persist cordon/drain state cleanly.
    static HOST_DRAIN_REGISTRIES: OnceLock<Mutex<HashMap<PathBuf, Arc<MachineDrainRegistry>>>> =
        OnceLock::new();

    /// Obtain the [MachineDrainRegistry] associated with `host`.
    pub fn drain_registry_for_host(host: &Host) -> Arc<MachineDrainRegistry> {
        let registries = HOST_DRAIN_REGISTRIES.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = registries.lock().unwrap_or_else(|p| p.into_inner());
        map.entry(host.inner.opts.data_dir.clone())
            .or_insert_with(|| Arc::new(MachineDrainRegistry::load(&host.inner.opts.data_dir)))
            .clone()
    }

    /// Effective [DrainState] for `node_id` on `host` (local control registry overrides remote
    /// reports).
    pub fn machine_drain_state(host: &Host, node_id: &str) -> DrainState {
        let local_state = drain_registry_for_host(host).state(node_id);
        if local_state != DrainState::Active {
            return local_state;
        }
        if let Some(state) = host
            .inner
            .mesh
            .with_pen_links(|links| links.map(|links| links.machine_drain_state(node_id)))
        {
            return state;
        }
        DrainState::Active
    }

    /// Admit a placement key for `node_id` on `host`, enforcing its current [DrainState].
    pub fn admit_placement_for_host(
        host: &Host,
        node_id: &str,
        existing: Option<&Reservation>,
        key: PlacementKey,
        placer: &str,
        digest: &str,
        ctx: &AdmitContext,
    ) -> AdmitDecision {
        let drain_state = machine_drain_state(host, node_id);
        admit_with_drain_state(existing, key, placer, digest, ctx, drain_state)
    }

    pub(crate) fn apply_peer_drain_action(
        host: &Host,
        action: MachineDrainAction,
        if_fence: Option<&str>,
    ) -> SurfaceResult {
        match &host.inner.opts.control_runtime {
            Some(rt) => rt.apply_peer_drain_action(host, action, if_fence),
            None => SurfaceResult::err(
                ErrorCode::Unavailable,
                "unavailable",
                NO_CONTROL_RUNTIME,
                false,
            ),
        }
    }
}

pub mod decommission {
    use goat2_host_peer::rpc::{MachineDecommissionStep, MachineDecommissionTargetRequest};

    use super::NO_CONTROL_RUNTIME;
    use crate::api::{ErrorCode, SurfaceResult};
    use crate::core::Host;

    pub(crate) async fn handle_peer_decommission(
        host: &Host,
        step: MachineDecommissionStep,
        confirm_device_id: &str,
        request: MachineDecommissionTargetRequest,
    ) -> SurfaceResult {
        match &host.inner.opts.control_runtime {
            Some(rt) => {
                rt.handle_peer_decommission(host, step, confirm_device_id, request)
                    .await
            }
            None => SurfaceResult::err(
                ErrorCode::Unavailable,
                "unavailable",
                NO_CONTROL_RUNTIME,
                false,
            ),
        }
    }

    pub(crate) fn handle_peer_forget(host: &Host, device_id: &str) -> SurfaceResult {
        match &host.inner.opts.control_runtime {
            Some(rt) => rt.handle_peer_forget(host, device_id),
            None => SurfaceResult::err(
                ErrorCode::Unavailable,
                "unavailable",
                NO_CONTROL_RUNTIME,
                false,
            ),
        }
    }
}

fn host_secret_values(host: &Host) -> Vec<String> {
    let mut secrets: Vec<String> = host
        .inner
        .providers
        .redaction_values()
        .into_iter()
        .filter(|value| value.chars().count() >= crate::providers::MIN_SECRET_CHARS)
        .collect();
    secrets.sort_unstable_by_key(|value| Reverse(value.len()));
    secrets
}

/// Redacts a single string against live `ApprovalValues`, stored provider secrets, and the
/// shared redaction ruleset.
pub fn redact_host_text(host: &Host, text: &str) -> String {
    let secrets = host_secret_values(host);
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    redact_text_with_sorted(
        text,
        Some(host.inner.secrets.approval_values().as_ref()),
        &refs,
    )
}

/// Recursively redacts a JSON value against live `ApprovalValues`, stored provider secrets,
/// and the shared redaction ruleset.
pub fn redact_host_value(host: &Host, value: &mut Value) {
    let secrets = host_secret_values(host);
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    redact_value_with_sorted(
        value,
        Some(host.inner.secrets.approval_values().as_ref()),
        &refs,
    );
}

/// Deterministic internal command `clientRequestId` derived from caller thread, path, and key.
pub fn command_key(caller: &Caller, path: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        serde_json::to_vec(&(caller.thread_id.as_str(), path, id)).expect("serializable key"),
    );
    format!(
        "mcp-{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Converts a host `CommandError` into a redacted `SurfaceResult::Error`.
pub fn command_error_to_surface(host: &Host, error: CommandError) -> SurfaceResult {
    let mut details = error.details;
    if let Some(ref mut value) = details {
        redact_host_value(host, value);
    }
    SurfaceError {
        code: error.code,
        reason: error.reason,
        message: redact_host_text(host, &error.message),
        retryable: error.retryable,
        details,
    }
    .into()
}
