//! Machine bindings, identity alerts and the link decision for a member.

use super::*;

/// Why a hello was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The device id is bound to another Pen node.
    DeviceHeld { holder: String },
    /// This Pen node presented another device id before.
    NodeChanged { before: String },
    /// The table holds 1000 bindings; no binding is ever evicted.
    Full,
    /// The new binding could not be written to the cache file, so it was not made (a binding that would not survive
    /// a restart would hand the device id to whichever node says it first next time). Logged, never alerted; the
    /// node is tried again later.
    NotSaved,
    /// The hello's device id or the node id do not make a valid binding. Logged, never alerted.
    Invalid,
}

/// Where the table is kept.
pub(super) enum Store {
    /// Tests: memory only, every write succeeds.
    Memory,
    File(PathBuf),
    /// The file exists but could not be read or moved aside: no new binding is made until the host restarts with a
    /// readable file (it is never overwritten).
    Broken,
}

/// The binding table, kept in the mesh cache file (unknown fields kept on rewrite).
pub struct Bindings {
    store: Store,
    cache: Mutex<MeshCache>,
    /// Device ids forgotten from a machine row: only their former node may bind them until the instant (memory only).
    held: Mutex<HashMap<String, (String, std::time::Instant)>>,
    /// Bumped after every saved change to the table (Perf-R7: the host's card-hold reconcile waits on it).
    changes: watch::Sender<u64>,
}

impl Bindings {
    pub fn readable(&self) -> bool {
        !matches!(self.store, Store::Broken)
    }

    /// Reads `<data dir>/mesh/cache.json`. A missing file starts empty. A file that does not parse is moved aside
    /// first (`cache.json.unreadable-<unix seconds>`, warned once); one that cannot be read or moved aside is never
    /// overwritten, and no new binding is made until a restart finds it readable.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("mesh").join("cache.json");
        let (cache, store) = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(cache) => (cache, Store::File(path)),
                Err(_) => {
                    let secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let aside = path.with_file_name(format!("cache.json.unreadable-{secs}"));
                    match std::fs::rename(&path, &aside) {
                        Ok(()) => {
                            tracing::warn!(target: "goat2_host_mesh::pen_links",
                                aside = %aside.display(),
                                "the mesh cache did not parse; moved aside, starting with no machine bindings"
                            );
                            (empty(), Store::File(path))
                        }
                        Err(e) => {
                            tracing::warn!(target: "goat2_host_mesh::pen_links", %e, "the mesh cache did not parse and could not be moved aside; bindings stay in memory only");
                            (empty(), Store::Broken)
                        }
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (empty(), Store::File(path)),
            Err(e) => {
                tracing::warn!(target: "goat2_host_mesh::pen_links", %e, "the mesh cache could not be read; no new machine binding until it can be");
                (empty(), Store::Broken)
            }
        };
        Bindings {
            store,
            cache: Mutex::new(cache),
            held: Mutex::new(HashMap::new()),
            changes: watch::channel(0).0,
        }
    }

    /// A table kept in memory only (tests).
    pub fn in_memory() -> Self {
        Bindings {
            store: Store::Memory,
            cache: Mutex::new(empty()),
            held: Mutex::new(HashMap::new()),
            changes: watch::channel(0).0,
        }
    }

    /// Changes whenever a binding is made, forgotten or edited (a new binding can arrive at any time after a launch).
    pub fn watch_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn node_of(&self, device: &str) -> Option<String> {
        let c = self.lock();
        c.bindings
            .iter()
            .find(|b| b.device_id == device)
            .map(|b| b.pen_node_id.clone())
    }

    pub fn device_of(&self, node: &str) -> Option<String> {
        let c = self.lock();
        c.bindings
            .iter()
            .find(|b| b.pen_node_id == node)
            .map(|b| b.device_id.clone())
    }

    pub(super) fn machine_enabled(&self, device: &str) -> Option<bool> {
        self.lock()
            .bindings
            .iter()
            .find(|b| b.device_id == device)
            .map(|b| b.extra.get("enabled") != Some(&serde_json::Value::Bool(false)))
    }

    /// Whether this bound device is hidden from this hub's fleet views (#4438); None for an unknown device.
    pub(super) fn machine_hidden(&self, device: &str) -> Option<bool> {
        self.lock()
            .bindings
            .iter()
            .find(|b| b.device_id == device)
            .map(|b| b.extra.get("hidden") == Some(&serde_json::Value::Bool(true)))
    }

