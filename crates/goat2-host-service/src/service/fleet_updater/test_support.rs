use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone)]
pub struct MockTargetBehavior {
    pub target: FleetTarget,
    pub servers: Result<Vec<ServerProbeSnapshot>, String>,
    pub runtimes: Result<Vec<RuntimeProbeSnapshot>, String>,
    pub probe_delay: Option<Duration>,
    pub hang_probe: bool,
}

pub struct MockFleetBackend {
    pub behaviors: Vec<MockTargetBehavior>,
    pub discovery_count: AtomicUsize,
    pub discovery_pause: Option<(Arc<Notify>, Arc<Notify>)>,
    pub active_probes: Arc<AtomicUsize>,
    pub peak_probes: Arc<AtomicUsize>,
    pub probe_counts: Mutex<HashMap<String, usize>>,
    pub trace: Mutex<Vec<String>>,
    pub apply_server_outcomes: Mutex<HashMap<String, Result<ApplyStepOutcome, String>>>,
    pub apply_runtime_outcomes: Mutex<HashMap<String, Result<ApplyStepOutcome, String>>>,
    pub apply_runtime_delays: Mutex<HashMap<String, Duration>>,
    pub sync_outcomes: Mutex<HashMap<String, Result<u32, String>>>,
    pub sync_delays: Mutex<HashMap<String, Duration>>,
    /// The Home's `ocx link status --json` (P1-03.1); unset, reading it fails.
    pub home_links: Mutex<Option<String>>,
    /// This machine's bound `ocx sync` as a Child: the receiver it hands out once.
    pub bound_sync: Mutex<Option<tokio::sync::oneshot::Receiver<Result<BoundSyncEnd, String>>>>,
    /// Set: [FleetBackend::local_updates_settled] resolves only after it is notified (an update still running here).
    pub settle_gate: Mutex<Option<Arc<Notify>>>,
}

impl MockFleetBackend {
    pub fn new(behaviors: Vec<MockTargetBehavior>) -> Self {
        Self {
            behaviors,
            discovery_count: AtomicUsize::new(0),
            discovery_pause: None,
            active_probes: Arc::new(AtomicUsize::new(0)),
            peak_probes: Arc::new(AtomicUsize::new(0)),
            probe_counts: Mutex::new(HashMap::new()),
            trace: Mutex::new(Vec::new()),
            apply_server_outcomes: Mutex::new(HashMap::new()),
            apply_runtime_outcomes: Mutex::new(HashMap::new()),
            apply_runtime_delays: Mutex::new(HashMap::new()),
            sync_outcomes: Mutex::new(HashMap::new()),
            sync_delays: Mutex::new(HashMap::new()),
            home_links: Mutex::new(None),
            bound_sync: Mutex::new(None),
            settle_gate: Mutex::new(None),
        }
    }

    pub fn set_home_links(&self, status_json: &str) {
        *self.home_links.lock().unwrap() = Some(status_json.to_owned());
    }

    pub fn set_server_outcome(&self, entry_id: &str, outcome: Result<ApplyStepOutcome, String>) {
        self.apply_server_outcomes
            .lock()
            .unwrap()
            .insert(entry_id.to_string(), outcome);
    }

    pub fn set_runtime_outcome(&self, entry_id: &str, outcome: Result<ApplyStepOutcome, String>) {
        self.apply_runtime_outcomes
            .lock()
            .unwrap()
            .insert(entry_id.to_string(), outcome);
    }

    pub fn set_runtime_delay(&self, entry_id: &str, delay: Duration) {
        self.apply_runtime_delays
            .lock()
            .unwrap()
            .insert(entry_id.to_string(), delay);
    }

    pub fn set_sync_outcome(&self, host: &str, outcome: Result<u32, String>) {
        self.sync_outcomes
            .lock()
            .unwrap()
            .insert(host.to_string(), outcome);
    }

    pub fn set_sync_delay(&self, host: &str, delay: Duration) {
        self.sync_delays
            .lock()
            .unwrap()
            .insert(host.to_string(), delay);
    }

    pub fn record_trace(&self, event: String) {
        self.trace.lock().unwrap().push(event);
    }

    pub fn trace(&self) -> Vec<String> {
        self.trace.lock().unwrap().clone()
    }

    pub fn probe_count(&self, target_id: &str) -> usize {
        *self
            .probe_counts
            .lock()
            .unwrap()
            .get(target_id)
            .unwrap_or(&0)
    }

    pub fn behavior_for(&self, target: &FleetTarget) -> Option<MockTargetBehavior> {
        self.behaviors
            .iter()
            .find(|b| b.target.id == target.id)
            .cloned()
    }
}

#[async_trait]
impl FleetBackend for MockFleetBackend {
    async fn discover_targets(&self, _hosts_filter: Option<&[String]>) -> Vec<FleetTarget> {
        self.discovery_count.fetch_add(1, Ordering::SeqCst);
        if let Some((entered, release)) = &self.discovery_pause {
            entered.notify_one();
            release.notified().await;
        }
        self.behaviors.iter().map(|b| b.target.clone()).collect()
    }

    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        let active = self.active_probes.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak_probes.fetch_max(active, Ordering::SeqCst);
        {
            let mut counts = self.probe_counts.lock().unwrap();
            *counts.entry(target.id.clone()).or_insert(0) += 1;
        }

