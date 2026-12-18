//! Host-core's side of `crate::bot::pool_brain` (goat2-host-bot): the refusals and permits of the
//! Pool's brain fence, the call deadline refusal (pure), and the fence checks.

use goat2_contracts::ThreadId;
use goat2_host_peer::rpc::PeerBrainFence;

use crate::core::Host;

// Pure, host-free: lives in goat2-host-ports (host-core-src-lines), kept at this path.
pub use goat2_host_ports::bot::brain_fence::{BrainPermit, BrainRefusal, PeerFenceRefusal};

/// Hook (right before the mutation of an MCP handler that waited since the router's check, with no
/// await between this and the write): refused once the brain deadline of the call this task runs
/// has passed (`goat2_host_ports::brain_deadline`); None when it has not or the call is not gated.
pub fn call_deadline_refusal() -> Option<crate::api::SurfaceResult> {
    goat2_host_ports::brain_deadline::call_brain_deadline_passed().then(deadline_refusal)
}

/// The refusal of a write that comes after its call's brain deadline.
pub fn deadline_refusal() -> crate::api::SurfaceResult {
    crate::api::SurfaceResult::err(
        crate::api::ErrorCode::FailedPrecondition,
        "brain_fenced",
        BrainRefusal::Expired.to_string(),
        false,
    )
}

pub fn output_permit(host: &Host, thread: &ThreadId) -> Result<Option<BrainPermit>, BrainRefusal> {
    host.bot_runtime().output_permit(host, thread)
}

pub fn dispatch_fence(
    host: &Host,
    thread: &ThreadId,
) -> Result<Option<PeerBrainFence>, BrainRefusal> {
    host.bot_runtime().dispatch_fence(host, thread)
}
