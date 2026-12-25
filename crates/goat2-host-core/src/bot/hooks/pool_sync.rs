//! Host-core's side of `crate::bot::pool_sync` (goat2-host-bot): the refusals of a pushed replica and
//! of a push, and the receiver remote dispatch calls.

use goat2_contracts::pool_replica::{PoolReplica, PoolReplicaAck};
pub use goat2_host_ports::bot::pool_sync::{Mark, PushError, ReplicaRefusal};

use crate::core::Host;

pub async fn receive(
    host: &Host,
    peer: &str,
    replica: PoolReplica,
) -> Result<PoolReplicaAck, ReplicaRefusal> {
    host.bot_runtime()
        .receive_replica(host, peer, replica)
        .await
}

/// Pushes `replica` to one Pen member (`mcp::remote_dispatch`'s `pool_replica_push` call), for the
/// bot services' replication.
pub async fn push_replica(
    host: &Host,
    device_id: &str,
    replica: &PoolReplica,
    wait: std::time::Duration,
) -> Result<PoolReplicaAck, PushError> {
    crate::mcp::remote_dispatch::pool_replica_push_rpc(host, device_id, replica, wait).await
}
