//! Link reconciliation, idle eviction and attaching links.

use super::*;

impl PenLinks {
    /// Reconcile active [RemoteLinks] and status monitors against the folded UI interest table,
    /// enforcing R5 LRU `max_active_links` capacity eviction.
    pub(super) fn reconcile_links(self: &Arc<Self>) {
        let _reconcile = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.reconcile_links_locked();
    }

    /// Reconciles links under `reconcile_lock` and reports whether `device_id` already had an
    /// active link prior to this reconcile and still has one afterward (eliminating TOCTOU on
    /// `already_linked` before `nudge()`).
    pub(super) fn reconcile_links_preserving_existing(self: &Arc<Self>, device_id: &str) -> bool {
        let _reconcile = self
            .reconcile_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let existed = self.links.has_link(device_id);
        self.reconcile_links_locked();
        existed && self.links.has_link(device_id)
    }

    /// Caller must hold `self.reconcile_lock`.
    pub(super) fn reconcile_links_locked(self: &Arc<Self>) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let (mut folded_by_device, mut priorities, child_ranks, has_interest) = {
            let interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
            (
                interests.folded(),
                interests.priorities(),
                interests.child_ranks(),
                interests.has_any_interest(),
            )
        };
        let observer_active = self.has_active_observer_with_interest_flag(has_interest);
        let mut wanted_by_node: BTreeMap<String, MachineInterest> = BTreeMap::new();
        let mut to_attach: Vec<(String, SnapshotMember, u64)> = Vec::new();
        let mut to_detach: Vec<String> = Vec::new();
        let mut disconnected_nodes: Vec<String> = Vec::new();
        let mut capacity_evicted: Vec<(String, bool)> = Vec::new();
        {
            let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());

            // Working machines (a status with running or waiting threads within WORK_GRACE) are wanted like a host
            // hold while this host has an active UI/phone subscriber or explicit interest/hold (fleet scale F1 +
            // P0-2 Client-Gated Star: headless workers with zero observers open zero background links).
            let working: HashSet<String> = if observer_active {
                held.iter()
                    .filter(|(_, m)| self.member_working(m))
                    .filter_map(|(node_id, _)| self.bindings.device_of(node_id))
                    .collect()
            } else {
                HashSet::new()
            };
            for device in &working {
                folded_by_device
                    .entry(device.clone())
                    .or_insert(MachineInterest::Visible);
                let priority = priorities.entry(device.clone()).or_insert(PRIORITY_WORK);
                *priority = (*priority).max(PRIORITY_WORK);
            }
            *self.last_working.lock().unwrap_or_else(|p| p.into_inner()) = working.clone();

            // Collect all bound wanted candidates (`Focus` or `Visible`) and enforce `max_active_links`
            // by priority (`Focus`, UI-visible, launched-child machines of open threads, host holds
            // only); launched-child machines among themselves by launch order (newest first), all
            // others by most recent activity (tie-break by `device_id`). Launched-child machines that
            // miss those slots, whatever else wants them, take up to `max_child_links` extra ones in
            // launch order. Working machines that still miss out take up to `max_work_links` extra ones, in the
            // same order.
            struct Candidate {
                node_id: String,
                device_id: String,
                priority: u8,
                child_rank: Option<usize>,
                working: bool,
                at: std::time::Instant,
                seq: u64,
            }
            let mut candidates: Vec<Candidate> = Vec::new();
            for (node_id, m) in held.iter() {
                let Some(device_id) = self.bindings.device_of(node_id) else {
                    continue;
                };
                if self.machine_enabled(&device_id) != Some(true) {
                    continue;
                }
                if let Some(level) = folded_by_device.get(&device_id)
                    && matches!(level, MachineInterest::Focus | MachineInterest::Visible)
                {
                    let priority = priorities
                        .get(&device_id)
                        .copied()
                        .unwrap_or(interest_rank(level));
                    candidates.push(Candidate {
                        node_id: node_id.clone(),
                        child_rank: child_ranks.get(&device_id).copied(),
                        working: working.contains(&device_id),
                        device_id,
                        priority,
                        at: m.last_activity_at,
                        seq: m.last_activity_seq,
                    });
                }
            }
            candidates.sort_by(|a, b| {
                b.priority
                    .cmp(&a.priority)
                    .then_with(|| {
                        if a.priority == PRIORITY_CHILD {
                            a.child_rank.cmp(&b.child_rank)
                        } else {
                            std::cmp::Ordering::Equal
                        }
                    })
                    .then_with(|| b.at.cmp(&a.at))
                    .then_with(|| b.seq.cmp(&a.seq))
                    .then_with(|| a.device_id.cmp(&b.device_id))
            });
            let base = self.config.max_active_links;
            let mut admitted: HashSet<String> = HashSet::new();
            let mut missed_children: Vec<(usize, String, bool)> = Vec::new();
            let mut missed_work: Vec<String> = Vec::new();
            for (index, candidate) in candidates.into_iter().enumerate() {
                if index < base {
                    admitted.insert(candidate.node_id);
                } else if let Some(rank) = candidate.child_rank {
                    missed_children.push((rank, candidate.node_id, candidate.working));
                } else if candidate.working {
                    missed_work.push(candidate.node_id);
                }
            }
            missed_children.sort();
            for (index, (_, node_id, working)) in missed_children.into_iter().enumerate() {
                if index < self.config.max_child_links {
                    admitted.insert(node_id);
                } else if working {
                    missed_work.push(node_id);
                }
            }
            admitted.extend(missed_work.into_iter().take(self.config.max_work_links));

