//! Member restarts, stop, Pen Hub identity, and peer resolution.

use super::*;

/// How this host relates to the Pen mesh founder (Pen Hub) for single-leader dreaming and sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PenHubState {
    /// This machine is the Pen mesh founder (Pen Hub).
    LocalHub,
    /// Another active mesh member is the Pen Hub and has an established TOFU device binding.
    RemoteHubBound {
        pen_node_id: String,
        device_id: String,
    },
    /// Another active mesh member is the Pen Hub, but its TOFU device binding has not completed
    /// (or is blocked by an identity alert): fail closed to prevent split-brain dreaming.
    RemoteHubPendingBinding { pen_node_id: String },
    /// Founder is unknown (e.g. `mesh.json` absent) or no longer an active mesh member (revoked).
    Unknown,
}

impl PenLinks {
    /// Cancel grants made against a prior device binding.
    pub fn watch_bindings(&self) -> watch::Receiver<u64> {
        self.bindings.watch_changes()
    }

    /// Snapshot identity used to pin automatic enrollment.
    pub fn local_pen_node_id(&self) -> &str {
        &self.self_id
    }

    /// Records the verified Pen mesh founder `node_id` (Pen Hub) loaded from `<pen_dir>/mesh.json`.
    pub fn set_founder_node_id(&self, founder_node_id: Option<String>) {
        let normalized = founder_node_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        *self
            .founder_node_id
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = normalized;
    }

    /// Returns the verified Pen mesh founder `node_id`, if known.
    pub fn founder_node_id(&self) -> Option<String> {
        self.founder_node_id
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub(super) fn probe_waits(&self) -> std::sync::MutexGuard<'_, super::probe_wait::ProbeWaits> {
        self.probe_waits.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Records that the Pen node opened a stream to this host's GOAT service: GOAT runs there, so the next reachability
    /// sweep probes it even when it answered no probe before.
    pub fn note_inbound_stream(&self, pen_node_id: &str) {
        self.probe_waits().clear(pen_node_id);
    }

    /// Registers a lightweight hook invoked whenever a bound peer link connects (receives `device_id`).
    pub fn set_on_peer_connected(&self, hook: Option<PeerConnectedCallback>) {
        *self
            .on_peer_connected
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = hook;
    }

    /// Resolves this host's relationship to the Pen mesh founder (Pen Hub) using the live
    /// snapshot member set, TOFU device bindings, and identity alerts.
    pub fn pen_hub_state(&self) -> PenHubState {
        let Some(founder) = self.founder_node_id() else {
            return PenHubState::Unknown;
        };
        if founder == self.self_id {
            return PenHubState::LocalHub;
        }
        if !self.has_member(&founder) {
            return PenHubState::Unknown;
        }
        if self.alerts.claimed(&founder).is_none()
            && let Some(device_id) = self.bindings.device_of(&founder)
            && !device_id.trim().is_empty()
        {
            return PenHubState::RemoteHubBound {
                pen_node_id: founder,
                device_id,
            };
        }
        PenHubState::RemoteHubPendingBinding {
            pen_node_id: founder,
        }
    }

    /// Returns the bound `device_id` of the remote Pen Hub, if this host is a non-hub member
    /// whose founder is active and bound.
    pub fn remote_pen_hub_device_id(&self) -> Option<String> {
        match self.pen_hub_state() {
            PenHubState::RemoteHubBound { device_id, .. } => Some(device_id),
            _ => None,
        }
    }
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
            self.clear_all_no_direct_path_cache();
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
            transport: Arc::new(super::enabled_transport::EnabledPeerTransport {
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