    /// Every bound device id that is hidden (#4438).
    pub(super) fn hidden_devices(&self) -> Vec<String> {
        self.lock()
            .bindings
            .iter()
            .filter(|b| b.extra.get("hidden") == Some(&serde_json::Value::Bool(true)))
            .map(|b| b.device_id.clone())
            .collect()
    }

    /// Persist a device's hidden flag (kept in the binding, so a forget drops it with the binding).
    /// True when it changed.
    pub(super) fn set_hidden(
        &self,
        device: &str,
        hidden: bool,
    ) -> Result<bool, MachineEnableError> {
        let mut c = self.lock();
        let at = c
            .bindings
            .iter()
            .position(|b| b.device_id == device)
            .ok_or(MachineEnableError::NotFound)?;
        let current = c.bindings[at].extra.get("hidden") == Some(&serde_json::Value::Bool(true));
        if current == hidden {
            return Ok(false);
        }
        let old = c.bindings[at].extra.clone();
        if hidden {
            c.bindings[at]
                .extra
                .insert("hidden".into(), serde_json::Value::Bool(true));
        } else {
            c.bindings[at].extra.remove("hidden");
        }
        if let Err(e) = self.save(&c) {
            c.bindings[at].extra = old;
            return Err(MachineEnableError::Persist(e));
        }
        Ok(true)
    }

    pub(super) fn set_enabled(
        &self,
        device: &str,
        enabled: bool,
    ) -> Result<(String, bool), MachineEnableError> {
        let mut c = self.lock();
        let at = c
            .bindings
            .iter()
            .position(|b| b.device_id == device)
            .ok_or(MachineEnableError::NotFound)?;
        let current = c.bindings[at].extra.get("enabled") != Some(&serde_json::Value::Bool(false));
        if current == enabled {
            return Ok((c.bindings[at].pen_node_id.clone(), false));
        }
        let old = c.bindings[at].extra.clone();
        if enabled {
            c.bindings[at].extra.remove("enabled");
        } else {
            c.bindings[at]
                .extra
                .insert("enabled".into(), serde_json::Value::Bool(false));
        }
        if let Err(e) = self.save(&c) {
            c.bindings[at].extra = old;
            return Err(MachineEnableError::Persist(e));
        }
        Ok((c.bindings[at].pen_node_id.clone(), true))
    }

    /// Every bound device id.
    pub fn devices(&self) -> Vec<String> {
        self.lock()
            .bindings
            .iter()
            .map(|b| b.device_id.clone())
            .collect()
    }

    pub(super) fn len(&self) -> usize {
        self.lock().bindings.len()
    }

    /// Trust on first use: bind the device to this node, or say why not. Never rebinds.
    /// The hold is checked under the table lock (table, then held, as in forget_device and rebind), so a forget can
    /// never fall between the hold check and the bind (pool cc-03 review of S16).
    pub fn check_and_bind(&self, device: &str, node: &str, now: &str) -> Result<(), Refusal> {
        let mut c = self.lock();
        {
            let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
            held.retain(|_, (_, until)| *until > std::time::Instant::now());
            if let Some((holder, _)) = held.get(device)
                && holder != node
            {
                return Err(Refusal::DeviceHeld {
                    holder: holder.clone(),
                });
            }
        }
        if let Some(b) = c.bindings.iter().find(|b| b.device_id == device) {
            return if b.pen_node_id == node {
                Ok(())
            } else {
                Err(Refusal::DeviceHeld {
                    holder: b.pen_node_id.clone(),
                })
            };
        }
        if let Some(b) = c.bindings.iter().find(|b| b.pen_node_id == node) {
            return Err(Refusal::NodeChanged {
                before: b.device_id.clone(),
            });
        }
        if c.bindings.len() >= 1000 {
            return Err(Refusal::Full);
        }
        let binding: MeshBinding = serde_json::from_value(serde_json::json!({
            "deviceId": device, "penNodeId": node, "firstSeenAt": now
        }))
        .map_err(|_| Refusal::Invalid)?;
        let at = c
            .bindings
            .partition_point(|b| b.device_id.as_str() < device);
        c.bindings.insert(at, binding);
        if let Err(e) = self.save(&c) {
            c.bindings.remove(at);
            tracing::warn!(target: "goat2_host_mesh::pen_links", %e, node, "a new machine binding could not be written; not made");
            return Err(Refusal::NotSaved);
        }
        Ok(())
    }

