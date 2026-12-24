//! Naming an older peer's refusal of a field it does not know.

use super::PeerRpcError;
use goat2_contracts::{CommandError, MachineRef};
use goat2_host_api::ErrorCode;

/// `remote_outdated` when `machine` refused the frame itself, which an older GOAT 2 does for a field
/// it does not know. `feature` completes "Update GOAT 2 on X to ...".
pub fn outdated_if_bad_frame(
    error: &PeerRpcError,
    machine: &MachineRef,
    feature: &str,
) -> Option<CommandError> {
    if error.code != ErrorCode::InvalidRequest || error.reason != "bad_frame" {
        return None;
    }
    let label = match machine.name.trim() {
        "" => machine.node_id.as_str(),
        name => name,
    };
    Some(CommandError {
        code: ErrorCode::FailedPrecondition,
        reason: "remote_outdated".into(),
        message: format!("Update GOAT 2 on {label} to {feature}"),
        retryable: false,
        details: None,
    })
}