            for (node_id, m) in held.iter_mut() {
                let Some(device_id) = self.bindings.device_of(node_id) else {
                    if let Some(st) = m.status_task.take() {
                        st.abort();
                    }
                    continue;
                };
                let level_opt = folded_by_device.get(&device_id);
                let is_wanted = level_opt.is_some_and(|l| {
                    matches!(l, MachineInterest::Focus | MachineInterest::Visible)
                });
                if is_wanted && admitted.contains(node_id) {
                    if let Some(level) = level_opt {
                        wanted_by_node.insert(node_id.clone(), level.clone());
                    }
                    if !self.links.has_link(&device_id) {
                        m.link_gen = self.next_gen();
                        m.link_status = None;
                        to_attach.push((device_id.clone(), m.info.clone(), m.link_gen));
                    }
                    if m.status_task.is_none() {
                        let links = Arc::downgrade(self);
                        let nid = node_id.clone();
                        let did = device_id.clone();
                        m.status_task = Some(tokio::spawn(status_monitor(links, nid, did)));
                    }
                } else {
                    let had_status_task = m.status_task.is_some();
                    if let Some(st) = m.status_task.take() {
                        st.abort();
                    }
                    let had_link = self.links.has_link(&device_id);
                    if had_link {
                        m.link_gen = self.next_gen();
                        m.link_status = None;
                        to_detach.push(device_id);
                    }
                    if m.connected {
                        m.connected = false;
                        disconnected_nodes.push(node_id.clone());
                    }
                    if is_wanted {
                        capacity_evicted.push((node_id.clone(), had_link || had_status_task));
                    }
                }
            }
        }
        for node_id in disconnected_nodes {
            self.record_connection_disconnected(&node_id);
        }
        self.wanted_tx.send_if_modified(|cur| {
            let changed = *cur != wanted_by_node;
            *cur = wanted_by_node;
            changed
        });
        for device_id in to_detach {
            // Detached, not Left: the machine keeps its cards and cursor for the next attach (P0-B)
            self.links.detach(&device_id);
        }
        let mut evicted_count = 0u64;
        for (node_id, had_link_or_task) in capacity_evicted {
            let closed_mux = self.close_mux_peer(&node_id);
            if had_link_or_task || closed_mux {
                evicted_count += 1;
            }
        }
        if evicted_count > 0 {
            self.lru_evictions
                .fetch_add(evicted_count, Ordering::Relaxed);
        }
        for (device_id, info, link_gen) in to_attach {
            self.attach_link(&device_id, &info, link_gen);
        }
    }

    /// Evict idle pooled multiplexed streams (non-`Focus` streams unused for at least
    /// `config.idle_evict_after`) and detach any stale links no live client currently wants.
    ///
    /// Never mutates client-held `InterestState` and never stops wanted-but-offline links from
    /// continuing to back off and reconnect when the peer returns.
    pub fn evict_idle_links(&self) -> usize {
        let count = {
            let _reconcile = self
                .reconcile_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if self.stopped.load(Ordering::SeqCst) {
                return 0;
            }
            let (folded_by_device, has_interest) = {
                let interests = self.interests.lock().unwrap_or_else(|p| p.into_inner());
                (interests.folded(), interests.has_any_interest())
            };
            let observer_active = self.has_active_observer_with_interest_flag(has_interest);
            let wanted_devices: HashSet<String> = folded_by_device
                .iter()
                .filter(|(_, level)| {
                    matches!(level, MachineInterest::Focus | MachineInterest::Visible)
                })
                .map(|(device_id, _)| device_id.clone())
                .collect();
            let focus_nodes: HashSet<String> = folded_by_device
                .iter()
                .filter(|(_, level)| matches!(level, MachineInterest::Focus))
                .filter_map(|(device_id, _)| self.bindings.node_of(device_id))
                .collect();

            // Only detach card links that NO live client currently wants.
            let mut detached_links: Vec<(String, String)> = Vec::new();
            let mut disconnected_nodes: Vec<String> = Vec::new();
            {
                let mut held = self.members.lock().unwrap_or_else(|p| p.into_inner());
                for (node_id, m) in held.iter_mut() {
                    let Some(device_id) = self.bindings.device_of(node_id) else {
                        continue;
                    };
                    if wanted_devices.contains(&device_id)
                        || (observer_active && self.member_working(m))
                    {
                        continue;
                    }
                    if m.last_activity_at.elapsed() < self.config.idle_evict_after {
                        continue;
                    }
                    let had_active = self.links.has_link(&device_id) || m.status_task.is_some();
                    if had_active {
                        m.link_gen = self.next_gen();
                        m.link_status = None;
                        if let Some(st) = m.status_task.take() {
                            st.abort();
                        }
                        if m.connected {
                            m.connected = false;
                            disconnected_nodes.push(node_id.clone());
                        }
                        detached_links.push((node_id.clone(), device_id));
                    }
                }
            }
            for node_id in disconnected_nodes {
                self.record_connection_disconnected(&node_id);
            }

            let detached_link_nodes: HashSet<String> =
                detached_links.iter().map(|(n, _)| n.clone()).collect();
            let mut evicted_mux_nodes: Vec<String> = Vec::new();
            let mut dropped_conns: Vec<Arc<MuxPeerConn>> = Vec::new();
            {
                let mut pool = self.mux_pool.lock().unwrap_or_else(|p| p.into_inner());
                pool.conns.retain(|_, c| !c.is_closed());
                let candidates: Vec<String> = pool
                    .conns
                    .iter()
                    .filter(|(node_id, conn)| {
                        detached_link_nodes.contains(*node_id)
                            || (!focus_nodes.contains(*node_id)
                                && conn.in_flight_count() == 0
                                && conn.last_used().0.elapsed() >= self.config.idle_evict_after)
                    })
                    .map(|(node_id, _)| node_id.clone())
                    .collect();
                for node_id in candidates {
                    if let Some(conn) = pool.conns.remove(&node_id) {
                        dropped_conns.push(conn);
                        evicted_mux_nodes.push(node_id);
                    }
                }
            }
            drop(dropped_conns);

            if !detached_links.is_empty() {
                for (_, device_id) in &detached_links {
                    self.links.detach(device_id);
                }
                self.wanted_tx.send_if_modified(|cur| {
                    let before = cur.len();
                    cur.retain(|node_id, _| !detached_link_nodes.contains(node_id));
                    cur.len() != before
                });
            }

            let mut all_evicted = detached_link_nodes;
            all_evicted.extend(evicted_mux_nodes);
            let count = all_evicted.len();
            if count > 0 {
                self.lru_evictions
                    .fetch_add(count as u64, Ordering::Relaxed);
            }
            count
        };
        if count > 0 {
            self.notify_change();
        }
        count
    }

    pub(super) fn attach_link(
        self: &Arc<Self>,
        device_id: &str,
        info: &SnapshotMember,
        link_gen: u64,
    ) {
        let Some(machine) = goat2_fleet::machine_ref(device_id, &info.name) else {
            return;
        };
        let target = ServiceTarget {
            node_id: info.node_id.clone(),
            noise_pub: info.noise_pub.clone(),
        };
        let source = PenCardSource {
            transport: self.transport.clone(),
            target,
            device: device_id.to_owned(),
            link_gen,
            pen_links: Arc::downgrade(self),
            text_only: Arc::default(),
        };
        let rank = self.dial_rank_for_node(&info.node_id);
        if let Err(err) = self.links.add(machine, source, rank) {
            match err {
                AttachError::Attached => tracing::warn!(target: "goat2_host_mesh::pen_links",
                    node = %info.node_id,
                    device = %device_id,
                    "remote card link refused: device id already has an active link"
                ),
                AttachError::Full => tracing::warn!(target: "goat2_host_mesh::pen_links",
                    node = %info.node_id,
                    device = %device_id,
                    cap = self.links.hub().machine_cap(),
                    "remote card link refused: host reached its remote machine link cap"
                ),
            }
        }
        // A new link gives the idle reaper something to age out: arm its timer (Perf-R7).
        self.work_wake.notify_one();
    }

    /// Whether the idle reaper has anything to time (Perf-R7): a card link or status task to age out,
    /// a pooled mux stream, or a working machine whose [WORK_GRACE] can run out. With none it waits
    /// for a wake and takes no timer at all.
    pub(super) fn reaper_has_work(&self) -> bool {
        if !self
            .mux_pool
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .conns
            .is_empty()
        {
            return true;
        }
        let held = self.members.lock().unwrap_or_else(|p| p.into_inner());
        held.iter().any(|(node_id, m)| {
            m.status_task.is_some()
                || m.working()
                || self
                    .bindings
                    .device_of(node_id)
                    .is_some_and(|device| self.links.has_link(&device))
        })
    }
}