        let behavior = self.behavior_for(target);
        if behavior.as_ref().is_some_and(|b| b.hang_probe) {
            struct ActiveDropGuard(Arc<AtomicUsize>);
            impl Drop for ActiveDropGuard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _guard = ActiveDropGuard(Arc::clone(&self.active_probes));
            std::future::pending::<()>().await;
        }
        if let Some(delay) = behavior.as_ref().and_then(|b| b.probe_delay) {
            tokio::time::sleep(delay).await;
        }

        self.active_probes.fetch_sub(1, Ordering::SeqCst);
        behavior
            .map(|b| b.servers)
            .unwrap_or_else(|| Err(format!("unknown target {}", target.id)))
    }

    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        let behavior = self.behavior_for(target);
        if behavior.as_ref().is_some_and(|b| b.hang_probe) {
            std::future::pending::<()>().await;
        }
        behavior
            .map(|b| b.runtimes)
            .unwrap_or_else(|| Err(format!("unknown target {}", target.id)))
    }

    async fn apply_server_update(
        &self,
        _target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.record_trace(format!("server:{}", entry.id));
        let configured = self
            .apply_server_outcomes
            .lock()
            .unwrap()
            .get(&entry.id)
            .cloned();
        configured.unwrap_or_else(|| {
            Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::Updated,
                from_version: entry.current_version.clone(),
                to_version: entry.available_version.clone(),
            })
        })
    }

    async fn apply_runtime_update(
        &self,
        _target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.record_trace(format!("start:{}", entry.id));
        let delay = self
            .apply_runtime_delays
            .lock()
            .unwrap()
            .get(&entry.id)
            .copied();
        if let Some(d) = delay {
            tokio::time::sleep(d).await;
        }
        let configured = self
            .apply_runtime_outcomes
            .lock()
            .unwrap()
            .get(&entry.id)
            .cloned();
        self.record_trace(format!("finish:{}", entry.id));
        configured.unwrap_or_else(|| {
            Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::Updated,
                from_version: entry.current_version.clone(),
                to_version: entry.available_version.clone(),
            })
        })
    }

    async fn start_bound_child_sync(
        &self,
        link_id: &str,
    ) -> Result<
        tokio::sync::oneshot::Receiver<Result<BoundSyncEnd, String>>,
        OpenCodexChildSyncOutcome,
    > {
        self.trace
            .lock()
            .unwrap()
            .push(format!("bound-sync:{link_id}"));
        self.bound_sync
            .lock()
            .unwrap()
            .take()
            .ok_or(OpenCodexChildSyncOutcome::Failed {
                error: "no bound sync".to_owned(),
            })
    }

    async fn home_link_status(&self, _home: &FleetTarget) -> Result<String, String> {
        self.home_links
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "no links".to_owned())
    }

    async fn local_updates_settled(&self) {
        let gate = self.settle_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.notified().await;
        }
    }

    async fn sync_opencodex(
        &self,
        target: &FleetTarget,
        role: OpenCodexRole,
    ) -> Result<u32, String> {
        let role_tag = match role {
            OpenCodexRole::Home => "home",
            OpenCodexRole::Child => "child",
        };
        self.record_trace(format!("start:{}:{role_tag}", target.host));
        let delay = self.sync_delays.lock().unwrap().get(&target.host).copied();
        if let Some(d) = delay {
            tokio::time::sleep(d).await;
        }
        let configured = self
            .sync_outcomes
            .lock()
            .unwrap()
            .get(&target.host)
            .cloned();
        self.record_trace(format!("finish:{}:{role_tag}", target.host));
        configured.unwrap_or(Ok(0))
    }
}

pub fn mk_target(
    id: &str,
    host: &str,
    label: &str,
    is_local: bool,
    aliases: &[&str],
) -> FleetTarget {
    FleetTarget {
        id: id.to_string(),
        host: host.to_string(),
        machine_label: label.to_string(),
        is_local,
        platform: "linux-x64".to_string(),
        aliases: aliases.iter().map(|s| (*s).to_string()).collect(),
    }
}

pub fn mk_server(kind: FleetServerKind, current: &str, available: &str) -> ServerProbeSnapshot {
    ServerProbeSnapshot {
        kind,
        platform: "linux-x64".to_string(),
        current_version: Some(current.to_string()),
        available_version: Some(available.to_string()),
        selectable: true,
        reason: None,
    }
}

pub fn mk_cli(runtime: &str, current: &str, available: &str) -> RuntimeProbeSnapshot {
    RuntimeProbeSnapshot {
        runtime: runtime.to_string(),
        kind: FleetRuntimeKind::ProviderCli,
        open_codex_role: None,
        current_version: Some(current.to_string()),
        available_version: Some(available.to_string()),
        selectable: true,
        reason: None,
        migrate_from: None,
    }
}
