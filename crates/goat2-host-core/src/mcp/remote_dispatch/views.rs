//! Open thread views, remote views and the launched-child machines that keep card links alive.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 6); items keep their `remote_dispatch::` paths.

use super::*;

/// One open view of a thread ([RemoteDispatchService::view_thread]); dropping it closes the view.
pub struct ThreadViewGuard {
    svc: std::sync::Weak<RemoteDispatchService>,
    host: std::sync::Weak<crate::core::Inner>,
    thread_id: ThreadId,
}

impl Drop for ThreadViewGuard {
    fn drop(&mut self) {
        let Some(svc) = self.svc.upgrade() else {
            return;
        };
        let last = {
            let mut state = svc.state.lock().unwrap_or_else(|p| p.into_inner());
            match state.viewed_threads.get_mut(&self.thread_id) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    false
                }
                Some(_) => {
                    state.viewed_threads.remove(&self.thread_id);
                    true
                }
                None => false,
            }
        };
        if last && let Some(inner) = self.host.upgrade() {
            svc.refresh_child_machines(&Host { inner });
        }
    }
}

/// One open view of a thread on another machine ([RemoteDispatchService::open_remote_view]);
/// dropping it closes the view.
pub struct RemoteViewHandle {
    svc: std::sync::Weak<RemoteDispatchService>,
    host: std::sync::Weak<crate::core::Inner>,
    id: u64,
}

/// Record that remote view `id` saw a launch onto `machine` at `at_micros`, and refresh the mesh
/// when that changed its machines. A machine this host's mesh has no binding for is ignored (it
/// could never be linked, and must not take one of the view's places).
pub(super) fn note_remote_launch(
    svc: &RemoteDispatchService,
    host: &Host,
    id: u64,
    machine: &MachineRef,
    at_micros: i64,
) {
    let links = host
        .inner
        .pen_links
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if !links.is_some_and(|links| links.is_bound_device(&machine.node_id)) {
        return;
    }
    let changed = {
        let mut state = svc.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(view) = state.remote_views.get_mut(&id) else {
            return;
        };
        match view.get(&machine.node_id).copied() {
            Some(at) if at >= at_micros => false,
            Some(_) => {
                view.insert(machine.node_id.clone(), at_micros);
                true
            }
            None if view.len() < MAX_CHILD_MACHINES => {
                view.insert(machine.node_id.clone(), at_micros);
                true
            }
            None => {
                // Full: a newer launch replaces the view's oldest machine.
                let oldest = view
                    .iter()
                    .min_by_key(|(device, at)| (**at, (*device).clone()))
                    .map(|(device, at)| (device.clone(), *at));
                match oldest {
                    Some((device, at)) if at < at_micros => {
                        view.remove(&device);
                        view.insert(machine.node_id.clone(), at_micros);
                        true
                    }
                    _ => false,
                }
            }
        }
    };
    if changed {
        svc.refresh_child_machines(host);
    }
}

pub(super) fn rfc3339_micros(at: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(at).map_or(0, |t| t.timestamp_micros())
}

impl crate::api::RemoteThreadView for RemoteViewHandle {
    fn launched_on(&self, machine: &MachineRef, at: &str) {
        let (Some(svc), Some(inner)) = (self.svc.upgrade(), self.host.upgrade()) else {
            return;
        };
        note_remote_launch(&svc, &Host { inner }, self.id, machine, rfc3339_micros(at));
    }
}

impl Drop for RemoteViewHandle {
    fn drop(&mut self) {
        let Some(svc) = self.svc.upgrade() else {
            return;
        };
        let had_machines = svc
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remote_views
            .remove(&self.id)
            .is_some_and(|view| !view.is_empty());
        if had_machines && let Some(inner) = self.host.upgrade() {
            svc.refresh_child_machines(&Host { inner });
        }
    }
}

