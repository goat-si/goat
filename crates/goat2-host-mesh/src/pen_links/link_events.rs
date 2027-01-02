//! Link callbacks: connected, disconnected, path, unreachable, identity and version refusals.

use super::*;

impl PenLinks {
    pub(super) fn on_link_connected(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        link_gen: u64,
        hello: PeerHello,
    ) -> Option<u64> {
        self.on_link_connected_on_path(pen_node_id, device_id, link_gen, hello, None)
    }

    /// [PenLinks::on_link_connected] for a session whose path is already known (a committed direct candidate): the
    /// connection and its path are recorded in one critical section, so no relay-lost retire or path reader sees the
    /// new connection with the old connection's path or none.
    pub(super) fn on_link_connected_on_path(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
        link_gen: u64,
        hello: PeerHello,
        path: Option<&PenPath>,
    ) -> Option<u64> {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let seq = self.next_activity_seq();
        let conn_gen = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return None;
            }
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            let m = held.get_mut(pen_node_id)?;
            if m.link_gen != link_gen
                || self.bindings.node_of(device_id).as_deref() != Some(pen_node_id)
                || self.machine_enabled(device_id) != Some(true)
            {
                return None;
            }
            let conn_gen = self.next_gen();
            m.conn_gen = conn_gen;
            m.connected = true;
            m.version_mismatch = false;
            m.host_unreachable = false;
            m.rpc_failures = 0;
            m.reachability_seq = self.next_gen();
            m.last_hello = Some(hello);
            m.last_seen_at = Some(now);
            m.last_activity_at = std::time::Instant::now();
            m.last_activity_seq = seq;
            drop(held);
            // A new session: its path is unknown until its pipe's path line is read (on_link_path), unless the
            // caller already read it.
            // Cleared first either way, so a new connection that is direct starts a new hint epoch.
            self.record_connection_disconnected(pen_node_id);
            if let Some(path) = path {
                if matches!(path, PenPath::Direct(_)) {
                    self.clear_no_direct_path_cache(pen_node_id);
                }
                self.record_link_path(pen_node_id, path);
            }
            conn_gen
        };
        self.notify_change();
        if let Some(hook) = self
            .on_peer_connected
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            hook(device_id.to_owned());
        }
        // Trigger a fresh status fetch on every connect/reconnect so FleetSnapshot updates live.
        // Hold only Weak<PenLinks> so a pending fetch never extends PenLinks past stop().
        let weak = Arc::downgrade(self);
        let nid = pen_node_id.to_owned();
        let did = device_id.to_owned();
        tokio::spawn(async move {
            if let Some(this) = weak.upgrade() {
                let _ = this
                    .fetch_host_status_for_member_inner(&nid, &did, false)
                    .await;
            }
        });
        Some(conn_gen)
    }

    pub(super) fn on_link_disconnected(&self, pen_node_id: &str, link_gen: u64, conn_gen: u64) {
        let changed = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let matched = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.link_gen == link_gen
                    && m.conn_gen == conn_gen
                    && m.connected
                {
                    m.connected = false;
                    m.host_unreachable = true;
                    m.reachability_seq = self.next_gen();
                    true
                } else {
                    false
                }
            };
            if matched {
                self.record_connection_disconnected(pen_node_id);
            }
            matched
        };
        if changed {
            if let Some(device_id) = self.bindings.device_of(pen_node_id) {
                self.links.hub().clear_unlinked_inbox(&device_id);
            }
            self.notify_change();
        }
    }

    /// The card link `(link_gen, conn_gen)` of `pen_node_id` learned the path its session won: recorded and published
    /// while that connection is the current one; a late line from an older connection changes nothing.
    pub(super) fn on_link_path(
        &self,
        pen_node_id: &str,
        link_gen: u64,
        conn_gen: u64,
        path: &PenPath,
    ) {
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let current = self
                .members
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(pen_node_id)
                .is_some_and(|m| m.link_gen == link_gen && m.conn_gen == conn_gen && m.connected);
            if !current {
                return;
            }
            self.record_link_path(pen_node_id, path);
        }
        self.notify_change();
    }

    pub(super) fn on_card_unreachable(&self, pen_node_id: &str, device_id: &str, link_gen: u64) {
        let changed = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(pen_node_id)
                && m.link_gen == link_gen
                && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                && !m.connected
            {
                m.reachability_seq = self.next_gen();
                if !m.host_unreachable {
                    m.host_unreachable = true;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.links.hub().clear_unlinked_inbox(device_id);
            self.notify_change();
        }
    }

    /// A planned replay (refill/opened) kept `m.connected == true` across the old connection's
    /// drop to avoid an Online -> Offline flash; if the replacement dial fails or times out,
    /// settle the connection cleanly to disconnected/unreachable.
    pub(super) fn on_replacing_open_failed(
        &self,
        pen_node_id: &str,
        device_id: &str,
        link_gen: u64,
    ) {
        let (changed, became_unreachable) = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let (changed, was_connected, became_unreachable) = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.link_gen == link_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    let was_connected = std::mem::replace(&mut m.connected, false);
                    m.reachability_seq = self.next_gen();
                    let became_unreachable = !std::mem::replace(&mut m.host_unreachable, true);
                    (
                        was_connected || became_unreachable,
                        was_connected,
                        became_unreachable,
                    )
                } else {
                    (false, false, false)
                }
            };
            if was_connected {
                self.record_connection_disconnected(pen_node_id);
            }
            (changed, became_unreachable)
        };
        if became_unreachable {
            self.links.hub().clear_unlinked_inbox(device_id);
        }
        if changed {
            self.notify_change();
        }
    }

    pub(super) fn on_rpc_unreachable(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        obs_seq: u64,
    ) {
        let changed = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !self.is_valid_rpc_incarnation_locked(pen_node_id, device_id, member_gen) {
                return;
            }
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = held.get_mut(pen_node_id)
                && !m.connected
                && obs_seq > m.reachability_seq
            {
                m.reachability_seq = obs_seq;
                m.rpc_failures = m.rpc_failures.saturating_add(1);
                if m.rpc_failures >= UNREACHABLE_AFTER_FAILURES && !m.host_unreachable {
                    m.host_unreachable = true;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.links.hub().clear_unlinked_inbox(device_id);
            self.notify_change();
        }
    }

    pub(super) fn on_card_identity_refused(
        &self,
        pen_node_id: &str,
        device_id: &str,
        link_gen: u64,
    ) {
        let applied = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let valid = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.link_gen == link_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    m.connected = false;
                    true
                } else {
                    false
                }
            };
            if !valid {
                return;
            }
            tracing::warn!(target: "goat2_host_mesh::pen_links",
                node = %pen_node_id,
                device = %device_id,
                "mesh hello refused: the node named another device id"
            );
            self.alerts.raise(
                pen_node_id,
                device_id,
                Refusal::NodeChanged {
                    before: device_id.to_owned(),
                },
                None,
            );
            self.close_mux_peer(pen_node_id);
            self.record_connection_disconnected(pen_node_id);
            true
        };
        if applied {
            self.notify_change();
        }
    }

    pub(super) fn on_card_version_mismatch(
        &self,
        pen_node_id: &str,
        device_id: &str,
        link_gen: u64,
    ) {
        let applied = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let valid = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.link_gen == link_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    m.connected = false;
                    m.version_mismatch = true;
                    true
                } else {
                    false
                }
            };
            if !valid {
                return;
            }
            tracing::warn!(target: "goat2_host_mesh::pen_links",
                node = %pen_node_id,
                device = %device_id,
                "mesh hello refused: protocol version mismatch"
            );
            self.record_connection_disconnected(pen_node_id);
            true
        };
        if applied {
            self.notify_change();
        }
    }

    pub(super) fn on_rpc_identity_refused(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
        msg: &str,
    ) {
        let applied = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let valid = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.member_gen == member_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    m.connected = false;
                    true
                } else {
                    false
                }
            };
            if !valid {
                return;
            }
            tracing::warn!(target: "goat2_host_mesh::pen_links", node = %pen_node_id, device = %device_id, "{msg}");
            self.alerts.raise(
                pen_node_id,
                device_id,
                Refusal::NodeChanged {
                    before: device_id.to_owned(),
                },
                None,
            );
            self.close_mux_peer(pen_node_id);
            self.record_connection_disconnected(pen_node_id);
            true
        };
        if applied {
            self.notify_change();
        }
    }

    pub(super) fn on_rpc_version_mismatch(
        &self,
        pen_node_id: &str,
        device_id: &str,
        member_gen: u64,
    ) {
        let applied = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let valid = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = held.get_mut(pen_node_id)
                    && m.member_gen == member_gen
                    && self.bindings.node_of(device_id).as_deref() == Some(pen_node_id)
                {
                    m.connected = false;
                    m.version_mismatch = true;
                    true
                } else {
                    false
                }
            };
            if !valid {
                return;
            }
            self.record_connection_disconnected(pen_node_id);
            true
        };
        if applied {
            self.notify_change();
        }
    }

    pub(super) fn resolve_authorized_member(
        &self,
        device_id: &str,
    ) -> Option<(String, SnapshotMember)> {
        if self.machine_enabled(device_id) != Some(true) {
            return None;
        }
        let node_id = self.bindings.node_of(device_id)?;
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let info = held.get(&node_id)?.info.clone();
        Some((node_id, info))
    }

    pub(super) fn has_member(&self, pen_node_id: &str) -> bool {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(pen_node_id)
    }

    /// Whether `pen_node_id`'s card link is connected now (its path may still be unknown).
    pub fn is_member_connected(&self, pen_node_id: &str) -> bool {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .is_some_and(|m| m.connected)
    }

    pub(super) fn is_version_mismatch(&self, pen_node_id: &str) -> bool {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .is_some_and(|m| m.version_mismatch)
    }

    pub(super) fn cached_status(&self, pen_node_id: &str) -> Option<PeerHostStatus> {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .and_then(|m| m.last_status.clone())
    }

    pub(super) fn notify_change(&self) {
        self.state_tx.send_modify(|n| *n = n.wrapping_add(1));
        if let Some(hook) = &self.on_change {
            hook();
        }
    }
}
