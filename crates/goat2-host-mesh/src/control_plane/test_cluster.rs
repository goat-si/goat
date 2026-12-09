//! In-process cluster plumbing shared by the control-plane tests: a router of running handles
//! and a dialer that opens a duplex stream straight into the target's verified-stream server.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, RwLock};

use goat2_control::{ControlTimings, NodeId};

use crate::control_plane::{BoxedRaftStream, ControlPlaneHandle, RaftDialFuture, RaftDialer};

/// Direct-path timings shrunk so elections settle within a second.
pub(super) fn fast_timings() -> ControlTimings {
    ControlTimings {
        heartbeat_ms: 80,
        election_min_ms: 200,
        election_max_ms: 350,
    }
}

#[derive(Default)]
pub(super) struct InProcClusterRouter {
    nodes: RwLock<BTreeMap<NodeId, Arc<ControlPlaneHandle>>>,
}

impl InProcClusterRouter {
    pub(super) fn register(&self, id: NodeId, handle: Arc<ControlPlaneHandle>) {
        self.nodes
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, handle);
    }

    pub(super) fn unregister(&self, id: NodeId) {
        self.nodes
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&id);
    }
}

pub(super) struct InProcDialer {
    pub(super) caller_pen_node_id: String,
    pub(super) router: Arc<InProcClusterRouter>,
}

impl RaftDialer for InProcDialer {
    fn dial(&self, target: NodeId, _addr: &str) -> RaftDialFuture {
        let target_cp = self
            .router
            .nodes
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(&target)
            .cloned();
        let caller_pen_node_id = self.caller_pen_node_id.clone();
        Box::pin(async move {
            let Some(target_cp) = target_cp else {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    format!("node {target} unreachable"),
                ));
            };
            let (client_half, server_half) = tokio::io::duplex(256 * 1024);
            let prefixed = goat2_control::wire::Prefixed::new(Vec::new(), server_half);
            tokio::spawn(async move {
                target_cp
                    .serve_verified_stream(caller_pen_node_id, prefixed, std::future::pending())
                    .await;
            });
            Ok(Box::pin(client_half) as BoxedRaftStream)
        })
    }
}
