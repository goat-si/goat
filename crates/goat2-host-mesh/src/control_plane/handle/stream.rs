//! Bind incoming Raft streams to the authorized caller and active control record.
use std::future::Future;
use std::sync::{Arc, Mutex};

use goat2_control::{NodeId, RaftRequest, RaftResponse};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{oneshot, watch};

use super::{ControlPlaneHandle, ControlPlaneState};

impl ControlPlaneHandle {
    pub fn resolve_caller_node_id(&self, pen_node_id: &str) -> Option<NodeId> {
        let (self_node_id, self_machine_id, bootstrap_leader) = {
            let rt = self.runtime.read().unwrap_or_else(|p| p.into_inner());
            if rt.state != ControlPlaneState::Active {
                return None;
            }
            (
                rt.node.as_ref().map(|n| n.id())?,
                rt.cluster.as_ref().map(|c| c.machine.clone()),
                rt.bootstrap_leader.clone(),
            )
        };
        let bindings = self
            .bindings
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let resolved =
            self.peers
                .resolve_sender_node_id(pen_node_id, bindings.as_deref(), |machine_id| {
                    // Never allow a peer whose TOFU binding claims this host's own device id to
                    // resolve to this host's Raft node id (review P2-1).
                    if self_machine_id.as_deref() == Some(machine_id) {
                        return None;
                    }
                    self.membership_by_machine
                        .read()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(machine_id)
                        .copied()
                })?;
        if self.is_auto() {
            let machine = if let Some(b) = &bindings {
                let device = b.device_of(pen_node_id)?;
                if self
                    .dialer
                    .policy
                    .get()
                    .is_some_and(|check| check(&device).is_none())
                    || b.node_of(&device).as_deref() != Some(pen_node_id)
                    || !self.peers.live_member(pen_node_id)
                {
                    return None;
                }
                device
            } else {
                // Explicit in-process test transports have no Pen snapshot.
                self.peers.machine_id_for(resolved)?
            };
            let members = self
                .membership_by_machine
                .read()
                .unwrap_or_else(|p| p.into_inner());
            let pending = members.len() == 1
                && members.values().next() == Some(&self_node_id)
                && self.voter_node_ids().is_empty()
                && bootstrap_leader.is_some_and(|leader| {
                    leader.node_id == resolved
                        && leader.machine_id == machine
                        && leader.pen_node_id == pen_node_id
                });
            if self_machine_id.as_ref() == Some(&machine)
                || (!pending && members.get(&machine) != Some(&resolved))
            {
                return None;
            }
        }
        if resolved == self_node_id {
            return None;
        }
        Some(resolved)
    }

    /// Serves one verified incoming `goat2-raft` stream until EOF, sender spoofing, peer
    /// revocation, or control-plane shutdown.
    pub async fn serve_verified_stream<S, R>(
        self: &Arc<Self>,
        caller_pen_node_id: String,
        mut stream: S,
        revoked: R,
    ) where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        R: Future<Output = ()> + Send,
    {
        let bound = self
            .bindings
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|b| b.device_of(&caller_pen_node_id));
        if self.dialer.policy.get().is_some() && bound.is_none() {
            return;
        }
        let Ok(mut invalidated) = self.dialer.route_watch(bound.as_deref()) else {
            return;
        };
        let Some(node) = self.node() else {
            tracing::warn!(
                caller_pen_node_id = %caller_pen_node_id,
                state = ?self.state(),
                "refusing incoming raft stream: control plane not active"
            );
            drop(stream);
            return;
        };

        let expected_node_id = match self.resolve_caller_node_id(&caller_pen_node_id) {
            Some(id) => id,
            None => {
                self.refresh_membership(&node).await;
                match self.resolve_caller_node_id(&caller_pen_node_id) {
                    Some(id) => id,
                    None => {
                        tracing::warn!(
                            caller_pen_node_id = %caller_pen_node_id,
                            "refusing incoming raft stream: caller Pen node id did not resolve to a remote Raft node id"
                        );
                        drop(stream);
                        return;
                    }
                }
            }
        };
        if expected_node_id == node.id() {
            tracing::warn!(
                caller_pen_node_id = %caller_pen_node_id,
                self_node_id = node.id(),
                "refusing incoming raft stream: resolved sender matches local Raft node id"
            );
            drop(stream);
            return;
        }

        let mut shutdown_rx = self.shutdown_tx.subscribe();
        if *shutdown_rx.borrow() {
            drop(stream);
            return;
        }

        let auto = node.lineage().is_auto();
        tokio::pin!(revoked);
        let routes = invalidated.invalidated();
        tokio::pin!(routes);
        if auto {
            tokio::select! {
                biased;
                _ = &mut revoked => return,
                _ = &mut routes => return,
                result = crate::control_plane::transport::bind_auto(&mut stream, node.lineage(), node.id(), expected_node_id, false) => {
                    if result.is_err() { return; }
                }
            }
        }
        // Whoever reaches us is there to be reached (avoid racing ahead of the async Pen snapshot).
        self.peers.mark_member_online(&caller_pen_node_id);
        node.peer_returned(expected_node_id);
        let (mismatch_tx, mismatch_rx) = oneshot::channel::<()>();
        let mismatch_tx = Arc::new(Mutex::new(Some(mismatch_tx)));
        let (ended_tx, ended_rx) = watch::channel(false);

        let caller_for_log = caller_pen_node_id;
        let node_for_handler = node.clone();
        let weak = Arc::downgrade(self);
        let handler = move |req: RaftRequest| {
            let weak = weak.clone();
            let node = node_for_handler.clone();
            let mismatch_tx = mismatch_tx.clone();
            let caller = caller_for_log.clone();
            let mut ended_rx = ended_rx.clone();
            async move {
                let claimed = req.sender();
                if claimed != expected_node_id
                    || (auto
                        && (req.lineage != *node.lineage()
                            || !weak.upgrade().is_some_and(|cp| {
                                cp.resolve_caller_node_id(&caller) == Some(expected_node_id)
                                    && cp.guard_node(&node).is_some()
                            })))
                {
                    tracing::warn!(
                        caller_pen_node_id = %caller,
                        expected_node_id,
                        claimed_node_id = claimed,
                        "dropping raft stream: sender or control record mismatch"
                    );
                    if let Some(tx) = mismatch_tx.lock().unwrap_or_else(|p| p.into_inner()).take() {
                        let _ = tx.send(());
                    }
                    // Block until `select!` cancels `serve_line` and drops the stream so no
                    // response frame can ever be written, then exit cleanly without leaking a task.
                    let _ = ended_rx.wait_for(|v| *v).await;
                    RaftResponse::OtherLineage {
                        current: node.lineage().clone(),
                    }
                } else {
                    tokio::select! {
                        biased;
                        _ = ended_rx.wait_for(|v| *v) => RaftResponse::OtherLineage {current:node.lineage().clone()},
                        response = node.handle(req) => response,
                    }
                }
            }
        };

        let wait_shutdown = async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
        };

        {
            let serve = goat2_control::wire::serve_line(stream, handler);
            tokio::select! {
                biased;
                _ = wait_shutdown => {}
                _ = &mut revoked => {}
                _ = &mut routes, if auto => {}
                _ = mismatch_rx => {}
                () = serve => {}
            }
        }
        let _ = ended_tx.send(true);
    }
}