impl RemoteDispatchService {
    /// Count one more open view of `thread_id` (a live thread subscription); the returned guard
    /// counts it down when dropped. While a thread is open, every machine it launched children on
    /// keeps a card link past the mesh's base cap ([PenLinks::set_child_machines]), so the children's
    /// cards show (P0 remote dispatch visible).
    pub fn view_thread(self: &Arc<Self>, host: &Host, thread_id: &ThreadId) -> ThreadViewGuard {
        let first = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let count = state.viewed_threads.entry(thread_id.clone()).or_insert(0);
            *count += 1;
            *count == 1
        };
        if first {
            self.refresh_child_machines(host);
        }
        ThreadViewGuard {
            svc: Arc::downgrade(self),
            host: Arc::downgrade(&host.inner),
            thread_id: thread_id.clone(),
        }
    }

    /// Machines (device ids) that open threads launched children on, from the dispatch ledger and
    /// this host's Pen bindings, newest launch first and at most [MAX_CHILD_MACHINES]: an open
    /// coordinator keeps every machine it ever launched onto wanted, but the mesh links them in this
    /// order, so a child launched just now is never starved by its parent's old ones.
    pub(super) fn child_machines(&self, links: &PenLinks) -> Vec<String> {
        // (launch time, Pen node of a ledger launch | device id named by a viewed remote thread).
        enum Target {
            Node(String),
            Device(String),
        }
        let mut launches: Vec<(i64, Target)> = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let ledger = state
                .persisted
                .dispatched
                .values()
                .filter(|entry| state.viewed_threads.contains_key(&entry.origin_thread_id))
                .map(|entry| {
                    let at = chrono::DateTime::parse_from_rfc3339(&entry.created_at)
                        .map_or(0, |t| t.timestamp_micros());
                    let target = match &entry.remote_device_id {
                        Some(device) => Target::Device(device.clone()),
                        None => Target::Node(entry.remote_peer_node_id.clone()),
                    };
                    (at, target)
                });
            let remote = state.remote_views.values().flat_map(|view| {
                view.iter()
                    .map(|(device, at)| (*at, Target::Device(device.clone())))
            });
            ledger.chain(remote).collect()
        };
        launches.sort_by_key(|launch| std::cmp::Reverse(launch.0));
        let mut seen_nodes = HashSet::new();
        let mut devices = Vec::new();
        for (_, target) in launches {
            if devices.len() == MAX_CHILD_MACHINES {
                break;
            }
            let device = match target {
                // Only a machine this host's mesh is bound to can be linked or take a place.
                Target::Device(device) => links.is_bound_device(&device).then_some(device),
                Target::Node(node) => seen_nodes
                    .insert(node.clone())
                    .then(|| links.bound_device_for_node(&node))
                    .flatten(),
            };
            if let Some(device) = device
                && !devices.contains(&device)
            {
                devices.push(device);
            }
        }
        devices
    }

    /// Open a view of a thread on another machine ([crate::api::WsHost::open_remote_thread_view]).
    pub fn open_remote_view(self: &Arc<Self>, host: &Host) -> RemoteViewHandle {
        let id = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.next_remote_view += 1;
            let id = state.next_remote_view;
            state.remote_views.insert(id, HashMap::new());
            id
        };
        RemoteViewHandle {
            svc: Arc::downgrade(self),
            host: Arc::downgrade(&host.inner),
            id,
        }
    }

    /// The machines `thread_id` (a thread of this host) launched children on that are among
    /// `devices` (the asking viewer's bound machines), newest first, at most [MAX_CHILD_MACHINES], as
    /// `{machine, at}` ([crate::api::WsHost::thread_child_machines]). Each is the launch's verified
    /// device id (or, for older records, its Pen node's binding) and machine name, with the launch
    /// time as written. Filtering by the viewer's machines first means machines it cannot link never
    /// take a place.
    pub fn thread_child_machines(
        &self,
        host: &Host,
        thread_id: &ThreadId,
        devices: &[String],
    ) -> Vec<Value> {
        let wanted: HashSet<&str> = devices.iter().map(String::as_str).collect();
        let mut launches: Vec<(i64, Option<String>, String, String, String)> = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .persisted
                .dispatched
                .values()
                .filter(|entry| &entry.origin_thread_id == thread_id)
                .map(|entry| {
                    (
                        rfc3339_micros(&entry.created_at),
                        entry.remote_device_id.clone(),
                        entry.remote_peer_node_id.clone(),
                        entry.remote_peer_name.clone(),
                        entry.created_at.clone(),
                    )
                })
                .collect()
        };
        launches.sort_by_key(|launch| std::cmp::Reverse(launch.0));
        let links = host
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (_, device, node, name, at) in launches {
            if out.len() == MAX_CHILD_MACHINES {
                break;
            }
            let Some(device) = device.or_else(|| {
                links
                    .as_ref()
                    .and_then(|links| links.bound_device_for_node(&node))
            }) else {
                continue;
            };
            let Ok(machine) =
                serde_json::from_value::<MachineRef>(json!({"nodeId": device, "name": name}))
            else {
                continue;
            };
            if wanted.contains(machine.node_id.as_str()) && seen.insert(machine.node_id.clone()) {
                out.push(json!({"machine": machine, "at": at}));
            }
        }
        out
    }

    /// Compute and hand the launched-child machines to `links` as one step ([Self::child_refresh]).
    pub(super) fn publish_child_machines(&self, links: &Arc<PenLinks>) {
        let _serial = self.child_refresh.lock().unwrap_or_else(|p| p.into_inner());
        links.set_child_machines(self.child_machines(links));
    }

    /// Hand the current launched-child machines of open threads to the mesh.
    pub fn refresh_child_machines(&self, host: &Host) {
        let links = host
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(links) = links {
            self.publish_child_machines(&links);
        }
    }

    pub(super) fn record_card_hold(&self, host: &Host, device: &str) {
        let links = host
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state
            .persisted
            .remote_card_holds
            .insert(device.to_owned(), chrono::Utc::now().timestamp());
        self.persist_locked(&state.persisted);
        if let Some(links) = links {
            links.hold_machine(device);
        }
    }

    pub(super) fn record_card_hold_for_node(&self, host: &Host, node: &str) {
        let links = host
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(device) = links.and_then(|links| links.bound_device_for_node(node)) {
            self.record_card_hold(host, &device);
        }
    }

    /// Restore holds and migrate recent dispatched records once their Pen bindings are known.
    /// Expiry is based solely on the last launch, even if a remote thread remains active.
    pub fn reconcile_card_holds(&self, links: &Arc<PenLinks>) {
        let now = chrono::Utc::now().timestamp();
        let cutoff = now.saturating_sub(REMOTE_CARD_HOLD_SECS);
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let previous = state.persisted.remote_card_holds.clone();
        let migrated: Vec<_> = state
            .persisted
            .dispatched
            .values()
            .filter_map(|entry| {
                let timestamp = chrono::DateTime::parse_from_rfc3339(&entry.created_at)
                    .ok()?
                    .timestamp();
                if timestamp < cutoff {
                    return None;
                }
                links
                    .bound_device_for_node(&entry.remote_peer_node_id)
                    .map(|device| (device, timestamp))
            })
            .collect();
        for (device, timestamp) in migrated {
            let last = state
                .persisted
                .remote_card_holds
                .entry(device)
                .or_insert(timestamp);
            *last = (*last).max(timestamp);
        }
        state
            .persisted
            .remote_card_holds
            .retain(|_, last| *last >= cutoff);
        if state.persisted.remote_card_holds != previous {
            self.persist_locked(&state.persisted);
        }
        for device in previous.keys() {
            if !state.persisted.remote_card_holds.contains_key(device) {
                links.release_machine(device);
            }
        }
        for device in state.persisted.remote_card_holds.keys() {
            links.hold_machine(device);
        }
        drop(state);
        // Bindings can arrive after a launch: recompute the launched-child machines of open threads.
        self.publish_child_machines(links);
    }
}