    /// Drop the binding of this device id (a machine row's "Forget device"); for [FORGET_HOLD] only the node that
    /// held it may bind it again. The node that held it, when there was one.
    pub fn forget_device(&self, device: &str) -> Option<String> {
        let mut c = self.lock();
        let at = c.bindings.iter().position(|b| b.device_id == device)?;
        let node = c.bindings.remove(at).pen_node_id;
        // a failed write keeps the forget in memory; after a restart the old binding is back (fail closed)
        if let Err(e) = self.save(&c) {
            tracing::warn!(target: "goat2_host_mesh::pen_links", %e, "a forgotten machine binding could not be written");
        }
        self.held.lock().unwrap_or_else(|p| p.into_inner()).insert(
            device.to_owned(),
            (node.clone(), std::time::Instant::now() + FORGET_HOLD),
        );
        Some(node)
    }

    /// The person trusts a refused node (its identity alert's "Forget device"): the device id it claimed is bound to it
    /// now, replacing the node that held it.
    pub fn rebind(&self, device: &str, node: &str, now: &str) -> bool {
        let mut c = self.lock();
        c.bindings
            .retain(|b| b.device_id != device && b.pen_node_id != node);
        let Ok(binding) = serde_json::from_value::<MeshBinding>(serde_json::json!({
            "deviceId": device, "penNodeId": node, "firstSeenAt": now
        })) else {
            return false;
        };
        let at = c
            .bindings
            .partition_point(|b| b.device_id.as_str() < device);
        c.bindings.insert(at, binding);
        // a failed write keeps the trust in memory; after a restart the former holder is back (fail closed)
        if let Err(e) = self.save(&c) {
            tracing::warn!(target: "goat2_host_mesh::pen_links", %e, "a trusted machine binding could not be written");
        }
        self.held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(device);
        true
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, MeshCache> {
        self.cache.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn save(&self, cache: &MeshCache) -> std::io::Result<()> {
        self.save_store(cache)?;
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
        Ok(())
    }

    fn save_store(&self, cache: &MeshCache) -> std::io::Result<()> {
        let path = match &self.store {
            Store::Memory => return Ok(()),
            Store::Broken => {
                return Err(std::io::Error::other("the mesh cache file is unreadable"));
            }
            Store::File(path) => path,
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let bytes = serde_json::to_vec_pretty(cache).map_err(std::io::Error::other)?;
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, path)
        };
        write()
    }
}

pub(super) fn empty() -> MeshCache {
    MeshCache {
        machines: Vec::new(),
        bindings: Vec::new(),
        extra: BTreeMap::new(),
    }
}

/// Identity alerts, in host memory only, keyed by the refused Pen node; each remembers which device id the node
/// claimed (host-side, for trust_machine), why it was refused, and the holder: the machine this host has bound to
/// that device id, from its own list (never from the refused peer).
#[derive(Default)]
pub struct IdentityAlerts {
    by_node: Mutex<BTreeMap<String, Raised>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Raised {
    claimed: String,
    reason: Refusal,
    holder: Option<MachineRef>,
}

impl IdentityAlerts {
    /// Records or updates the identity alert for `node`. Returns `true` iff the alert was inserted
    /// or changed compared to the previous alert for `node`.
    pub fn raise(
        &self,
        node: &str,
        claimed: &str,
        reason: Refusal,
        holder: Option<MachineRef>,
    ) -> bool {
        let next = Raised {
            claimed: claimed.to_owned(),
            reason,
            holder,
        };
        let mut guard = self.lock();
        if guard.get(node) == Some(&next) {
            return false;
        }
        guard.insert(node.to_owned(), next);
        true
    }
    pub fn clear(&self, node: &str) -> Option<String> {
        self.lock().remove(node).map(|r| r.claimed)
    }
    pub fn claimed(&self, node: &str) -> Option<String> {
        self.lock().get(node).map(|r| r.claimed.clone())
    }
    /// The alerts, sorted by key (FleetSnapshot.alerts).
    pub fn list(&self) -> Vec<FleetAlert> {
        self.lock()
            .iter()
            .filter_map(|(node, r)| identity_alert(node, &r.reason, r.holder.clone()))
            .collect()
    }
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Raised>> {
        self.by_node.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The identity alert for a refused node: fixed text for its one reason, the node id, the host-known holder; never
/// anything the peer sent.
pub fn identity_alert(
    node: &str,
    reason: &Refusal,
    holder: Option<MachineRef>,
) -> Option<FleetAlert> {
    let machine: MachineRef =
        serde_json::from_value(serde_json::json!({"nodeId": node, "name": UNKNOWN_MACHINE}))
            .ok()?;
    let detail = match reason {
        Refusal::DeviceHeld { .. } => {
            "Refused: the device id it named is bound to another Pen node"
        }
        Refusal::NodeChanged { .. } => "Refused: this Pen node named a different device id before",
        Refusal::Full => "Refused: this host holds the most machines it can bind",
        Refusal::NotSaved | Refusal::Invalid => return None,
    };
    Some(FleetAlert {
        kind: FleetAlertKind::Identity,
        tone: FleetAlertTone::Destructive,
        machine,
        key: format!("{node}:identity"),
        label: UNKNOWN_MACHINE.to_owned(),
        detail: detail.to_owned(),
        action: None,
        lines: None,
        holder,
        settings_deep_link: Some("/settings/machines".to_owned()),
    })
}

/// What trust_machine did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Done,
    NoAlert,
    Changed,
}

/// What a checked hello leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Link(MachineRef),
    Refused(Refusal),
}

/// Checks a hello from Pen node `node` against the table (binding it when it is new) and records or clears the alert.
pub fn decide(
    bindings: &Bindings,
    alerts: &IdentityAlerts,
    node: &str,
    hello: &PeerHello,
    now: &str,
    holder_name: impl Fn(&str) -> Option<String>,
) -> Decision {
    decide_with_change(bindings, alerts, node, hello, now, holder_name, None).0
}

/// Like [`decide`], also reporting whether the fleet-visible alert/binding state transitioned.
/// Logs at `WARN` only on state transitions (`changed == true`, or a new `Invalid` refusal) and
/// at `DEBUG` on identical retries (Audit #9 P0-1).
pub(super) fn decide_with_change(
    bindings: &Bindings,
    alerts: &IdentityAlerts,
    node: &str,
    hello: &PeerHello,
    now: &str,
    holder_name: impl Fn(&str) -> Option<String>,
    prev_refusal: Option<&Refusal>,
) -> (Decision, bool) {
    match bindings.check_and_bind(&hello.machine.node_id, node, now) {
        Ok(()) => {
            alerts.clear(node);
            (Decision::Link(hello.machine.clone()), true)
        }
        Err(refusal) => {
            match &refusal {
                // logged where it happens; not an identity problem, so no alert
                Refusal::NotSaved => return (Decision::Refused(refusal), false),
                Refusal::Invalid => {
                    if prev_refusal != Some(&Refusal::Invalid) {
                        tracing::warn!(target: "goat2_host_mesh::pen_links",
                            node,
                            device = %hello.machine.node_id,
                            "mesh hello refused: it does not make a valid binding"
                        );
                    } else {
                        tracing::debug!(target: "goat2_host_mesh::pen_links",
                            node,
                            device = %hello.machine.node_id,
                            "mesh hello still refused: it does not make a valid binding"
                        );
                    }
                    return (Decision::Refused(refusal), false);
                }
                Refusal::DeviceHeld { .. } | Refusal::NodeChanged { .. } | Refusal::Full => {}
            }
            // the holder: the machine bound to the claimed device id, named from this host's own member list
            let claimed = &hello.machine.node_id;
            let holder = match &refusal {
                Refusal::DeviceHeld { holder } => holder_name(holder).and_then(|name| {
                    serde_json::from_value(serde_json::json!({"nodeId": claimed, "name": name}))
                        .ok()
                }),
                _ => None,
            };
            let changed = alerts.raise(node, claimed, refusal.clone(), holder);
            if changed {
                match &refusal {
                    Refusal::DeviceHeld { holder } => {
                        tracing::warn!(target: "goat2_host_mesh::pen_links",
                            node,
                            holder = %holder,
                            device = %hello.machine.node_id,
                            "mesh hello refused: device id is already bound to another Pen node"
                        )
                    }
                    Refusal::NodeChanged { before } => {
                        tracing::warn!(target: "goat2_host_mesh::pen_links",
                            node,
                            before = %before,
                            device = %hello.machine.node_id,
                            "mesh hello refused: this Pen node presented another device id before"
                        )
                    }
                    Refusal::Full => {
                        tracing::warn!(target: "goat2_host_mesh::pen_links",
                            node,
                            device = %hello.machine.node_id,
                            "mesh hello refused: the binding table is full"
                        )
                    }
                    Refusal::NotSaved | Refusal::Invalid => unreachable!(),
                }
            } else {
                tracing::debug!(target: "goat2_host_mesh::pen_links",
                    node,
                    device = %hello.machine.node_id,
                    ?refusal,
                    "mesh hello still refused (unchanged)"
                );
            }
            (Decision::Refused(refusal), changed)
        }
    }
}
