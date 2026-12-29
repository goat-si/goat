//! What Settings > Agent approvals needs from the host (goat2-host-mcp-dispatch mcp/control_plane/person.rs), for the
//! routes in goat2-host-ws agent_approvals_http.

use async_trait::async_trait;
use goat2_contracts::ControlApprovalsSnapshot;

use crate::api::SurfaceError;

/// The person's side of control runs. Every call is the person's own: the routes let nobody else in.
#[async_trait]
pub trait AgentApprovals: Send + Sync {
    async fn control_approvals(&self) -> Result<ControlApprovalsSnapshot, SurfaceError>;

    /// Ends a lease now. A plan that runs under it stops before its next batch of steps.
    async fn revoke_control_lease(&self, lease_id: String) -> Result<(), SurfaceError>;

    /// Takes back what one run changed and nobody changed since.
    async fn undo_control_run(&self, receipt_id: String) -> Result<(), SurfaceError>;
}
