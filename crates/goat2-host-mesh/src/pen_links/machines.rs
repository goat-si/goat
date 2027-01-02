//! Machine interest, working state, child and enabled machines, sync and opening machines.

use super::*;

impl PenLinks {
    /// Observe the folded wanted Pen nodes (`Focus` / `Visible` / recently opened).
    pub fn watch_wanted(&self) -> watch::Receiver<BTreeMap<String, MachineInterest>> {
        self.wanted_tx.subscribe()
    }

    /// Observe the current folded interest level for a device id (defaults to `Summary`; a working machine,
    /// fleet scale F1, reads `Visible` while this host has an active observer).
    pub fn interest_level(&self, device_id: &str) -> MachineInterest {
        let (folded, has_interest) = {
            let interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            (interests.folded(), interests.has_any_interest())
        };
        match folded.get(device_id) {
            Some(level) => level.clone(),
            None if self.has_active_observer_with_interest_flag(has_interest)
                && self.device_working(device_id) =>
            {
                MachineInterest::Visible
            }
            None => MachineInterest::Summary,
        }
    }

    /// Whether a bound machine's last status showed running or waiting threads within [WORK_GRACE].
    pub(super) fn device_working(&self, device_id: &str) -> bool {
        let Some(node_id) = self.bindings.node_of(device_id) else {
            return false;
        };
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&node_id)
            .is_some_and(|m| self.member_working(m))
    }

    /// Whether work-driven links are on ([PenLinksConfig::max_work_links] > 0) and this member is working.
    pub(super) fn member_working(&self, m: &Member) -> bool {
        self.config.max_work_links > 0 && m.working()
    }

    /// Re-run reconcile when the set of working machines changed since the last one (a status started or stopped
    /// showing running or waiting threads, or a machine's [WORK_GRACE] ran out). Fleet scale F1.
    pub fn reconcile_working(self: &Arc<Self>) {
        let working: HashSet<String> = if self.has_active_observer() {
            let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
            held.iter()
                .filter(|(_, m)| self.member_working(m))
                .filter_map(|(node_id, _)| self.bindings.device_of(node_id))
                .collect()
        } else {
            HashSet::new()
        };
        let changed = *self.last_working.lock().unwrap_or_else(|p| p.into_inner()) != working;
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// Hold a machine's card link independently of any UI connection.
    pub fn hold_machine(self: &Arc<Self>, device_id: &str) {
        let changed = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .host_holds
            .insert(device_id.to_owned());
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// Release the host's hold; UI interests still apply.
    pub fn release_machine(self: &Arc<Self>, device_id: &str) {
        let changed = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .host_holds
            .remove(device_id);
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// A member bound just now (it joined this fleet, or this host meets it for the first time): read its status
    /// at once through the unlinked probe instead of up to one probe interval later, so the person watching the
    /// fleet sees it live as it joins (#5517). One status read, no card link; only while someone observes this host
    /// and Pen sees the member online, and not when a link (which reads its own status) is already there.
    pub(super) fn probe_new_member(&self, node_id: &str) {
        if !self.has_active_observer() {
            return;
        }
        let Some(device_id) = self.bindings.device_of(node_id) else {
            return;
        };
        let reachable = self
            .members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(node_id)
            .is_some_and(|m| m.info.online && !m.connected);
        if !reachable || self.links.has_link(&device_id) {
            return;
        }
        self.pending_rechecks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(node_id.to_owned(), device_id);
        self.probe_wake.notify_one();
    }

    /// Replace the machines that threads a person has open launched children on (the host computes
    /// them from its dispatch ledger and live thread subscriptions), newest launch first. They are
    /// wanted like a host hold, rank above idle holds for the `max_active_links` slots, and those
    /// that still miss out (also ones a UI shows) get up to `max_child_links` extra links in launch
    /// order, so a just-launched child's card shows while its parent is open. Repeats keep their first
    /// (newest) place.
    pub fn set_child_machines(self: &Arc<Self>, devices: Vec<String>) {
        let mut seen = HashSet::new();
        let devices: Vec<String> = devices
            .into_iter()
            .filter(|device| seen.insert(device.clone()))
            .collect();
        let changed = {
            let mut interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            if interests.child_machines == devices {
                false
            } else {
                interests.child_machines = devices;
                true
            }
        };
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// The machines last given to [Self::set_child_machines], newest launch first.
    pub fn child_machines(&self) -> Vec<String> {
        self.interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .child_machines
            .clone()
    }

    /// Resolve a Pen node to its persisted device binding, including offline peers.
    pub fn bound_device_for_node(&self, node_id: &str) -> Option<String> {
        self.bindings.device_of(node_id)
    }

    /// Resolve a bound device id to its persisted Pen node id, including offline peers.
    pub fn bound_node_for_device(&self, device_id: &str) -> Option<String> {
        self.bindings.node_of(device_id)
    }

    /// Strictly monotonic binding-table generation counter (increments on every saved binding edit).
    pub fn bindings_generation(&self) -> u64 {
        *self.bindings.watch_changes().borrow()
    }

    /// Pen Noise public key of a current mesh member, when known.
    pub fn member_noise_pub(&self, pen_node_id: &str) -> Option<String> {
        self.members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(pen_node_id)
            .map(|m| m.info.noise_pub.clone())
    }

    /// Whether this host's mesh has a binding for `device_id` (only a bound machine is ever linked).
    pub fn is_bound_device(&self, device_id: &str) -> bool {
        self.bindings.node_of(device_id).is_some()
    }

    /// An unreadable cache cannot establish that a binding is absent.
    pub fn bindings_readable(&self) -> bool {
        self.bindings.readable()
    }

    /// The persisted switch state, or None for an unknown device.
    pub fn machine_enabled(&self, device_id: &str) -> Option<bool> {
        self.bindings.machine_enabled(device_id)
    }

    /// Whether a bound device is hidden from this hub's fleet views (#4438): left out of `thread.list` with
    /// `allHosts`, `host.status`, placement and machine pickers. False for an unknown device.
    pub fn machine_hidden(&self, device_id: &str) -> bool {
        self.bindings.machine_hidden(device_id) == Some(true)
    }

    /// Whether the device bound to this Pen node is hidden (#4438). False for an unbound node.
    pub fn node_hidden(&self, pen_node_id: &str) -> bool {
        self.bindings
            .device_of(pen_node_id)
            .is_some_and(|device| self.machine_hidden(&device))
    }

    /// Every hidden bound device id, sorted (#4438).
    pub fn hidden_devices(&self) -> Vec<String> {
        let mut devices = self.bindings.hidden_devices();
        devices.sort();
        devices
    }

    /// Hide or show a bound machine on this hub (#4438). Persisted before it is published; the link, binding and
    /// cached cards stay, so unhiding shows the machine as it was.
    pub fn set_machine_hidden(
        self: &Arc<Self>,
        device_id: &str,
        hidden: bool,
    ) -> Result<(), MachineEnableError> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(MachineEnableError::NotFound);
        }
        if self.bindings.set_hidden(device_id, hidden)? {
            self.notify_change();
        }
        Ok(())
    }

    /// Persist the switch before publishing it and reconcile all links immediately.
    pub fn set_machine_enabled(
        self: &Arc<Self>,
        device_id: &str,
        enabled: bool,
    ) -> Result<(), MachineEnableError> {
        self.set_machine_enabled_checked(device_id, None, enabled)
    }

    /// Like [Self::set_machine_enabled], atomically verifying under `reconcile_lock` that
    /// `device_id` is still bound to `expected_pen_node_id` before changing anything.
    pub fn set_machine_enabled_for_node(
        self: &Arc<Self>,
        device_id: &str,
        expected_pen_node_id: &str,
        enabled: bool,
    ) -> Result<(), MachineEnableError> {
        self.set_machine_enabled_checked(device_id, Some(expected_pen_node_id), enabled)
    }

    fn set_machine_enabled_checked(
        self: &Arc<Self>,
        device_id: &str,
        expected_pen_node_id: Option<&str>,
        enabled: bool,
    ) -> Result<(), MachineEnableError> {
        {
            let _guard = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return Err(MachineEnableError::NotFound);
            }
            if let Some(expected) = expected_pen_node_id
                && self.bindings.node_of(device_id).as_deref() != Some(expected)
            {
                return Err(MachineEnableError::NotFound);
            }
            let (node, changed) = self.bindings.set_enabled(device_id, enabled)?;
            if !changed {
                return Ok(());
            }
            if enabled {
                self.pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(node.clone(), device_id.to_owned());
            }
            if !enabled {
                self.links.remove(device_id);
                self.close_mux_peer(&node);
                {
                    let mut members = self.members.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(m) = members.get_mut(&node) {
                        m.link_gen = self.next_gen();
                        m.link_status = None;
                        m.connected = false;
                        if let Some(task) = m.status_task.take() {
                            task.abort();
                        }
                    }
                }
                self.record_connection_disconnected(&node);
                self.restart_members(&[&node]);
            }
            self.reconcile_links_locked();
        }
        if enabled {
            self.probe_wake.notify_one();
        }
        self.notify_change();
        Ok(())
    }

    /// The device ids this host's mesh is bound to, sorted, at most `limit`.
    pub fn bound_devices(&self, limit: usize) -> Vec<String> {
        let mut devices = self.bindings.devices();
        devices.sort();
        devices.truncate(limit);
        devices
    }

    /// Follow the mesh's members: a new member gets its probe task, one that left loses its link and alert (its binding
    /// stays, see the module doc).
    pub fn sync(self: &Arc<Self>, members: &[SnapshotMember]) {
        let mut recheck_nodes: Vec<(String, String)> = Vec::new();
        {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let peer_count = {
                let mut unique = HashSet::with_capacity(members.len());
                for m in members {
                    if m.node_id != self.self_id {
                        unique.insert(m.node_id.as_str());
                    }
                }
                unique.len()
            };
            self.links.gate().resize(slots_for_mesh_size(peer_count));
            // `sync` is called only with a Pen member snapshot. A snapshot that lacks a member is not proof it left
            // for good: Pen may report a member late or briefly drop it (module docs: a binding outlives such gaps).
            // So a bound machine absent from the snapshot leaves this hub's memory but keeps its disk cache; the
            // disk is purged only for an explicit decision: a disabled binding, or a cached machine whose binding
            // is gone (forget_machine), which the hub holds detached. Test remotes are attached and never purged.
            let member_ids: HashSet<&str> = members.iter().map(|m| m.node_id.as_str()).collect();
            let (disabled, absent): (Vec<String>, Vec<String>) = {
                let held = self.bindings.lock();
                let disabled = held
                    .bindings
                    .iter()
                    .filter(|b| b.extra.get("enabled") == Some(&serde_json::Value::Bool(false)))
                    .map(|b| b.device_id.clone())
                    .collect();
                let absent = held
                    .bindings
                    .iter()
                    .filter(|b| !member_ids.contains(b.pen_node_id.as_str()))
                    .map(|b| b.device_id.clone())
                    .collect();
                (disabled, absent)
            };
            for device in &disabled {
                self.links.remove(device);
            }
            for device in absent.iter().filter(|d| !disabled.contains(d)) {
                self.links.remove_preserving_cache(device);
            }
            let unbound: Vec<String> = self
                .links
                .hub()
                .counters()
                .into_iter()
                .filter(|c| !c.attached && self.bindings.node_of(&c.node_id).is_none())
                .map(|c| c.node_id)
                .collect();
            for device in unbound {
                self.links.remove(&device);
            }
            let (gone, rotated, current_nodes) = {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                let now: HashMap<&str, &SnapshotMember> = members
                    .iter()
                    .filter(|m| m.node_id != self.self_id)
                    .map(|m| (m.node_id.as_str(), m))
                    .collect();
                let gone: Vec<String> = held
                    .keys()
                    .filter(|n| !now.contains_key(n.as_str()))
                    .cloned()
                    .collect();
                for node in &gone {
                    if let Some(m) = held.remove(node) {
                        m.task.abort();
                        if let Some(st) = m.status_task {
                            st.abort();
                        }
                    }
                    if let Some(device) = self.bindings.device_of(node) {
                        // left the snapshot: out of memory, disk kept (see above)
                        self.links.remove_preserving_cache(&device);
                    }
                    self.alerts.clear(node);
                    self.probe_waits().clear(node);
                    self.clear_no_direct_path_cache(node);
                }
                let mut rotated: Vec<String> = Vec::new();
                for (node, info) in now {
                    if let Some(existing) = held.get_mut(node) {
                        let was_online = existing.info.online;
                        let key_changed = existing.info.noise_pub != info.noise_pub;
                        existing.info = info.clone();
                        if !was_online && info.online {
                            self.probe_waits().clear(node);
                            self.clear_no_direct_path_cache(node);
                        }
                        if was_online && !info.online {
                            self.memory_backoff
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .seen_offline(node);
                            self.clear_no_direct_path_cache(node);
                        }
                        if key_changed {
                            existing.member_gen = self.next_gen();
                            existing.link_gen = self.next_gen();
                            existing.link_status = None;
                            existing.connected = false;
                            existing.host_unreachable = false;
                            existing.rpc_failures = 0;
                            existing.reachability_seq = self.next_gen();
                            existing.task.abort();
                            existing.task = tokio::spawn(member(
                                Arc::downgrade(self),
                                info.clone(),
                                existing.member_gen,
                                peer_count,
                            ));
                            if let Some(device) = self.bindings.device_of(node) {
                                self.links.remove(&device);
                            }
                            self.clear_no_direct_path_cache(node);
                            rotated.push(node.to_owned());
                        } else if !was_online
                            && info.online
                            && existing.host_unreachable
                            && let Some(device) = self.bindings.device_of(node)
                            && !self.links.has_link(&device)
                        {
                            recheck_nodes.push((node.to_owned(), device));
                        }
                    } else {
                        let seq = self.next_activity_seq();
                        let member_gen = self.next_gen();
                        let link_gen = self.next_gen();
                        let task = tokio::spawn(member(
                            Arc::downgrade(self),
                            info.clone(),
                            member_gen,
                            peer_count,
                        ));
                        held.insert(
                            node.to_owned(),
                            Member {
                                info: info.clone(),
                                task,
                                connected: false,
                                member_gen,
                                link_gen,
                                link_status: None,
                                conn_gen: 0,
                                last_hello: None,
                                last_seen_at: None,
                                last_status: None,
                                last_status_at: None,
                                last_status_hash: None,
                                quiet_polls: 0,
                                version_mismatch: false,
                                host_unreachable: false,
                                rpc_failures: 0,
                                reachability_seq: self.next_gen(),
                                status_task: None,
                                last_activity_at: std::time::Instant::now(),
                                last_activity_seq: seq,
                                last_busy_at: None,
                            },
                        );
                    }
                }
                let current_nodes: HashMap<String, u64> = held
                    .iter()
                    .map(|(k, m)| (k.clone(), m.member_gen))
                    .collect();
                (gone, rotated, current_nodes)
            };
            let mut dropped_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
            {
                let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                if !pool.stopped {
                    pool.active_members = current_nodes;
                }
                for node in gone.iter().chain(rotated.iter()) {
                    let gen_entry = pool.peer_gen.entry(node.clone()).or_insert(0);
                    *gen_entry = gen_entry.wrapping_add(1);
                    if pool
                        .dial_locks
                        .get(node)
                        .is_some_and(|l| Arc::strong_count(l) == 1)
                    {
                        pool.dial_locks.remove(node);
                    }
                    pool.legacy_no_mux.remove(node);
                    if let Some(conn) = pool.conns.remove(node) {
                        dropped_conns.push(conn);
                    }
                }
            }
            drop(dropped_conns);
            for node in gone.iter().chain(rotated.iter()) {
                self.record_connection_disconnected(node);
            }
            self.reconcile_links_locked();
        }
        self.notify_change();
        // When a previously unreachable unlinked peer returns online in Pen (e.g. after reboot),
        // queue a coalesced recheck through `unlinked_probe_loop` (capped at 4 concurrent probes,
        // deduplicated per node across rapid flaps); if GOAT has not finished starting yet,
        // periodic sweeps continue retrying automatically.
        if !recheck_nodes.is_empty() && self.has_active_observer() {
            {
                let mut pending = self
                    .pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                for (nid, did) in recheck_nodes {
                    pending.insert(nid, did);
                }
            }
            self.probe_wake.notify_one();
        }
    }

    /// `open_machine`: authorize `device_id`, record it in `conn_id`'s recently opened list, connect or
    /// reuse its authenticated Pen 2 peer link, and wait (bounded) for it to transition to connected. Once
    /// connected it reads the peer's host status when none is cached, and fails with
    /// [MachineOpError::StatusUnavailable] when that read fails.
    pub async fn open_machine(
        self: &Arc<Self>,
        conn_id: u64,
        conn_alive: Option<&Arc<AtomicBool>>,
        device_id: &str,
    ) -> Result<(), MachineOpError> {
        let (pen_node_id, _info) = self
            .resolve_authorized_member(device_id)
            .ok_or(MachineOpError::NotFound)?;
        let member_gen = self
            .members
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&pen_node_id)
            .map(|m| m.member_gen);
        let obs_seq = self.next_gen();
        {
            let mut interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            if conn_alive.is_some_and(|alive| !alive.load(Ordering::SeqCst)) {
                return Ok(());
            }
            interests.record_open(conn_id, device_id);
        }
        self.touch_member_activity(&pen_node_id);
        // Subscribe to state changes BEFORE reconciling so we never miss a fast connect transition.
        let mut state_rx = self.state_tx.subscribe();
        state_rx.borrow_and_update();
        let already_linked = self.reconcile_links_preserving_existing(device_id);
        self.notify_change();

        // Already connected -> reuse the authenticated link immediately; fetch status if missing.
        if self.is_member_connected(&pen_node_id) {
            if self.cached_status(&pen_node_id).is_none() {
                return self
                    .read_status_after_connect(&pen_node_id, device_id)
                    .await;
            }
            return Ok(());
        }

        // If a link task ALREADY existed before this open_machine call and is backing off (not connected),
        // wake it immediately without tearing down its feed or losing its card cursor.
        if already_linked && !self.links.is_connected(device_id) {
            self.links.nudge(device_id);
        }

        let deadline = tokio::time::Instant::now() + OPEN_MACHINE_TIMEOUT;
        loop {
            if conn_alive.is_some_and(|alive| !alive.load(Ordering::SeqCst)) {
                return Ok(());
            }
            if self.is_member_connected(&pen_node_id) {
                let read = self
                    .read_status_after_connect(&pen_node_id, device_id)
                    .await;
                self.notify_change();
                return read;
            }
            if self.alerts.claimed(&pen_node_id).is_some() {
                return Err(MachineOpError::IdentityMismatch);
            }
            if self.is_version_mismatch(&pen_node_id) {
                return Err(MachineOpError::VersionMismatch);
            }
            if self.machine_enabled(device_id) != Some(true) || !self.has_member(&pen_node_id) {
                return Err(MachineOpError::NotFound);
            }
            match tokio::time::timeout_at(deadline, state_rx.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) | Err(_) => {
                    if let Some(mgen) = member_gen {
                        self.on_rpc_unreachable(&pen_node_id, device_id, mgen, obs_seq);
                    }
                    return Err(MachineOpError::Unreachable);
                }
            }
        }
    }

    /// Read the host status of a peer whose link is up, so the caller of `open_machine` has a sample to show. A
    /// failed read is reported unless an earlier status is cached (the machine still has something to show);
    /// identity and version refusals keep their own errors.
    async fn read_status_after_connect(
        self: &Arc<Self>,
        pen_node_id: &str,
        device_id: &str,
    ) -> Result<(), MachineOpError> {
        match self
            .fetch_host_status_for_member(pen_node_id, device_id)
            .await
        {
            Ok(_) => Ok(()),
            Err(PeerStatusError::IdentityMismatch) => Err(MachineOpError::IdentityMismatch),
            Err(PeerStatusError::VersionMismatch) => Err(MachineOpError::VersionMismatch),
            Err(_) if self.cached_status(pen_node_id).is_some() => Ok(()),
            Err(_) => Err(MachineOpError::StatusUnavailable),
        }
    }

    /// Retry the current backoff or schedule one bounded probe without admitting a card link.
    pub fn retry_machine(self: &Arc<Self>, device: &str) -> Result<(), MachineOpError> {
        let _guard = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (node, _) = self
            .resolve_authorized_member(device)
            .ok_or(MachineOpError::NotFound)?;
        if self.alerts.claimed(&node).is_some() {
            return Err(MachineOpError::IdentityMismatch);
        }
        if self.is_version_mismatch(&node) {
            return Err(MachineOpError::VersionMismatch);
        }
        if self.links.has_link(device) {
            self.links.request_retry(device);
        } else {
            let active = self
                .active_rechecks
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !active.contains_key(&node) {
                self.pending_rechecks
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(node, device.to_owned());
                self.probe_wake.notify_one();
            }
        }
        Ok(())
    }

    /// `set_machine_interest`: validate `level` and `device_id`, fold interest across UI connections,
    /// and subscribe or unsubscribe the Pen 2 link + status monitor cleanly.
    pub fn set_machine_interest(
        self: &Arc<Self>,
        conn_id: u64,
        conn_alive: Option<&Arc<AtomicBool>>,
        device_id: &str,
        level: MachineInterest,
    ) -> Result<(), MachineOpError> {
        if matches!(level, MachineInterest::Unknown(_)) {
            return Err(MachineOpError::InvalidInterest);
        }
        let (pen_node_id, _info) = self
            .resolve_authorized_member(device_id)
            .ok_or(MachineOpError::NotFound)?;
        {
            let mut interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            if conn_alive.is_some_and(|alive| !alive.load(Ordering::SeqCst)) {
                return Ok(());
            }
            interests.set_interest(conn_id, device_id, level.clone());
        }
        if matches!(level, MachineInterest::Focus) {
            self.focus_tx
                .send_modify(|tick| *tick = tick.wrapping_add(1));
        }
        if matches!(level, MachineInterest::Focus | MachineInterest::Visible) {
            self.touch_member_activity(&pen_node_id);
        }
        let already_linked = self.reconcile_links_preserving_existing(device_id);
        // If elevated and a link ALREADY existed but is backing off, wake it immediately without detaching.
        if already_linked
            && matches!(level, MachineInterest::Focus | MachineInterest::Visible)
            && !self.is_member_connected(&pen_node_id)
        {
            self.links.nudge(device_id);
        }
        self.notify_change();
        Ok(())
    }

    /// Release all machine interests and open pins held by a UI connection that closed.
    pub fn disconnect_ui(self: &Arc<Self>, conn_id: u64) {
        let changed = self
            .interests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .disconnect(conn_id);
        if changed {
            self.reconcile_links();
            self.notify_change();
        }
    }

    /// Resolve only an exact bound device ID belonging to a current, identity-verified member.
    pub fn resolve_bound_device(&self, device_id: &str) -> Option<String> {
        let node_id = self.bindings.node_of(device_id)?;
        if !self.has_member(&node_id) || self.alerts.claimed(&node_id).is_some() {
            return None;
        }
        Some(node_id)
    }

    /// Resolve a user/MCP `host` target (bound device id, bound Pen node id, or unique bound member name)
    /// to `(pen_node_id, device_id)`. Never resolves unbound or non-member machines.
    pub fn resolve_host_target(&self, query: &str) -> Result<(String, String), PeerStatusError> {
        self.resolve_host_target_named(query)
            .map(|(node_id, device_id, _)| (node_id, device_id))
    }

    /// Like [Self::resolve_host_target], also returning the peer's configured Pen member name (alias).
    pub fn resolve_host_target_named(
        &self,
        query: &str,
    ) -> Result<(String, String, String), PeerStatusError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(PeerStatusError::NotFound);
        }
        // 1. Exact match by bound device id.
        if let Some(node_id) = self.bindings.node_of(q)
            && self.has_member(&node_id)
        {
            let name = self.member_name(&node_id).unwrap_or_default();
            return Ok((node_id, q.to_owned(), name));
        }
        // 2. Exact match by Pen node id (must be both a current member and bound).
        if self.has_member(q)
            && let Some(device_id) = self.bindings.device_of(q)
        {
            let name = self.member_name(q).unwrap_or_default();
            return Ok((q.to_owned(), device_id, name));
        }
        // 3. Unique case-insensitive match by member name among bound current members.
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let mut matches: Vec<(String, String, String)> = Vec::new();
        for (node_id, m) in held.iter() {
            if m.info.name.eq_ignore_ascii_case(q)
                && let Some(device_id) = self.bindings.device_of(node_id)
            {
                matches.push((node_id.clone(), device_id, m.info.name.clone()));
            }
        }
        drop(held);
        match matches.len() {
            0 => Err(PeerStatusError::NotFound),
            1 => match matches.pop() {
                Some(machine) => Ok(machine),
                None => Err(PeerStatusError::NotFound),
            },
            _ => Err(PeerStatusError::Ambiguous),
        }
    }

    /// List all currently authorized bound remote machines as `(pen_node_id, device_id, name)`.
    pub fn bound_members(&self) -> Vec<(String, String, String)> {
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        for (node_id, m) in held.iter() {
            if let Some(device_id) = self.bindings.device_of(node_id) {
                out.push((node_id.clone(), device_id, m.info.name.clone()));
            }
        }
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    /// Whether `device_id` is bound to a member of this machine's Pen view (one of [Self::bound_members]).
    pub fn has_bound_member(&self, device_id: &str) -> bool {
        self.bound_members()
            .iter()
            .any(|(_, device, _)| device == device_id)
    }

    /// The name of a member of this machine's Pen view that has a bound device.
    pub fn name_of_node(&self, node_id: &str) -> Option<String> {
        let mut members = self.bound_members().into_iter();
        members
            .find(|(node, _, _)| node == node_id)
            .map(|(_, _, name)| name)
    }

    /// The name and the live path of a device bound to a member of this machine's Pen view.
    pub fn name_and_path(
        &self,
        device_id: &str,
    ) -> Option<(String, Option<goat2_contracts::MachinePath>)> {
        let mut members = self.bound_members().into_iter();
        let (node, _, name) = members.find(|(_, device, _)| device == device_id)?;
        Some((name, self.active_path_for_node(&node)))
    }

    /// For a device bound to a member of this machine's Pen view: whether its active link runs through a relay (None
    /// when it is not a bound member).
    pub fn bound_member_relayed(&self, device_id: &str) -> Option<bool> {
        let node = self
            .bound_members()
            .into_iter()
            .find(|(_, device, _)| device == device_id)
            .map(|(node, _, _)| node)?;
        Some(self.active_path_for_node(&node) == Some(goat2_contracts::MachinePath::Relay))
    }

    /// Return the last cached [PeerHostStatus] for a bound device id, if any.
    pub fn cached_host_status(&self, device_id: &str) -> Option<PeerHostStatus> {
        let pen_node_id = self.bindings.node_of(device_id)?;
        self.cached_status(&pen_node_id)
    }

    /// Fetch live [PeerHostStatus] over Pen 2 for `query` (device id, Pen node id, or unique member name).
    pub async fn fetch_host_status(
        self: &Arc<Self>,
        query: &str,
    ) -> Result<(String, PeerHostStatus), PeerStatusError> {
        let (pen_node_id, device_id) = self.resolve_host_target(query)?;
        let status = self
            .fetch_host_status_for_member(&pen_node_id, &device_id)
            .await?;
        Ok((device_id, status))
    }
}
