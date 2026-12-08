//! Member restarts, stop and peer resolution.

use super::*;

impl PenLinks {
    /// Restart only these members' tasks (the nodes a forget or trust changed); other linked members keep their link.
    /// Caller must hold `self.reconcile_lock`.
    pub(super) fn restart_members(self: &Arc<Self>, nodes: &[&str]) {
        let mut updated: Vec<(String, u64)> = Vec::new();
        {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            for (node_id, m) in held.iter_mut().filter(|(n, _)| nodes.contains(&n.as_str())) {
                m.member_gen = self.next_gen();
                m.task.abort();
                m.task = tokio::spawn(member(
                    Arc::downgrade(self),
                    m.info.clone(),
                    m.member_gen,
                    nodes.len(),
                ));
                updated.push((node_id.clone(), m.member_gen));
            }
        }
        if !updated.is_empty() {
            let mut dropped_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
            {
                let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                for (node_id, member_gen) in updated {
                    if !pool.stopped {
                        pool.active_members.insert(node_id.clone(), member_gen);
                    }
                    let gen_entry = pool.peer_gen.entry(node_id.clone()).or_insert(0);
                    *gen_entry = gen_entry.wrapping_add(1);
                    pool.legacy_no_mux.remove(&node_id);
                    if let Some(conn) = pool.conns.remove(&node_id) {
                        dropped_conns.push(conn);
                    }
                }
            }
            drop(dropped_conns);
        }
    }

    /// Explicitly stop every background probe/status task, close all pooled mux streams, and detach
    /// all remote links held by this Pen session (called on session end in `pen_service::ClearOnDrop`
    /// and on [Drop]).
    pub fn stop(&self) {
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            self.stopped.store(true, Ordering::SeqCst);
            if let Some(task) = self
                .relay_sample_task
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                task.abort();
            }
            *self
                .relay_day_bytes
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = None;
            if let Some(reaper) = self
                .reaper_task
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                reaper.abort();
            }
            if let Some(probe) = self
                .unlinked_probe_task
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                probe.abort();
            }
            self.pending_rechecks
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
            self.close_all_mux();
            let drained: Vec<(String, Member)> = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                held.drain().collect()
            };
            for (node, m) in drained {
                m.task.abort();
                if let Some(st) = m.status_task {
                    st.abort();
                }
                if let Some(device) = self.bindings.device_of(&node) {
                    // Ending a Pen session is not a membership removal; keep its disk cache for restart.
                    self.links.remove_preserving_cache(&device);
                }
                self.alerts.clear(&node);
                self.record_connection_disconnected(&node);
            }
            self.wanted_tx.send_if_modified(|cur| {
                let changed = !cur.is_empty();
                cur.clear();
                changed
            });
        }
        self.notify_change();
    }

    /// The member list's name for a Pen node (the holder of an identity alert).
    pub(super) fn member_name(&self, node: &str) -> Option<String> {
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        held.get(node).map(|m| m.info.name.clone())
    }

    pub fn alerts(&self) -> Vec<FleetAlert> {
        self.alerts.list()
    }

    /// Membership and trust for inbound authorization, independent of the outbound switch.
    pub fn is_authorized_bound_peer(&self, node_id: &str) -> bool {
        self.has_member(node_id)
            && self.bindings.device_of(node_id).is_some()
            && self.alerts.claimed(node_id).is_none()
    }

    /// Resolve a remote peer by Pen `node_id`, bound `device_id`, or member `name` for Pen 2 RPC.
    ///
    /// Refuses any Pen node with an active identity alert or without an established TOFU device
    /// binding, so RPC dispatch never bypasses device-identity verification.
    pub fn resolve_peer(self: &Arc<Self>, host: &str) -> Option<ResolvedPenPeer> {
        let needle = host.trim();
        if needle.is_empty() {
            return None;
        }
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let matched = held
            .get(needle)
            .or_else(|| {
                self.bindings
                    .node_of(needle)
                    .and_then(|node_id| held.get(&node_id))
            })
            .or_else(|| {
                let mut exact = held.values().filter(|m| m.info.name == needle);
                let first = exact.next()?;
                if exact.next().is_none() {
                    Some(first)
                } else {
                    None
                }
            })
            .or_else(|| {
                let mut ci = held
                    .values()
                    .filter(|m| m.info.name.eq_ignore_ascii_case(needle));
                let first = ci.next()?;
                if ci.next().is_none() {
                    Some(first)
                } else {
                    None
                }
            })?;
        // Never dial an identity-refused or unbound Pen node (P1-4).
        if self.alerts.claimed(&matched.info.node_id).is_some() {
            return None;
        }
        let device = self.bindings.device_of(&matched.info.node_id)?;
        if self.machine_enabled(&device) != Some(true) {
            return None;
        }
        Some(ResolvedPenPeer {
            transport: Arc::new(EnabledPeerTransport {
                links: Arc::downgrade(self),
                inner: self.transport.clone(),
                device: device.clone(),
                node: matched.info.node_id.clone(),
                member_gen: matched.member_gen,
            }),
            target: ServiceTarget {
                node_id: matched.info.node_id.clone(),
                noise_pub: matched.info.noise_pub.clone(),
            },
            expect_device: Some(device),
            peer_name: if matched.info.name.is_empty() {
                matched.info.node_id.clone()
            } else {
                matched.info.name.clone()
            },
        })
    }
}
