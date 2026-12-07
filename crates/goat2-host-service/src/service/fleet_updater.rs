//! Fleet-wide auto-updater backend (`fleet_update_check`, `fleet_update_apply`, `opencodex_sync`).
//!
//! Ports GOAT 1's `UpdateEverything` backend semantics (`App & servers`, `Runtimes`,
//! `OpenCodex` Home-before-Children ordering, and `Sync OpenCodex`) with:
//! - Canonical machine deduplication across Pen and SSH aliases via [`goat2_host_kit::alias::normalize_alias`].
//! - Bounded-concurrency parallel scanning with per-host timeouts and non-blocking soft-budget
//!   partial progress (`checking_more = true`, `timed_out_hosts`).
//! - Short-held `std::sync::Mutex` snapshot cache (never held across `.await`).
//! - Strict fail-closed OpenCodex ordering: Home ALWAYS updates/syncs and completes before ANY
//!   Child starts; if Home fails, all Children are skipped without executing.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::fleet_update::{
    FleetApplyItemResult, FleetApplyItemStatus, FleetHostError, FleetHostErrorReasonKnown,
    FleetRuntimeKind, FleetRuntimeUpdateEntry, FleetServerKind, FleetServerUpdateEntry,
    FleetUpdateApplyResult, FleetUpdateCheckResult, OpenCodexChildSyncOutcome,
    OpenCodexHostSyncFailure, OpenCodexRole, OpenCodexSyncResult,
};
use tokio::process::Command;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

use goat2_host_kit::alias::normalize_alias;

use super::fleet_latest::{
    DEFAULT_AGY_MANIFEST_BASE_URL, DEFAULT_OPENCODEX_LATEST_URL, LatestVersionMiss,
    LatestVersionSource, RuntimePlatform, agy_manifest_target, latest_version_source,
    local_platform, parse_agy_manifest, parse_opencodex_latest, runtime_update_available,
};
use super::runtime_install::{self, ProbeFacts, RuntimeInstall};

/// Canonical runtime name for OpenCodex (`ocx`).
pub const OPENCODEX_RUNTIME: &str = "opencodex";

/// Callback returning dynamic remote fleet peers (for example, Pen-linked machines).
pub type RemotePeersFn = Arc<dyn Fn() -> Vec<FleetTarget> + Send + Sync>;

/// Configuration controlling concurrency and timeouts for [`FleetUpdater`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetUpdaterConfig {
    /// Maximum number of concurrent host probes / apply operations (clamped to `>= 1`).
    pub max_concurrency: usize,
    /// Per-host timeout for probing server & runtimes.
    pub per_host_timeout: Duration,
    /// Soft wall-clock budget for `check()`: if exceeded while some hosts are still running,
    /// completed hosts are returned immediately with `checking_more = true`; unfinished probes
    /// continue in the background.
    pub check_soft_budget: Duration,
    /// Per-item timeout for `apply_server_update` and `apply_runtime_update`.
    pub apply_timeout: Duration,
    /// Per-host timeout for `sync_opencodex`.
    pub sync_timeout: Duration,
    /// How long this machine waits for a Pen member's own update report (#4264); below
    /// `per_host_timeout` so a slow member gets its own reason instead of a bare timeout.
    pub member_wait: Duration,
    /// How long the SSH probe of a Pen member may take beside its report; below `per_host_timeout`.
    pub member_ssh_budget: Duration,
    /// As a Pen member asked for its report: how long it takes to answer with what it already knows
    /// (its runtime probe keeps running and the next ask gets it).
    pub report_within: Duration,
}

impl Default for FleetUpdaterConfig {
    fn default() -> Self {
        Self {
            max_concurrency: 4,
            per_host_timeout: Duration::from_secs(30),
            check_soft_budget: Duration::from_secs(15),
            apply_timeout: Duration::from_secs(300),
            sync_timeout: Duration::from_secs(30),
            member_wait: Duration::from_secs(20),
            member_ssh_budget: Duration::from_secs(24),
            report_within: Duration::from_secs(5),
        }
    }
}

impl FleetUpdaterConfig {
    /// Returns `max_concurrency` clamped to at least 1.
    #[must_use]
    pub fn effective_max_concurrency(&self) -> usize {
        self.max_concurrency.max(1)
    }
}

/// Discovered local or remote machine eligible for fleet update operations.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FleetTarget {
    /// Canonical identifier (e.g. `"local"`, peer device/node id, or normalized SSH alias).
    pub id: String,
    /// Address or SSH alias (`"local"` for this machine).
    pub host: String,
    /// Human-readable machine label.
    pub machine_label: String,
    /// Whether this target represents the local machine.
    pub is_local: bool,
    /// Platform tag (e.g. `"linux-x64"`, `"darwin-arm64"`, `"unknown"`).
    pub platform: String,
    /// Known aliases (Pen node ids, FQDNs, SSH aliases) used to deduplicate machines.
    pub aliases: Vec<String>,
}

/// Probe result for a single desktop app or `goat2-host` server on a target machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerProbeSnapshot {
    pub kind: FleetServerKind,
    pub platform: String,
    pub current_version: Option<String>,
    pub available_version: Option<String>,
    pub selectable: bool,
    pub reason: Option<String>,
}

/// Probe result for a single provider CLI or OpenCodex runtime on a target machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeProbeSnapshot {
    pub runtime: String,
    pub kind: FleetRuntimeKind,
    pub open_codex_role: Option<OpenCodexRole>,
    pub current_version: Option<String>,
    pub available_version: Option<String>,
    pub selectable: bool,
    pub reason: Option<String>,
}

/// Outcome returned by a backend after applying one server or runtime update step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyStepOutcome {
    pub status: FleetApplyItemStatus,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
}

/// Pluggable host/transport backend used by [`FleetUpdater`].
#[async_trait]
pub trait FleetBackend: Send + Sync + 'static {
    /// Discovers local and remote machines, optionally narrowed by `hosts_filter`.
    async fn discover_targets(&self, hosts_filter: Option<&[String]>) -> Vec<FleetTarget>;

    /// Probes the desktop app (if present locally) and/or `goat2-host` server on `target`.
    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String>;

    /// Probes installed provider CLIs and OpenCodex on `target`.
    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String>;

    /// Applies a single server/app update on `target`.
    async fn apply_server_update(
        &self,
        target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String>;

    /// Applies a single provider CLI or OpenCodex runtime update on `target`.
    async fn apply_runtime_update(
        &self,
        target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String>;

    /// Runs OpenCodex model sync into Codex config on `target`, returning the number of models
    /// loaded.
    async fn sync_opencodex(
        &self,
        target: &FleetTarget,
        role: OpenCodexRole,
    ) -> Result<u32, String>;

    /// The newest GOAT 2 server release this machine's release source names (the host feed's
    /// tag), read alone: a small cached HTTP read, without probing any runtime. None when it
    /// cannot be read now.
    async fn latest_server_release(&self) -> Option<String> {
        None
    }

    /// The Home's `ocx link status --json`, which names each Child's link (P1-03.1).
    async fn home_link_status(&self, home: &FleetTarget) -> Result<String, String> {
        let _ = home;
        Err("this machine cannot read OpenCodex links".to_owned())
    }

    /// This machine as an OpenCodex Child: starts `ocx sync --json --expect-link <link_id>` and never stops it (a
    /// sync stopped midway can leave the link half applied). The receiver answers when the command ends. An outcome
    /// instead when it cannot start (no OpenCodex, or one too old to bind the sync to its link).
    async fn start_bound_child_sync(
        &self,
        link_id: &str,
    ) -> Result<
        tokio::sync::oneshot::Receiver<Result<BoundSyncEnd, String>>,
        OpenCodexChildSyncOutcome,
    > {
        let _ = link_id;
        Err(OpenCodexChildSyncOutcome::Failed {
            error: "this machine cannot run a bound OpenCodex sync".to_owned(),
        })
    }
}

/// A finished bound `ocx sync` on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundSyncEnd {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// "exited with code N: <what it printed>", redacted and bounded.
    pub failure: String,
}

#[derive(Debug, Clone)]
struct CachedFleetSnapshot {
    check_result: FleetUpdateCheckResult,
    server_targets: HashMap<String, FleetTarget>,
    runtime_targets: HashMap<String, FleetTarget>,
}

#[derive(Clone)]
pub(super) enum TargetProbeOutcome {
    Completed {
        target: FleetTarget,
        servers: Vec<FleetServerUpdateEntry>,
        runtimes: Vec<FleetRuntimeUpdateEntry>,
        errors: Vec<FleetHostError>,
        /// The machine answered with what it knew and is still checking the rest: the check keeps
        /// going (`checking_more`) and the next one asks it again.
        partial: bool,
    },
    TimedOut {
        target: FleetTarget,
    },
    /// No answer in time, with the reason the machine gave or the route it is on (#4264).
    Slow {
        target: FleetTarget,
        error: FleetHostError,
    },
    Error {
        error: FleetHostError,
    },
}

impl TargetProbeOutcome {
    fn is_partial(&self) -> bool {
        matches!(self, Self::Completed { partial: true, .. })
    }

    fn error(target: FleetTarget, error: String) -> Self {
        let host = target.host.clone();
        Self::Error {
            error: FleetHostError {
                host,
                error,
                reason: None,
            },
        }
    }
}

struct CachedProbe {
    outcome: Option<TargetProbeOutcome>,
    /// The partial answer a refresh replaces, shown until the refresh ends.
    stale: Option<TargetProbeOutcome>,
    last_access: tokio::time::Instant,
}

type ProbeCache = Arc<Mutex<HashMap<(FleetTarget, bool), CachedProbe>>>;
type DiscoveryResult = Result<Vec<FleetTarget>, String>;
type DiscoveryCache =
    Arc<Mutex<HashMap<Option<Vec<String>>, tokio::sync::watch::Receiver<Option<DiscoveryResult>>>>>;
const PROBE_CACHE_TTL: Duration = Duration::from_secs(60);

/// Coordinator for fleet-wide update checks, ordered applies, and OpenCodex model sync.
pub struct FleetUpdater {
    backend: Arc<dyn FleetBackend>,
    config: FleetUpdaterConfig,
    /// Short-held snapshot cache; NEVER locked across `.await`.
    cache: Mutex<Option<CachedFleetSnapshot>>,
    probes: ProbeCache,
    probe_changed: Arc<Notify>,
    probe_semaphore: Arc<Semaphore>,
    discoveries: DiscoveryCache,
    /// Reaches Children over Pen for the fenced sync (P1-03.1); unset, every Child is deferred as not fenced.
    child_syncer: std::sync::OnceLock<Arc<dyn super::opencodex_child_sync::ChildSyncer>>,
    /// Asks Pen members for their own update report (#4264); unset, members are probed over SSH only.
    member_reader: std::sync::OnceLock<Arc<dyn super::fleet_member::MemberReader>>,
    /// One `opencodex_sync` at a time (it runs outside the host's command lock).
    sync_flight: tokio::sync::Mutex<()>,
    /// One fenced Child sync at a time on this machine; a second request meanwhile is deferred as busy.
    child_flight: Arc<tokio::sync::Mutex<()>>,
}

impl FleetUpdater {
    /// Creates a new [`FleetUpdater`] with [`FleetUpdaterConfig::default()`].
    #[must_use]
    pub fn new(backend: Arc<dyn FleetBackend>) -> Self {
        Self::with_config(backend, FleetUpdaterConfig::default())
    }

    /// Creates a new [`FleetUpdater`] with explicit configuration.
    #[must_use]
    pub fn with_config(backend: Arc<dyn FleetBackend>, config: FleetUpdaterConfig) -> Self {
        let probe_semaphore = Arc::new(Semaphore::new(config.effective_max_concurrency()));
        Self {
            backend,
            config,
            cache: Mutex::new(None),
            probes: Arc::new(Mutex::new(HashMap::new())),
            probe_changed: Arc::new(Notify::new()),
            probe_semaphore,
            discoveries: Arc::new(Mutex::new(HashMap::new())),
            child_syncer: std::sync::OnceLock::new(),
            member_reader: std::sync::OnceLock::new(),
            sync_flight: tokio::sync::Mutex::new(()),
            child_flight: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Lets `opencodex_sync` ask Children over Pen for a fenced sync (P1-03.1). The first call wins.
    pub fn set_child_syncer(&self, syncer: Arc<dyn super::opencodex_child_sync::ChildSyncer>) {
        let _ = self.child_syncer.set(syncer);
    }

    /// Lets checks ask Pen members for their own update report (#4264). The first call wins.
    pub fn set_member_reader(&self, reader: Arc<dyn super::fleet_member::MemberReader>) {
        let _ = self.member_reader.set(reader);
    }

    /// This machine as an OpenCodex Child, asked by its Home: runs the bound sync while `hold` keeps new work out, and
    /// keeps holding it until `ocx` ends, also after [super::opencodex_child_sync::CHILD_SYNC_DEADLINE] (then the
    /// answer is `unknown`: the sync may still change the machine).
    pub async fn run_bound_child_sync(
        &self,
        link_id: &str,
        hold: Box<dyn Send + Sync>,
    ) -> OpenCodexChildSyncOutcome {
        use super::opencodex_child_sync as child;
        if !child::valid_link_id(link_id) {
            return OpenCodexChildSyncOutcome::Failed {
                error: "the Home sent a malformed link id; nothing was changed".to_owned(),
            };
        }
        // Another Home request is still syncing here: this one changes nothing.
        let Ok(flight) = Arc::clone(&self.child_flight).try_lock_owned() else {
            return OpenCodexChildSyncOutcome::Deferred {
                reason: goat2_contracts::OpenCodexSyncDeferralKnown::Busy.into(),
                busy_threads: None,
            };
        };
        let done = match self.backend.start_bound_child_sync(link_id).await {
            Ok(done) => done,
            Err(outcome) => return outcome,
        };
        let (answer, answered) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            // A hung ocx never holds this machine's work forever: past the ceiling admission reopens (the sync may
            // still change the machine, and the Home already reads it as unknown).
            let end = tokio::select! {
                end = done => Some(end),
                () = tokio::time::sleep(child::HOLD_CEILING) => None,
            };
            drop(hold);
            // The next Home request may start once this ocx is done (or past the ceiling).
            drop(flight);
            match end {
                Some(end) => {
                    let _ = answer.send(end);
                }
                None => tracing::warn!(
                    ceiling_secs = child::HOLD_CEILING.as_secs(),
                    "ocx sync still runs past the hold ceiling: new work is admitted again"
                ),
            }
        });
        match tokio::time::timeout(child::CHILD_SYNC_DEADLINE, answered).await {
            Err(_) => OpenCodexChildSyncOutcome::Unknown {
                cause: goat2_contracts::OpenCodexSyncUnknownCauseKnown::TimedOut.into(),
            },
            Ok(Ok(Ok(Ok(end)))) => {
                child::classify(end.code, &end.stdout, &end.stderr, || end.failure.clone())
            }
            Ok(Ok(Ok(Err(err)))) => OpenCodexChildSyncOutcome::Failed {
                error: child::one_line(&format!("ocx sync: {err}")),
            },
            // The waiter went away without a result: the command may have run.
            Ok(_) => OpenCodexChildSyncOutcome::Unknown {
                cause: goat2_contracts::OpenCodexSyncUnknownCauseKnown::StreamLost.into(),
            },
        }
    }

    /// Returns the active updater configuration.
    #[must_use]
    pub fn config(&self) -> &FleetUpdaterConfig {
        &self.config
    }

    /// Returns the most recently cached [`FleetUpdateCheckResult`], if any.
    #[must_use]
    pub fn last_check(&self) -> Option<FleetUpdateCheckResult> {
        self.read_cache().map(|snap| snap.check_result)
    }

    fn read_cache(&self) -> Option<CachedFleetSnapshot> {
        let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    }

    fn write_cache(&self, snapshot: CachedFleetSnapshot) {
        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(snapshot);
    }

    async fn discover_shared(&self, filter: Option<&[String]>) -> DiscoveryResult {
        // Equivalent filter sets join one detached discovery; cancellation of one caller
        // cannot discard work another caller is waiting for.
        let key = filter.map(|items| {
            let mut key = items.to_vec();
            key.sort();
            key.dedup();
            key
        });
        let mut receiver = {
            let mut discoveries = self.discoveries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(receiver) = discoveries.get(&key) {
                receiver.clone()
            } else {
                let (sender, receiver) = tokio::sync::watch::channel(None);
                discoveries.insert(key.clone(), receiver.clone());
                let backend = self.backend.clone();
                let pending = self.discoveries.clone();
                tokio::spawn(async move {
                    let filter = key.clone();
                    let found =
                        tokio::spawn(
                            async move { backend.discover_targets(filter.as_deref()).await },
                        )
                        .await
                        .map_err(|error| format!("fleet discovery task failed: {error}"));
                    let mut pending = pending.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = sender.send(Some(found));
                    pending.remove(&key);
                });
                receiver
            }
        };
        match receiver.wait_for(Option::is_some).await {
            Ok(found) => found.clone().expect("checked"),
            Err(_) => Err("fleet discovery task stopped without a result".to_owned()),
        }
    }

    /// Scans local and remote fleet machines in parallel with bounded concurrency and
    /// non-blocking soft-budget partial progress.
    pub async fn check(
        &self,
        include_runtimes: bool,
        hosts: Option<Vec<String>>,
    ) -> FleetUpdateCheckResult {
        self.check_with_force(include_runtimes, hosts, false).await
    }

    /// The newest GOAT 2 server release named by this machine's release source
    /// ([FleetBackend::latest_server_release]).
    pub async fn latest_server_release(&self) -> Option<String> {
        self.backend.latest_server_release().await
    }

    /// Like `check`, but a forced check refreshes completed probes while joining those in flight.
    pub async fn check_with_force(
        &self,
        include_runtimes: bool,
        hosts: Option<Vec<String>>,
        force: bool,
    ) -> FleetUpdateCheckResult {
        self.check_within(
            include_runtimes,
            hosts,
            force,
            self.config.check_soft_budget,
            true,
        )
        .await
    }

    /// This machine's own update report for a Pen member that asked (#4264): the full check of
    /// this machine when it ends within [FleetUpdaterConfig::report_within], else what it already
    /// knows (its server rows) with `checking_more` while the runtime probe keeps running for the
    /// next ask. It never replaces the check this machine's own applies read.
    pub async fn member_report(&self, include_runtimes: bool) -> FleetUpdateCheckResult {
        let within = self.config.report_within;
        let here = || Some(vec!["local".to_owned()]);
        if !include_runtimes {
            return self.check_within(false, here(), false, within, false).await;
        }
        let (full, servers) = tokio::join!(
            self.check_within(true, here(), false, within, false),
            self.check_within(false, here(), false, within, false)
        );
        if !full.checking_more {
            return full;
        }
        FleetUpdateCheckResult {
            checking_more: true,
            ..servers
        }
    }

    async fn check_within(
        &self,
        include_runtimes: bool,
        hosts: Option<Vec<String>>,
        force: bool,
        soft_budget: Duration,
        // Whether this check becomes the snapshot applies read (a member's report for another
        // machine never does).
        record: bool,
    ) -> FleetUpdateCheckResult {
        let filter_slice = hosts.as_deref().filter(|h| !h.is_empty());
        let discovered = match self.discover_shared(filter_slice).await {
            Ok(found) => found,
            Err(error) => {
                return FleetUpdateCheckResult {
                    checked_at: crate::util::now_rfc3339(),
                    checking_more: false,
                    app_and_servers: Vec::new(),
                    runtimes: Vec::new(),
                    timed_out_hosts: Vec::new(),
                    errors: vec![FleetHostError {
                        host: "fleet".to_owned(),
                        error,
                        reason: None,
                    }],
                    auto_update: Vec::new(),
                };
            }
        };
        let targets = filter_targets(deduplicate_targets(discovered), filter_slice);

        let checked_at = crate::util::now_rfc3339();
        let soft_deadline = tokio::time::Instant::now() + soft_budget;

        // A check owns the probes, not the request waiting for them. Subsequent polls reuse
        // both in-flight probes and recent results; a targeted retry replaces a timed-out probe.
        {
            let mut probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
            let checking = probes.iter().any(|((_, runtimes), probe)| {
                *runtimes == include_runtimes && probe.outcome.is_none()
            });
            probes.retain(|(_, runtimes), probe| {
                (checking && *runtimes == include_runtimes)
                    || probe.outcome.is_none()
                    || probe.last_access.elapsed() < PROBE_CACHE_TTL
            });
            for target in &targets {
                let key = (target.clone(), include_runtimes);
                if let Some(probe) = probes.get_mut(&key) {
                    probe.last_access = tokio::time::Instant::now();
                }
                let refresh = force
                    && probes
                        .get(&key)
                        .is_some_and(|probe| probe.outcome.is_some());
                // A machine that answered with part of its report is asked again on every check
                // until it answers in full (#4264); its part stays shown meanwhile.
                let stale = probes
                    .get(&key)
                    .and_then(|probe| probe.outcome.clone())
                    .filter(TargetProbeOutcome::is_partial);
                if probes.contains_key(&key) && !refresh && stale.is_none() {
                    continue;
                }
                probes.insert(
                    key.clone(),
                    CachedProbe {
                        outcome: None,
                        stale,
                        last_access: tokio::time::Instant::now(),
                    },
                );
                let backend = Arc::clone(&self.backend);
                let reader = self.member_reader.get().cloned();
                let timing = super::fleet_member::MemberTiming::of(&self.config);
                let sem = Arc::clone(&self.probe_semaphore);
                let probe_cache = Arc::clone(&self.probes);
                let changed = Arc::clone(&self.probe_changed);
                let target = target.clone();
                let per_host_timeout = self.config.per_host_timeout;
                tokio::spawn(async move {
                    let failed_target = target.clone();
                    let outcome = tokio::spawn(async move {
                        match sem.acquire_owned().await {
                            Ok(_permit) => match tokio::time::timeout(
                                per_host_timeout,
                                probe_target(
                                    backend.as_ref(),
                                    reader.as_deref(),
                                    &target,
                                    include_runtimes,
                                    timing,
                                ),
                            )
                            .await
                            {
                                Ok(outcome) => outcome,
                                Err(_) => TargetProbeOutcome::TimedOut { target },
                            },
                            Err(_) => TargetProbeOutcome::error(
                                target,
                                "fleet probe concurrency limiter closed".to_string(),
                            ),
                        }
                    })
                    .await
                    .unwrap_or_else(|error| {
                        TargetProbeOutcome::error(
                            failed_target,
                            format!("fleet probe task failed: {error}"),
                        )
                    });
                    if let Some(probe) = probe_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get_mut(&key)
                    {
                        probe.outcome = Some(outcome);
                        probe.stale = None;
                        probe.last_access = tokio::time::Instant::now();
                    }
                    changed.notify_waiters();
                });
            }
        }

        let mut timed_out_hosts: Vec<String> = Vec::new();
        let mut errors: Vec<FleetHostError> = Vec::new();
        let mut app_and_servers: Vec<FleetServerUpdateEntry> = Vec::new();
        let mut runtimes: Vec<FleetRuntimeUpdateEntry> = Vec::new();
        let mut server_targets: HashMap<String, FleetTarget> = HashMap::new();
        let mut runtime_targets: HashMap<String, FleetTarget> = HashMap::new();
        let outcomes = loop {
            let notified = self.probe_changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let outcomes: Vec<_> = {
                let probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
                targets
                    .iter()
                    .map(|target| {
                        probes
                            .get(&(target.clone(), include_runtimes))
                            .and_then(|probe| probe.outcome.clone())
                    })
                    .collect()
            };
            if outcomes.iter().all(Option::is_some) || tokio::time::Instant::now() >= soft_deadline
            {
                break outcomes;
            }
            if tokio::time::timeout_at(soft_deadline, notified)
                .await
                .is_err()
            {
                // Read one final time so completions at the deadline are not lost.
                continue;
            }
        };
        // A machine still being asked again shows the part it answered before.
        let outcomes: Vec<_> = {
            let probes = self.probes.lock().unwrap_or_else(|e| e.into_inner());
            outcomes
                .into_iter()
                .zip(&targets)
                .map(|(outcome, target)| {
                    outcome.or_else(|| {
                        probes
                            .get(&(target.clone(), include_runtimes))
                            .and_then(|probe| probe.stale.clone())
                    })
                })
                .collect()
        };
        let checking_more = outcomes
            .iter()
            .any(|outcome| outcome.as_ref().is_none_or(TargetProbeOutcome::is_partial));
        for outcome in outcomes.into_iter().flatten() {
            match outcome {
                TargetProbeOutcome::Completed {
                    target,
                    servers,
                    runtimes: target_runtimes,
                    errors: target_errors,
                    partial: _,
                } => {
                    for entry in &servers {
                        server_targets.insert(entry.id.clone(), target.clone());
                    }
                    for entry in &target_runtimes {
                        runtime_targets.insert(entry.id.clone(), target.clone());
                    }
                    app_and_servers.extend(servers);
                    runtimes.extend(target_runtimes);
                    errors.extend(target_errors);
                }
                TargetProbeOutcome::TimedOut { target } => {
                    timed_out_hosts.push(target.host.clone());
                    errors.push(FleetHostError {
                        host: target.host,
                        error: format!(
                            "{} did not answer in {} s",
                            target.machine_label,
                            self.config.per_host_timeout.as_secs_f64()
                        ),
                        reason: Some(FleetHostErrorReasonKnown::NoAnswer.into()),
                    });
                }
                TargetProbeOutcome::Slow { target, error } => {
                    timed_out_hosts.push(target.host);
                    errors.push(error);
                }
                TargetProbeOutcome::Error { error, .. } => errors.push(error),
            }
        }

        // Deterministic sorting: local machine first, then alphabetical by machine_label / id.
        let local_hosts: HashSet<String> = targets
            .iter()
            .filter(|t| t.is_local)
            .map(|t| t.host.clone())
            .collect();

        app_and_servers.sort_by(|a, b| {
            b.is_local
                .cmp(&a.is_local)
                .then_with(|| {
                    a.machine_label
                        .to_ascii_lowercase()
                        .cmp(&b.machine_label.to_ascii_lowercase())
                })
                .then_with(|| server_kind_rank(a.kind).cmp(&server_kind_rank(b.kind)))
                .then_with(|| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });

        runtimes.sort_by(|a, b| {
            let a_local = local_hosts.contains(&a.host);
            let b_local = local_hosts.contains(&b.host);
            b_local
                .cmp(&a_local)
                .then_with(|| {
                    a.machine_label
                        .to_ascii_lowercase()
                        .cmp(&b.machine_label.to_ascii_lowercase())
                })
                .then_with(|| {
                    a.runtime
                        .to_ascii_lowercase()
                        .cmp(&b.runtime.to_ascii_lowercase())
                })
                .then_with(|| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });

        timed_out_hosts.sort();
        timed_out_hosts.dedup();
        errors.sort_by(|a, b| a.host.cmp(&b.host).then_with(|| a.error.cmp(&b.error)));

        let result = FleetUpdateCheckResult {
            checked_at,
            checking_more,
            app_and_servers,
            runtimes,
            timed_out_hosts,
            errors,
            auto_update: Vec::new(),
        };

        if !record {
            return result;
        }
        let mut snapshot = CachedFleetSnapshot {
            check_result: result.clone(),
            server_targets,
            runtime_targets,
        };
        if filter_slice.is_some() {
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(previous) = guard.as_ref() {
                let filtered_ids: HashSet<_> = targets.iter().map(|target| &target.id).collect();
                for (id, target) in &previous.server_targets {
                    if !filtered_ids.contains(&target.id) {
                        snapshot.server_targets.insert(id.clone(), target.clone());
                        if let Some(entry) = previous
                            .check_result
                            .app_and_servers
                            .iter()
                            .find(|entry| &entry.id == id)
                        {
                            snapshot.check_result.app_and_servers.push(entry.clone());
                        }
                    }
                }
                for (id, target) in &previous.runtime_targets {
                    if !filtered_ids.contains(&target.id) {
                        snapshot.runtime_targets.insert(id.clone(), target.clone());
                        if let Some(entry) = previous
                            .check_result
                            .runtimes
                            .iter()
                            .find(|entry| &entry.id == id)
                        {
                            snapshot.check_result.runtimes.push(entry.clone());
                        }
                    }
                }
            }
            *guard = Some(snapshot);
        } else {
            self.write_cache(snapshot);
        }

        result
    }

    /// Applies selected server and runtime updates across the fleet.
    ///
    /// Always enforces the OpenCodex Home-before-Children invariant (`open_codex_order_enforced =
    /// true`): all selected OpenCodex Home instances update and finish strictly before any
    /// OpenCodex Child starts. If any Home fails, all selected Children are skipped fail-closed
    /// without invoking the backend.
    pub async fn apply(
        &self,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
    ) -> FleetUpdateApplyResult {
        self.apply_expecting(server_ids, runtime_ids, &HashMap::new())
            .await
    }

    /// [FleetUpdater::apply], refusing a runtime whose offered version is no longer the one in
    /// `expected` (id -> version): automatic updates validate a version (a Child against its
    /// Home) and must not apply a newer offer a concurrent check put in the shared snapshot.
    pub async fn apply_expecting(
        &self,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        expected: &HashMap<String, String>,
    ) -> FleetUpdateApplyResult {
        let server_ids = dedup_preserve_order(server_ids);
        let runtime_ids = dedup_preserve_order(runtime_ids);

        let snapshot = self
            .ensure_snapshot_for_ids(&server_ids, &runtime_ids)
            .await;

        let mut resolved_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        let mut server_results: Vec<(usize, FleetApplyItemResult)> = Vec::new();
        for (idx, req_id) in server_ids.iter().enumerate() {
            if let Some((entry, target)) = resolve_server_entry(&snapshot, req_id) {
                if let Some(short_circuit) = check_server_entry_actionable(entry) {
                    server_results.push((idx, short_circuit));
                } else {
                    resolved_servers.push((idx, entry.clone(), target.clone()));
                }
            } else {
                server_results.push((idx, unknown_target_result(req_id)));
            }
        }

        let mut provider_clis: Vec<(usize, FleetRuntimeUpdateEntry, FleetTarget)> = Vec::new();
        let mut pre_failed_runtimes: Vec<FleetApplyItemResult> = Vec::new();
        let mut opencodex_homes: Vec<(FleetRuntimeUpdateEntry, FleetTarget)> = Vec::new();
        let mut opencodex_children: Vec<(FleetRuntimeUpdateEntry, FleetTarget)> = Vec::new();
        let mut opencodex_standalone: Vec<(FleetRuntimeUpdateEntry, FleetTarget)> = Vec::new();
        let mut unknown_runtime_results: Vec<FleetApplyItemResult> = Vec::new();

        for (idx, req_id) in runtime_ids.iter().enumerate() {
            if let Some((entry, target)) = resolve_runtime_entry(&snapshot, req_id) {
                if let Some(want) = expected.get(req_id)
                    && entry.available_version.as_deref() != Some(want.as_str())
                {
                    pre_failed_runtimes.push(FleetApplyItemResult {
                        id: entry.id.clone(),
                        host: entry.host.clone(),
                        target: entry.runtime.clone(),
                        status: FleetApplyItemStatus::Skipped,
                        from_version: entry.current_version.clone(),
                        to_version: None,
                        open_codex_role: entry.open_codex_role,
                        error: Some(format!(
                            "the offered version changed from {want} to {}; it is checked again",
                            entry.available_version.as_deref().unwrap_or("unknown")
                        )),
                    });
                    continue;
                }
                match entry.kind {
                    FleetRuntimeKind::ProviderCli => {
                        if let Some(short_circuit) = check_runtime_entry_actionable(entry) {
                            pre_failed_runtimes.push(short_circuit);
                        } else {
                            provider_clis.push((idx, entry.clone(), target.clone()));
                        }
                    }
                    FleetRuntimeKind::Opencodex => match entry.open_codex_role {
                        Some(OpenCodexRole::Home) => {
                            opencodex_homes.push((entry.clone(), target.clone()));
                        }
                        Some(OpenCodexRole::Child) => {
                            opencodex_children.push((entry.clone(), target.clone()));
                        }
                        None => {
                            if let Some(short_circuit) = check_runtime_entry_actionable(entry) {
                                pre_failed_runtimes.push(short_circuit);
                            } else {
                                opencodex_standalone.push((entry.clone(), target.clone()));
                            }
                        }
                    },
                }
            } else {
                unknown_runtime_results.push(unknown_target_result(req_id));
            }
        }

        // 1. Apply selected servers with strict Hub/Home-before-Children ordering.
        // Identify Hub host(s): OpenCodex Home, any host running a DesktopApp, or (when neither
        // is declared and both local + remote servers exist) the local host.
        let mut hub_hosts: HashSet<String> = snapshot
            .check_result
            .runtimes
            .iter()
            .filter(|r| {
                r.kind == FleetRuntimeKind::Opencodex
                    && r.open_codex_role == Some(OpenCodexRole::Home)
            })
            .map(|r| r.host.clone())
            .collect();
        for srv in &snapshot.check_result.app_and_servers {
            if srv.kind == FleetServerKind::DesktopApp {
                hub_hosts.insert(srv.host.clone());
            }
        }
        if hub_hosts.is_empty() {
            let has_local = snapshot
                .check_result
                .app_and_servers
                .iter()
                .any(|s| s.is_local);
            let has_remote = snapshot
                .check_result
                .app_and_servers
                .iter()
                .any(|s| !s.is_local);
            if has_local && has_remote {
                for srv in &snapshot.check_result.app_and_servers {
                    if srv.is_local {
                        hub_hosts.insert(srv.host.clone());
                    }
                }
            }
        }

        let mut hub_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        let mut child_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        for item in resolved_servers {
            if hub_hosts.contains(&item.1.host) || (hub_hosts.is_empty() && item.1.is_local) {
                hub_servers.push(item);
            } else {
                child_servers.push(item);
            }
        }

        let executed_hub_servers = self.run_server_applies(hub_servers).await;
        let mut hub_server_failure: Option<String> = None;
        let mut updated_hub_versions: HashMap<String, Option<String>> = HashMap::new();
        for (_, res) in &executed_hub_servers {
            match res.status {
                FleetApplyItemStatus::Updated | FleetApplyItemStatus::AlreadyCurrent => {
                    updated_hub_versions.insert(res.id.clone(), res.to_version.clone());
                }
                FleetApplyItemStatus::Failed | FleetApplyItemStatus::Skipped => {
                    if hub_server_failure.is_none() {
                        let why = res
                            .error
                            .clone()
                            .filter(|e| !e.trim().is_empty())
                            .unwrap_or_else(|| "hub update did not complete".to_owned());
                        hub_server_failure = Some(format!("Hub `{}` failed: {why}", res.host));
                    }
                }
            }
        }
        server_results.extend(executed_hub_servers);

        let mut allowed_child_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> =
            Vec::new();
        for (idx, entry, target) in child_servers {
            let block_reason = child_server_hub_block_reason(
                &entry,
                &hub_hosts,
                hub_server_failure.as_deref(),
                &snapshot.check_result.app_and_servers,
                &updated_hub_versions,
            );

            if let Some(reason) = block_reason {
                server_results.push((
                    idx,
                    FleetApplyItemResult {
                        id: entry.id,
                        host: entry.host,
                        target: server_kind_target_name(entry.kind).to_string(),
                        status: FleetApplyItemStatus::Skipped,
                        from_version: entry.current_version,
                        to_version: None,
                        open_codex_role: None,
                        error: Some(format!("skipped child server update: {reason}")),
                    },
                ));
            } else {
                allowed_child_servers.push((idx, entry, target));
            }
        }

        let executed_child_servers = self.run_server_applies(allowed_child_servers).await;
        server_results.extend(executed_child_servers);
        server_results.sort_by_key(|(idx, _)| *idx);
        let servers: Vec<FleetApplyItemResult> =
            server_results.into_iter().map(|(_, item)| item).collect();

        // 2. Apply selected provider CLIs in place with bounded concurrency.
        let mut provider_results = self.run_runtime_applies_indexed(provider_clis).await;
        provider_results.sort_by_key(|(idx, _)| *idx);
        let mut runtimes: Vec<FleetApplyItemResult> =
            provider_results.into_iter().map(|(_, item)| item).collect();
        runtimes.extend(pre_failed_runtimes);

        // 3. Apply selected OpenCodex runtimes with strict Home-before-Children ordering.
        opencodex_homes.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        opencodex_children.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        opencodex_standalone.sort_by(|a, b| a.0.id.cmp(&b.0.id));

        let mut home_failure: Option<String> = None;
        let had_selected_home = !opencodex_homes.is_empty();
        for (entry, target) in opencodex_homes {
            let outcome = if let Some(short_circuit) = check_runtime_entry_actionable(&entry) {
                short_circuit
            } else {
                self.execute_single_runtime_apply(&target, &entry).await
            };
            let done = matches!(
                outcome.status,
                FleetApplyItemStatus::Updated | FleetApplyItemStatus::AlreadyCurrent
            );
            if !done && home_failure.is_none() {
                let why = outcome
                    .error
                    .clone()
                    .filter(|e| !e.trim().is_empty())
                    .unwrap_or_else(|| "it gave no reason".to_owned());
                home_failure = Some(if outcome.status == FleetApplyItemStatus::Failed {
                    format!("Home failed on `{}`: {why}", entry.host)
                } else {
                    format!("Home on `{}` was not updated: {why}", entry.host)
                });
            }
            runtimes.push(outcome);
        }

        // Fail-closed: if Children are selected without a selected Home, verify a Home is
        // confirmed present and already up to date in the fleet snapshot before updating Children.
        if !had_selected_home && !opencodex_children.is_empty() {
            let known_homes: Vec<&FleetRuntimeUpdateEntry> = snapshot
                .check_result
                .runtimes
                .iter()
                .filter(|r| {
                    r.kind == FleetRuntimeKind::Opencodex
                        && r.open_codex_role == Some(OpenCodexRole::Home)
                })
                .collect();
            if known_homes.is_empty() {
                home_failure = Some(
                    "Home failed: OpenCodex Home is not a Pen-connected machine or did not answer; connect it with Pen (or name its SSH host) before updating Children"
                        .to_string(),
                );
            } else if let Some(outdated_home) = known_homes
                .iter()
                .find(|h| h.update_available || h.available_version.is_none())
            {
                home_failure = Some(format!(
                    "Home failed: OpenCodex Home '{}' is not confirmed up to date and must update before Children",
                    outdated_home.host
                ));
            }
        }

        if let Some(ref err) = home_failure {
            // Fail-closed: never update any OpenCodex Child when Home failed, is missing, or is outdated.
            for (entry, _target) in opencodex_children {
                runtimes.push(FleetApplyItemResult {
                    id: entry.id,
                    host: entry.host,
                    target: entry.runtime,
                    status: FleetApplyItemStatus::Skipped,
                    from_version: entry.current_version,
                    to_version: None,
                    open_codex_role: Some(OpenCodexRole::Child),
                    error: Some(format!("skipped OpenCodex Child update because {err}")),
                });
            }
        } else if !opencodex_children.is_empty() {
            let mut actionable_children = Vec::new();
            for (idx, (entry, target)) in opencodex_children.into_iter().enumerate() {
                if let Some(short_circuit) = check_runtime_entry_actionable(&entry) {
                    runtimes.push(short_circuit);
                } else {
                    actionable_children.push((idx, entry, target));
                }
            }
            let mut child_results = self.run_runtime_applies_indexed(actionable_children).await;
            child_results.sort_by_key(|(idx, _)| *idx);
            runtimes.extend(child_results.into_iter().map(|(_, item)| item));
        }

        if !opencodex_standalone.is_empty() {
            let indexed_standalone: Vec<(usize, FleetRuntimeUpdateEntry, FleetTarget)> =
                opencodex_standalone
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (entry, target))| (idx, entry, target))
                    .collect();
            let mut standalone_results = self.run_runtime_applies_indexed(indexed_standalone).await;
            standalone_results.sort_by_key(|(idx, _)| *idx);
            runtimes.extend(standalone_results.into_iter().map(|(_, item)| item));
        }

        runtimes.extend(unknown_runtime_results);

        let mut succeeded: u32 = 0;
        let mut failed: u32 = 0;
        let mut skipped: u32 = 0;
        for item in servers.iter().chain(runtimes.iter()) {
            match item.status {
                FleetApplyItemStatus::Updated | FleetApplyItemStatus::AlreadyCurrent => {
                    succeeded = succeeded.saturating_add(1);
                }
                FleetApplyItemStatus::Failed => {
                    failed = failed.saturating_add(1);
                }
                FleetApplyItemStatus::Skipped => {
                    skipped = skipped.saturating_add(1);
                }
            }
        }

        // Finished probes describe the fleet before this apply: drop them so the next check (the dialog,
        // the badge) probes again instead of showing an update that was just installed. Running probes stay.
        self.probes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, probe| probe.outcome.is_none());

        FleetUpdateApplyResult {
            // Policy invariant: the coordinator always enforces Home-before-Children ordering.
            open_codex_order_enforced: true,
            servers,
            runtimes,
            succeeded,
            failed,
            skipped,
        }
    }

    /// Synchronizes OpenCodex's current model catalog into Codex config on the Home machine
    /// first and then on each Child machine.
    ///
    /// Fail-closed: if the Home sync fails, Child machines are NOT synced with stale models and
    /// are recorded in `failed_hosts` with an explicit error referencing the Home failure.
    /// `models_loaded` reports the peak catalog size loaded across synced hosts (avoiding
    /// double-counting the same catalog across Home and Children).
    pub async fn opencodex_sync(&self, hosts: Option<Vec<String>>) -> OpenCodexSyncResult {
        let _flight = self.sync_flight.lock().await;
        let filter_slice = hosts.as_deref().filter(|h| !h.is_empty());
        let discovered = self.backend.discover_targets(filter_slice).await;
        let targets = filter_targets(deduplicate_targets(discovered), filter_slice);

        let sem = Arc::new(Semaphore::new(self.config.effective_max_concurrency()));
        let mut probe_set: JoinSet<(FleetTarget, Result<Vec<RuntimeProbeSnapshot>, String>)> =
            JoinSet::new();

        for target in targets {
            let backend = Arc::clone(&self.backend);
            let sem = Arc::clone(&sem);
            let per_host_timeout = self.config.per_host_timeout;
            probe_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return (
                        target,
                        Err("fleet sync concurrency limiter closed".to_string()),
                    );
                };
                let probed =
                    match tokio::time::timeout(per_host_timeout, backend.probe_runtimes(&target))
                        .await
                    {
                        Ok(res) => res,
                        Err(_) => Err(format!(
                            "runtime probe timed out after {}s",
                            per_host_timeout.as_secs()
                        )),
                    };
                (target, probed)
            });
        }

        let mut homes: Vec<FleetTarget> = Vec::new();
        let mut children: Vec<FleetTarget> = Vec::new();
        let mut probe_failures: Vec<OpenCodexHostSyncFailure> = Vec::new();

        while let Some(joined) = probe_set.join_next().await {
            match joined {
                Ok((target, Ok(snapshots))) => {
                    let role = snapshots
                        .iter()
                        .find(|s| {
                            s.kind == FleetRuntimeKind::Opencodex
                                || s.runtime.eq_ignore_ascii_case(OPENCODEX_RUNTIME)
                        })
                        .and_then(|s| s.open_codex_role);
                    match role {
                        Some(OpenCodexRole::Home) => homes.push(target),
                        Some(OpenCodexRole::Child) => children.push(target),
                        None => {}
                    }
                }
                Ok((target, Err(err))) => {
                    tracing::warn!(
                        host = %target.host,
                        error = %err,
                        "opencodex_sync failed probing target"
                    );
                    probe_failures.push(OpenCodexHostSyncFailure {
                        link_mismatch: None,
                        host: target.host,
                        role: None,
                        error: format!("runtime probe failed: {err}"),
                    });
                }
                Err(join_err) => {
                    tracing::warn!(
                        error = %join_err,
                        "opencodex_sync runtime probe task aborted"
                    );
                }
            }
        }

        sort_targets_deterministically(&mut homes);
        sort_targets_deterministically(&mut children);

        if homes.is_empty() && children.is_empty() {
            probe_failures.sort_by(|a, b| a.host.cmp(&b.host));
            return OpenCodexSyncResult {
                deferred_hosts: Vec::new(),
                unknown_hosts: Vec::new(),
                home_host: None,
                synced_hosts: Vec::new(),
                failed_hosts: probe_failures,
                models_loaded: 0,
            };
        }

        let home_host = homes.first().map(|t| t.host.clone());
        let mut synced_hosts: Vec<String> = Vec::new();
        let mut failed_hosts: Vec<OpenCodexHostSyncFailure> = probe_failures;
        let mut deferred_hosts = Vec::new();
        let mut unknown_hosts = Vec::new();
        let mut models_loaded: u32 = 0;
        let mut home_failure: Option<String> = None;

        // 1. Sync Home strictly BEFORE any Child starts.
        // Fail-closed: if Children exist without a confirmed reachable Home, refuse to sync
        // Children with potentially stale models.
        if homes.is_empty() && !children.is_empty() {
            let detail = if failed_hosts.is_empty() {
                "OpenCodex Home is not a Pen-connected machine; connect it with Pen or name its SSH host".to_string()
            } else {
                let probe_summary: Vec<String> = failed_hosts
                    .iter()
                    .map(|f| format!("{}: {}", f.host, f.error))
                    .collect();
                format!(
                    "OpenCodex Home could not be confirmed ({})",
                    probe_summary.join("; ")
                )
            };
            home_failure = Some(detail);
        }

        // The Home whose links name the Children (P1-03.1).
        let link_home = homes.first().cloned();
        for home in homes {
            let outcome = tokio::time::timeout(
                self.config.sync_timeout,
                self.backend.sync_opencodex(&home, OpenCodexRole::Home),
            )
            .await;
            match outcome {
                Ok(Ok(count)) => {
                    synced_hosts.push(home.host);
                    models_loaded = models_loaded.max(count);
                }
                Ok(Err(err)) => {
                    if home_failure.is_none() {
                        home_failure = Some(err.clone());
                    }
                    failed_hosts.push(OpenCodexHostSyncFailure {
                        link_mismatch: None,
                        host: home.host,
                        role: Some(OpenCodexRole::Home),
                        error: err,
                    });
                }
                Err(_) => {
                    let err = format!(
                        "OpenCodex Home sync timed out after {}s",
                        self.config.sync_timeout.as_secs()
                    );
                    if home_failure.is_none() {
                        home_failure = Some(err.clone());
                    }
                    failed_hosts.push(OpenCodexHostSyncFailure {
                        link_mismatch: None,
                        host: home.host,
                        role: Some(OpenCodexRole::Home),
                        error: err,
                    });
                }
            }
        }

        // 2. Fail-closed if Home failed; otherwise sync Children with bounded concurrency.
        if let Some(ref err) = home_failure {
            for child in children {
                failed_hosts.push(OpenCodexHostSyncFailure {
                    link_mismatch: None,
                    host: child.host,
                    role: Some(OpenCodexRole::Child),
                    error: format!("skipped because OpenCodex Home sync failed: {err}"),
                });
            }
        } else if !children.is_empty() {
            // P1-03.1: a Child syncs only through its own GOAT host, which holds its work for the whole sync and binds
            // the sync to this Home's link to it. Never `ocx sync` run here on its behalf.
            let links = match &link_home {
                Some(home) => self.backend.home_link_status(home).await,
                None => Err("no OpenCodex Home".to_owned()),
            };
            let syncer = self.child_syncer.get().cloned();
            // All Children at once: each is one Pen request here and the work runs on the Child, so the whole phase
            // ends within one Child's deadline (the web waits a little longer than that).
            let links = Arc::new(links);
            let mut child_set: JoinSet<(usize, super::opencodex_child_sync::ChildResult)> =
                JoinSet::new();
            let hosts: Vec<String> = children.iter().map(|c| c.host.clone()).collect();
            for (idx, child) in children.into_iter().enumerate() {
                let links = Arc::clone(&links);
                let syncer = syncer.clone();
                child_set.spawn(async move {
                    let result =
                        super::opencodex_child_sync::sync_child(&child, &links, syncer.as_deref())
                            .await;
                    (idx, result)
                });
            }
            let mut child_outcomes = Vec::new();
            while let Some(joined) = child_set.join_next().await {
                match joined {
                    Ok(item) => child_outcomes.push(item),
                    Err(join_err) => {
                        tracing::warn!(error = %join_err, "opencodex child sync task aborted");
                    }
                }
            }
            // A task that ended without a result may have sent its request: that Child's outcome is unknown.
            for (idx, host) in hosts.into_iter().enumerate() {
                if !child_outcomes.iter().any(|(i, _)| *i == idx) {
                    child_outcomes.push((
                        idx,
                        super::opencodex_child_sync::ChildResult::Unknown(
                            goat2_contracts::OpenCodexHostSyncUnknown {
                                host,
                                cause: goat2_contracts::OpenCodexSyncUnknownCauseKnown::StreamLost
                                    .into(),
                            },
                        ),
                    ));
                }
            }
            child_outcomes.sort_by_key(|(idx, _)| *idx);
            for (_, result) in child_outcomes {
                use super::opencodex_child_sync::ChildResult;
                match result {
                    ChildResult::Synced {
                        host,
                        models_loaded: count,
                    } => {
                        synced_hosts.push(host);
                        models_loaded = models_loaded.max(count);
                    }
                    ChildResult::Deferred(deferral) => deferred_hosts.push(deferral),
                    ChildResult::Failed(failure) => failed_hosts.push(failure),
                    ChildResult::Unknown(unknown) => unknown_hosts.push(unknown),
                }
            }
        }

        OpenCodexSyncResult {
            deferred_hosts,
            unknown_hosts,
            home_host,
            synced_hosts,
            failed_hosts,
            models_loaded,
        }
    }

    async fn ensure_snapshot_for_ids(
        &self,
        server_ids: &[String],
        runtime_ids: &[String],
    ) -> CachedFleetSnapshot {
        if let Some(cached) = self.read_cache() {
            let all_servers_known = server_ids
                .iter()
                .all(|id| resolve_server_entry(&cached, id).is_some());
            let all_runtimes_known = runtime_ids
                .iter()
                .all(|id| resolve_runtime_entry(&cached, id).is_some());
            if all_servers_known && all_runtimes_known {
                return cached;
            }
        }

        let _ = self.check(true, None).await;
        self.read_cache().unwrap_or_else(|| CachedFleetSnapshot {
            check_result: FleetUpdateCheckResult {
                checked_at: crate::util::now_rfc3339(),
                checking_more: false,
                app_and_servers: Vec::new(),
                runtimes: Vec::new(),
                timed_out_hosts: Vec::new(),
                errors: Vec::new(),
                auto_update: Vec::new(),
            },
            server_targets: HashMap::new(),
            runtime_targets: HashMap::new(),
        })
    }

    async fn run_server_applies(
        &self,
        items: Vec<(usize, FleetServerUpdateEntry, FleetTarget)>,
    ) -> Vec<(usize, FleetApplyItemResult)> {
        if items.is_empty() {
            return Vec::new();
        }
        let sem = Arc::new(Semaphore::new(self.config.effective_max_concurrency()));
        let mut join_set: JoinSet<(usize, FleetApplyItemResult)> = JoinSet::new();

        for (idx, entry, target) in items {
            let backend = Arc::clone(&self.backend);
            let sem = Arc::clone(&sem);
            let apply_timeout = self.config.apply_timeout;
            join_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return (
                        idx,
                        failed_server_result(&entry, "fleet apply limiter closed".to_string()),
                    );
                };
                let result = match tokio::time::timeout(
                    apply_timeout,
                    backend.apply_server_update(&target, &entry),
                )
                .await
                {
                    Ok(Ok(outcome)) => server_outcome_to_result(&entry, outcome),
                    Ok(Err(err)) => failed_server_result(&entry, err),
                    Err(_) => failed_server_result(
                        &entry,
                        format!("server update timed out after {}s", apply_timeout.as_secs()),
                    ),
                };
                (idx, result)
            });
        }

        let mut out = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(item) => out.push(item),
                Err(join_err) => {
                    out.push((
                        usize::MAX,
                        FleetApplyItemResult {
                            id: "server-task".to_string(),
                            host: "fleet".to_string(),
                            target: "server".to_string(),
                            status: FleetApplyItemStatus::Failed,
                            from_version: None,
                            to_version: None,
                            open_codex_role: None,
                            error: Some(format!("server apply task aborted: {join_err}")),
                        },
                    ));
                }
            }
        }
        out
    }

    async fn run_runtime_applies_indexed(
        &self,
        items: Vec<(usize, FleetRuntimeUpdateEntry, FleetTarget)>,
    ) -> Vec<(usize, FleetApplyItemResult)> {
        if items.is_empty() {
            return Vec::new();
        }
        let sem = Arc::new(Semaphore::new(self.config.effective_max_concurrency()));
        let mut join_set: JoinSet<(usize, FleetApplyItemResult)> = JoinSet::new();

        for (idx, entry, target) in items {
            let backend = Arc::clone(&self.backend);
            let sem = Arc::clone(&sem);
            let apply_timeout = self.config.apply_timeout;
            join_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return (
                        idx,
                        failed_runtime_result(&entry, "fleet apply limiter closed".to_string()),
                    );
                };
                let result = execute_runtime_apply_with_timeout(
                    backend.as_ref(),
                    &target,
                    &entry,
                    apply_timeout,
                )
                .await;
                (idx, result)
            });
        }

        let mut out = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(item) => out.push(item),
                Err(join_err) => {
                    out.push((
                        usize::MAX,
                        FleetApplyItemResult {
                            id: "runtime-task".to_string(),
                            host: "fleet".to_string(),
                            target: "runtime".to_string(),
                            status: FleetApplyItemStatus::Failed,
                            from_version: None,
                            to_version: None,
                            open_codex_role: None,
                            error: Some(format!("runtime apply task aborted: {join_err}")),
                        },
                    ));
                }
            }
        }
        out
    }

    async fn execute_single_runtime_apply(
        &self,
        target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> FleetApplyItemResult {
        execute_runtime_apply_with_timeout(
            self.backend.as_ref(),
            target,
            entry,
            self.config.apply_timeout,
        )
        .await
    }
}

async fn execute_runtime_apply_with_timeout(
    backend: &dyn FleetBackend,
    target: &FleetTarget,
    entry: &FleetRuntimeUpdateEntry,
    apply_timeout: Duration,
) -> FleetApplyItemResult {
    match tokio::time::timeout(apply_timeout, backend.apply_runtime_update(target, entry)).await {
        Ok(Ok(outcome)) => runtime_outcome_to_result(entry, outcome),
        Ok(Err(err)) => failed_runtime_result(entry, err),
        Err(_) => failed_runtime_result(
            entry,
            format!(
                "runtime update timed out after {}s",
                apply_timeout.as_secs()
            ),
        ),
    }
}

/// One machine's check: a Pen member through its own report when this host can ask it (#4264),
/// anything else (this machine, an SSH host) through the backend's probes.
async fn probe_target(
    backend: &dyn FleetBackend,
    reader: Option<&dyn super::fleet_member::MemberReader>,
    target: &FleetTarget,
    include_runtimes: bool,
    timing: super::fleet_member::MemberTiming,
) -> TargetProbeOutcome {
    match reader {
        Some(reader) if !target.is_local => {
            super::fleet_member::probe_member(backend, reader, target, include_runtimes, timing)
                .await
        }
        _ => probe_single_target(backend, target, include_runtimes).await,
    }
}

pub(super) async fn probe_single_target(
    backend: &dyn FleetBackend,
    target: &FleetTarget,
    include_runtimes: bool,
) -> TargetProbeOutcome {
    let mut errors = Vec::new();
    let mut servers = Vec::new();
    let mut runtimes = Vec::new();

    if include_runtimes {
        let (server_res, runtime_res) =
            tokio::join!(backend.probe_server(target), backend.probe_runtimes(target));
        if !target.is_local
            && let Err(err) = &server_res
        {
            return TargetProbeOutcome::Completed {
                target: target.clone(),
                servers,
                runtimes,
                errors: vec![FleetHostError {
                    host: target.host.clone(),
                    error: err.clone(),
                    reason: None,
                }],
                partial: false,
            };
        }
        match server_res {
            Ok(snaps) => {
                for snap in snaps {
                    servers.push(build_server_entry(target, snap));
                }
            }
            Err(err) => errors.push(FleetHostError {
                host: target.host.clone(),
                error: err,
                reason: None,
            }),
        }
        match runtime_res {
            Ok(snaps) => {
                for snap in snaps {
                    runtimes.push(build_runtime_entry(target, snap));
                }
            }
            Err(err) => errors.push(FleetHostError {
                host: target.host.clone(),
                error: err,
                reason: None,
            }),
        }
    } else {
        match backend.probe_server(target).await {
            Ok(snaps) => {
                for snap in snaps {
                    servers.push(build_server_entry(target, snap));
                }
            }
            Err(err) => errors.push(FleetHostError {
                host: target.host.clone(),
                error: err,
                reason: None,
            }),
        }
    }

    TargetProbeOutcome::Completed {
        target: target.clone(),
        servers,
        runtimes,
        errors,
        partial: false,
    }
}

fn build_server_entry(target: &FleetTarget, snap: ServerProbeSnapshot) -> FleetServerUpdateEntry {
    let id = server_entry_id(target, snap.kind);
    let platform = if snap.platform.trim().is_empty() {
        target.platform.clone()
    } else {
        snap.platform
    };
    let update_available = is_update_available(
        snap.current_version.as_deref(),
        snap.available_version.as_deref(),
    );
    FleetServerUpdateEntry {
        id,
        host: target.host.clone(),
        machine_label: target.machine_label.clone(),
        platform,
        is_local: target.is_local,
        kind: snap.kind,
        current_version: snap.current_version,
        available_version: snap.available_version,
        update_available,
        selectable: snap.selectable,
        reason: snap.reason,
    }
}

fn build_runtime_entry(
    target: &FleetTarget,
    snap: RuntimeProbeSnapshot,
) -> FleetRuntimeUpdateEntry {
    let id = format!("{}:{}", target.id, snap.runtime);
    let update_available = runtime_update_available(
        snap.current_version.as_deref(),
        snap.available_version.as_deref(),
    );
    FleetRuntimeUpdateEntry {
        id,
        host: target.host.clone(),
        machine_label: target.machine_label.clone(),
        runtime: snap.runtime,
        kind: snap.kind,
        open_codex_role: snap.open_codex_role,
        current_version: snap.current_version,
        available_version: snap.available_version,
        update_available,
        selectable: snap.selectable,
        reason: snap.reason,
    }
}

pub(super) fn server_entry_id(target: &FleetTarget, kind: FleetServerKind) -> String {
    let prefix = if target.is_local {
        "local"
    } else {
        target.id.as_str()
    };
    match kind {
        FleetServerKind::DesktopApp => format!("{prefix}:desktop"),
        FleetServerKind::HostServer => format!("{prefix}:server"),
    }
}

fn server_kind_rank(kind: FleetServerKind) -> u8 {
    match kind {
        FleetServerKind::DesktopApp => 0,
        FleetServerKind::HostServer => 1,
    }
}

fn server_kind_target_name(kind: FleetServerKind) -> &'static str {
    match kind {
        FleetServerKind::DesktopApp => "desktop",
        FleetServerKind::HostServer => "server",
    }
}

fn is_update_available(current: Option<&str>, available: Option<&str>) -> bool {
    let Some(avail) = available.and_then(normalize_version_tag) else {
        return false;
    };
    // An older GOAT 2 release tag is never an update (rollback; release_source::refuse_rollback).
    if let (Some(curr), Some(avail)) = (current, available)
        && crate::update::release_source::refuse_rollback(avail.trim(), curr.trim()).is_err()
    {
        return false;
    }
    match current.and_then(normalize_version_tag) {
        Some(curr) => curr != avail,
        None => true,
    }
}

fn normalize_version_tag(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.strip_prefix('v').unwrap_or(trimmed))
}

fn child_server_hub_block_reason(
    entry: &FleetServerUpdateEntry,
    hub_hosts: &HashSet<String>,
    hub_server_failure: Option<&str>,
    app_and_servers: &[FleetServerUpdateEntry],
    updated_hub_versions: &HashMap<String, Option<String>>,
) -> Option<String> {
    if let Some(failure) = hub_server_failure {
        return Some(failure.to_owned());
    }
    if hub_hosts.is_empty() {
        return Some(format!(
            "Hub server status is unavailable; cannot update remote child `{}` before Hub",
            entry.host
        ));
    }
    let Some(child_target) = entry
        .available_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return Some("child target version unknown; cannot verify Hub-first ordering".to_owned());
    };
    let mut sorted_hubs: Vec<&String> = hub_hosts.iter().collect();
    sorted_hubs.sort();
    for hub_host in sorted_hubs {
        let hub_entries: Vec<&FleetServerUpdateEntry> = app_and_servers
            .iter()
            .filter(|s| &s.host == hub_host)
            .collect();
        if hub_entries.is_empty() {
            return Some(format!(
                "Hub `{hub_host}` server status is unavailable; update Hub to {child_target} first"
            ));
        }
        for hub_entry in hub_entries {
            let effective_ver = updated_hub_versions
                .get(&hub_entry.id)
                .and_then(|v| v.as_deref())
                .or(hub_entry.current_version.as_deref());
            let hub_ready = effective_ver
                .is_some_and(|v| goat2_fleet::auto_update::version_at_least(v, child_target));
            if !hub_ready {
                return Some(format!(
                    "Hub `{}` ({}) is on {} and must reach {} before updating child `{}`",
                    hub_entry.host,
                    server_kind_target_name(hub_entry.kind),
                    effective_ver.unwrap_or("unknown"),
                    child_target,
                    entry.host
                ));
            }
        }
    }
    None
}

fn check_server_entry_actionable(entry: &FleetServerUpdateEntry) -> Option<FleetApplyItemResult> {
    let available = entry
        .available_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    if !entry.selectable {
        if available.is_some()
            && !entry.update_available
            && entry.reason.as_deref() == Some("up_to_date")
        {
            return Some(server_outcome_to_result(
                entry,
                ApplyStepOutcome {
                    status: FleetApplyItemStatus::AlreadyCurrent,
                    from_version: entry.current_version.clone(),
                    to_version: entry.current_version.clone(),
                },
            ));
        }
        return Some(failed_server_result(
            entry,
            entry
                .reason
                .clone()
                .unwrap_or_else(|| "update target is not selectable".to_string()),
        ));
    }
    if available.is_none() {
        return Some(failed_server_result(
            entry,
            "latest server release version is unknown; cannot apply update".to_string(),
        ));
    }
    None
}

fn check_runtime_entry_actionable(entry: &FleetRuntimeUpdateEntry) -> Option<FleetApplyItemResult> {
    if !entry.selectable {
        if entry.available_version.is_some()
            && !entry.update_available
            && entry.reason.as_deref() == Some("up_to_date")
        {
            return Some(runtime_outcome_to_result(
                entry,
                ApplyStepOutcome {
                    status: FleetApplyItemStatus::AlreadyCurrent,
                    from_version: entry.current_version.clone(),
                    to_version: entry.current_version.clone(),
                },
            ));
        }
        return Some(failed_runtime_result(
            entry,
            entry
                .reason
                .clone()
                .unwrap_or_else(|| "runtime target is not selectable".to_string()),
        ));
    }
    if entry.available_version.is_none() {
        return Some(failed_runtime_result(
            entry,
            format!(
                "latest version for `{}` is unknown; cannot apply update",
                entry.runtime
            ),
        ));
    }
    None
}

fn server_outcome_to_result(
    entry: &FleetServerUpdateEntry,
    outcome: ApplyStepOutcome,
) -> FleetApplyItemResult {
    let to_version = outcome.to_version.or_else(|| match outcome.status {
        FleetApplyItemStatus::Updated => entry.available_version.clone(),
        FleetApplyItemStatus::AlreadyCurrent => entry.current_version.clone(),
        FleetApplyItemStatus::Skipped | FleetApplyItemStatus::Failed => None,
    });
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: server_kind_target_name(entry.kind).to_string(),
        status: outcome.status,
        from_version: outcome
            .from_version
            .or_else(|| entry.current_version.clone()),
        to_version,
        open_codex_role: None,
        error: None,
    }
}

fn runtime_outcome_to_result(
    entry: &FleetRuntimeUpdateEntry,
    outcome: ApplyStepOutcome,
) -> FleetApplyItemResult {
    // An update is reported only when the version moved (owner 2026-12-05: "X -> X Updated").
    if outcome.status == FleetApplyItemStatus::Updated
        && let (Some(from), Some(to)) = (
            outcome
                .from_version
                .as_deref()
                .or(entry.current_version.as_deref()),
            outcome.to_version.as_deref(),
        )
        && normalize_version_tag(from) == normalize_version_tag(to)
    {
        return failed_runtime_result(
            entry,
            format!(
                "the update finished, but {} still reports {to}",
                entry.runtime
            ),
        );
    }
    let to_version = outcome.to_version.or_else(|| match outcome.status {
        FleetApplyItemStatus::Updated => entry.available_version.clone(),
        FleetApplyItemStatus::AlreadyCurrent => entry.current_version.clone(),
        FleetApplyItemStatus::Skipped | FleetApplyItemStatus::Failed => None,
    });
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: entry.runtime.clone(),
        status: outcome.status,
        from_version: outcome
            .from_version
            .or_else(|| entry.current_version.clone()),
        to_version,
        open_codex_role: entry.open_codex_role,
        error: None,
    }
}

/// The part of a failed command's output kept in a fleet error (GOAT 1 #3262, P0-01.5): the
/// error reaches apply results (the UI) and the host log, so it is redacted and bounded here.
fn failure_detail(output: &str) -> String {
    crate::ssh::host_prepare::command_output_detail(output, None)
}

/// A failure's error as the dialog shows it: never empty.
fn nonempty_error(error: String) -> String {
    if error.trim().is_empty() {
        "the update failed without saying why".to_owned()
    } else {
        error
    }
}

fn failed_server_result(entry: &FleetServerUpdateEntry, error: String) -> FleetApplyItemResult {
    let error = nonempty_error(error);
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: server_kind_target_name(entry.kind).to_string(),
        status: FleetApplyItemStatus::Failed,
        from_version: entry.current_version.clone(),
        to_version: None,
        open_codex_role: None,
        error: Some(error),
    }
}

fn failed_runtime_result(entry: &FleetRuntimeUpdateEntry, error: String) -> FleetApplyItemResult {
    let error = nonempty_error(error);
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: entry.runtime.clone(),
        status: FleetApplyItemStatus::Failed,
        from_version: entry.current_version.clone(),
        to_version: None,
        open_codex_role: entry.open_codex_role,
        error: Some(error),
    }
}

fn unknown_target_result(requested_id: &str) -> FleetApplyItemResult {
    FleetApplyItemResult {
        id: requested_id.to_string(),
        host: requested_id.to_string(),
        target: requested_id.to_string(),
        status: FleetApplyItemStatus::Failed,
        from_version: None,
        to_version: None,
        open_codex_role: None,
        error: Some(format!("unknown update target: {requested_id}")),
    }
}

fn resolve_server_entry<'a>(
    snapshot: &'a CachedFleetSnapshot,
    requested_id: &str,
) -> Option<(&'a FleetServerUpdateEntry, &'a FleetTarget)> {
    // 1. Exact ID match (e.g. "local:desktop", "local:server", "<id>:server").
    if let Some(entry) = snapshot
        .check_result
        .app_and_servers
        .iter()
        .find(|e| e.id == requested_id)
        && let Some(target) = snapshot.server_targets.get(&entry.id)
    {
        return Some((entry, target));
    }

    // 2. Case-insensitive ID match.
    let trimmed = requested_id.trim();
    if let Some(entry) = snapshot
        .check_result
        .app_and_servers
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(trimmed))
        && let Some(target) = snapshot.server_targets.get(&entry.id)
    {
        return Some((entry, target));
    }

    // 3. Ergonomic bare `<target.id>`, `<target.host>`, or known alias match (prefer HostServer).
    let req_norm = normalize_alias(trimmed)?;
    let mut fallback: Option<(&FleetServerUpdateEntry, &FleetTarget)> = None;
    for entry in &snapshot.check_result.app_and_servers {
        let Some(target) = snapshot.server_targets.get(&entry.id) else {
            continue;
        };
        if target_alias_keys(target).contains(&req_norm) {
            if entry.kind == FleetServerKind::HostServer {
                return Some((entry, target));
            }
            if fallback.is_none() {
                fallback = Some((entry, target));
            }
        }
    }
    fallback
}

fn resolve_runtime_entry<'a>(
    snapshot: &'a CachedFleetSnapshot,
    requested_id: &str,
) -> Option<(&'a FleetRuntimeUpdateEntry, &'a FleetTarget)> {
    // 1. Exact ID match (e.g. "<target.id>:<runtime>").
    if let Some(entry) = snapshot
        .check_result
        .runtimes
        .iter()
        .find(|e| e.id == requested_id)
        && let Some(target) = snapshot.runtime_targets.get(&entry.id)
    {
        return Some((entry, target));
    }

    // 2. Case-insensitive ID match.
    let trimmed = requested_id.trim();
    if let Some(entry) = snapshot
        .check_result
        .runtimes
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(trimmed))
        && let Some(target) = snapshot.runtime_targets.get(&entry.id)
    {
        return Some((entry, target));
    }

    // 3. Alias-qualified `<host_or_alias>:<runtime>` fallback.
    let (host_part, runtime_part) = trimmed.rsplit_once(':')?;
    let host_norm = normalize_alias(host_part)?;
    let runtime_trimmed = runtime_part.trim();
    for entry in &snapshot.check_result.runtimes {
        if !entry.runtime.eq_ignore_ascii_case(runtime_trimmed) {
            continue;
        }
        let Some(target) = snapshot.runtime_targets.get(&entry.id) else {
            continue;
        };
        if target_alias_keys(target).contains(&host_norm) {
            return Some((entry, target));
        }
    }
    None
}

fn dedup_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

/// Collects all normalized identity aliases for a [`FleetTarget`], expanding `pen-<name>` variants
/// so a machine known through both Pen and SSH deduplicates cleanly.
fn target_alias_keys(target: &FleetTarget) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let raw_iter = [target.id.as_str(), target.host.as_str()]
        .into_iter()
        .chain(target.aliases.iter().map(String::as_str));
    for raw in raw_iter {
        if let Some(norm) = normalize_alias(raw) {
            if let Some(stripped) = norm.strip_prefix("pen-")
                && !stripped.is_empty()
            {
                keys.insert(stripped.to_owned());
            }
            keys.insert(norm);
        }
    }
    keys
}

fn merge_target_into(dst: &mut FleetTarget, src: FleetTarget) {
    if src.is_local && !dst.is_local {
        dst.is_local = true;
    }
    if (dst.platform.trim().is_empty() || dst.platform.eq_ignore_ascii_case("unknown"))
        && !src.platform.trim().is_empty()
        && !src.platform.eq_ignore_ascii_case("unknown")
    {
        dst.platform = src.platform;
    }
    if dst.machine_label.trim().is_empty() && !src.machine_label.trim().is_empty() {
        dst.machine_label = src.machine_label;
    }

    let mut alias_set: BTreeSet<String> = dst.aliases.iter().cloned().collect();
    alias_set.insert(src.id);
    alias_set.insert(src.host);
    for alias in src.aliases {
        if !alias.trim().is_empty() {
            alias_set.insert(alias);
        }
    }
    dst.aliases = alias_set.into_iter().collect();
}

fn sort_targets_deterministically(targets: &mut [FleetTarget]) {
    targets.sort_by(|a, b| {
        b.is_local
            .cmp(&a.is_local)
            .then_with(|| {
                a.machine_label
                    .to_ascii_lowercase()
                    .cmp(&b.machine_label.to_ascii_lowercase())
            })
            .then_with(|| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Deduplicates machines across Pen and SSH aliases using [`goat2_host_kit::alias::normalize_alias`]
/// across `id`, `host`, and `aliases`, returning local targets first followed by a deterministic
/// alphabetical ordering.
#[must_use]
pub fn deduplicate_targets(targets: Vec<FleetTarget>) -> Vec<FleetTarget> {
    // Process local targets first so local identity always wins when aliases overlap.
    let mut ordered = targets;
    ordered.sort_by_key(|t| !t.is_local);

    let mut merged: Vec<Option<FleetTarget>> = Vec::with_capacity(ordered.len());
    let mut alias_to_slot: HashMap<String, usize> = HashMap::new();

    for target in ordered {
        let keys = target_alias_keys(&target);
        if keys.is_empty() {
            continue;
        }
        let mut matched_slots: BTreeSet<usize> = BTreeSet::new();
        for key in &keys {
            if let Some(&slot) = alias_to_slot.get(key) {
                matched_slots.insert(slot);
            }
        }

        if let Some(&primary_slot) = matched_slots.first() {
            // Merge any additional transitively-matched slots into `primary_slot`.
            for &extra_slot in matched_slots.iter().skip(1) {
                if let Some(extra_target) = merged[extra_slot].take() {
                    let extra_keys = target_alias_keys(&extra_target);
                    if let Some(primary) = merged[primary_slot].as_mut() {
                        merge_target_into(primary, extra_target);
                    }
                    for key in extra_keys {
                        alias_to_slot.insert(key, primary_slot);
                    }
                }
            }
            if let Some(primary) = merged[primary_slot].as_mut() {
                merge_target_into(primary, target);
            }
            for key in keys {
                alias_to_slot.insert(key, primary_slot);
            }
        } else {
            let slot = merged.len();
            merged.push(Some(target));
            for key in keys {
                alias_to_slot.insert(key, slot);
            }
        }
    }

    let mut result: Vec<FleetTarget> = merged.into_iter().flatten().collect();
    sort_targets_deterministically(&mut result);
    result
}

fn filter_targets(targets: Vec<FleetTarget>, hosts_filter: Option<&[String]>) -> Vec<FleetTarget> {
    let Some(filter) = hosts_filter.filter(|f| !f.is_empty()) else {
        return targets;
    };
    let named = named_host_keys(filter);
    let keep = |t: &FleetTarget| target_alias_keys(t).iter().any(|k| named.contains(k));
    targets.into_iter().filter(keep).collect()
}

/// Normalized keys for the hosts a caller named, with `pen-<name>` also matching `<name>`.
fn named_host_keys(filter: &[String]) -> HashSet<String> {
    let norms = filter.iter().filter_map(|raw| normalize_alias(raw));
    norms
        .flat_map(|norm| {
            let stripped = norm.strip_prefix("pen-").filter(|s| !s.is_empty());
            let stripped = stripped.map(str::to_owned);
            stripped.into_iter().chain([norm])
        })
        .collect()
}

// ============================================================================
// Live host-backed implementation (`LiveFleetBackend`)
// ============================================================================

/// Validates an SSH host alias before passing it to `ssh`.
///
/// Rejects empty strings, leading `-` (SSH option injection), wildcards, whitespace, and shell
/// metacharacters.
#[must_use]
pub fn is_valid_ssh_host_alias(alias: &str) -> bool {
    if alias.is_empty() || alias.len() > 255 || alias.starts_with('-') {
        return false;
    }
    alias
        .bytes()
        .all(|b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-' | b':' | b'@' | b'%'))
}

/// Extracts concrete SSH host aliases from `~/.ssh/config` content, skipping wildcard patterns
/// (`*`, `?`, `!`) and any alias failing [`is_valid_ssh_host_alias`].
#[must_use]
pub fn parse_ssh_config_hosts(contents: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw_line in contents.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((keyword, rest)) = split_ssh_config_directive(line) else {
            continue;
        };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for token in rest.split_whitespace() {
            let candidate = token.trim_matches('"');
            if candidate.contains('*') || candidate.contains('?') || candidate.starts_with('!') {
                continue;
            }
            if !is_valid_ssh_host_alias(candidate) {
                continue;
            }
            if let Some(norm) = normalize_alias(candidate)
                && seen.insert(norm)
            {
                out.push(candidate.to_owned());
            }
        }
    }
    out
}

fn split_ssh_config_directive(line: &str) -> Option<(&str, &str)> {
    let split_idx = line.find(|c: char| c.is_ascii_whitespace() || c == '=')?;
    let keyword = line[..split_idx].trim();
    let rest = line[split_idx + 1..].trim_start_matches([' ', '\t', '=']);
    if keyword.is_empty() || rest.is_empty() {
        return None;
    }
    Some((keyword, rest))
}

/// Parses an [`OpenCodexRole`] from JSON output of `ocx link status --json` or `ocx status --json`.
#[must_use]
pub fn parse_opencodex_role_from_json(raw: &str) -> Option<OpenCodexRole> {
    let value: serde_json::Value = serde_json::from_str(raw.trim()).ok()?;
    let role_str = value
        .get("link")
        .and_then(|link| link.get("role"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| value.get("role").and_then(serde_json::Value::as_str))
        .or_else(|| {
            value
                .get("runtime")
                .and_then(|rt| rt.get("role"))
                .and_then(serde_json::Value::as_str)
        })?;
    match role_str.trim().to_ascii_lowercase().as_str() {
        "home" | "hub" => Some(OpenCodexRole::Home),
        "child" | "client" => Some(OpenCodexRole::Child),
        _ => None,
    }
}

/// What a machine's OpenCodex said about its Home/Child role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleRead {
    Role(OpenCodexRole),
    /// It answered its link status with no role: neither a Home nor a Child.
    Standalone,
    /// It could not be asked or its answer could not be read: it may be a Child.
    Unknown(String),
}

impl RoleRead {
    #[must_use]
    pub fn role(&self) -> Option<OpenCodexRole> {
        match self {
            Self::Role(role) => Some(*role),
            _ => None,
        }
    }
}

/// Reads `ocx link status --json` (or `ocx status --json`): a known role, a confirmed standalone
/// machine (a JSON object with no role anywhere), or unknown, which callers treat as "may be a
/// Child" and refuse.
#[must_use]
pub fn read_opencodex_role(exit_ok: bool, stdout: &str) -> RoleRead {
    if !exit_ok {
        return RoleRead::Unknown("its link status command failed".into());
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout.trim()) else {
        return RoleRead::Unknown("its link status was not JSON".into());
    };
    if !value.is_object() {
        return RoleRead::Unknown("its link status was not a JSON object".into());
    }
    let found = [
        value.get("link").and_then(|l| l.get("role")),
        value.get("role"),
        value.get("runtime").and_then(|r| r.get("role")),
    ]
    .into_iter()
    .flatten()
    .find(|v| !v.is_null());
    match found {
        None => RoleRead::Standalone,
        Some(role) => {
            match parse_opencodex_role_from_json(&serde_json::json!({ "role": role }).to_string()) {
                Some(role) => RoleRead::Role(role),
                None => RoleRead::Unknown(format!(
                    "it reported the role {}",
                    crate::ssh::host_prepare::command_output_text(&role.to_string(), None, 64)
                )),
            }
        }
    }
}

/// Parses the number of loaded models from `ocx sync --json` or plain-text `ocx sync` output.
#[must_use]
pub fn parse_opencodex_sync_models_count(raw: &str) -> u32 {
    let trimmed = raw.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(n) = value
            .get("modelsLoaded")
            .or_else(|| value.get("models_loaded"))
            .or_else(|| value.get("count"))
            .and_then(serde_json::Value::as_u64)
        {
            return u32::try_from(n).unwrap_or(u32::MAX);
        }
        if let Some(arr) = value.get("models").and_then(serde_json::Value::as_array) {
            return u32::try_from(arr.len()).unwrap_or(u32::MAX);
        }
    }
    // Fallback text scan: look for `<number> model(s)`.
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for window in tokens.windows(2) {
        let word = window[1]
            .trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_ascii_lowercase();
        if (word == "model" || word == "models")
            && let Ok(n) = window[0].parse::<u32>()
        {
            return n;
        }
    }
    0
}

fn current_platform_string() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

fn normalize_uname_platform(uname_s: &str, uname_m: &str) -> String {
    let os_norm = uname_s.trim().to_ascii_lowercase();
    let os = match os_norm.as_str() {
        "darwin" => "darwin",
        "linux" => "linux",
        "windows" | "mingw64_nt" | "msys_nt" => "windows",
        "" => return "unknown".to_string(),
        other => return format!("{other}-unknown"),
    };
    let arch_norm = uname_m.trim().to_ascii_lowercase();
    let arch = match arch_norm.as_str() {
        "x86_64" | "amd64" => "x64",
        "arm64" | "aarch64" => "arm64",
        "" => "unknown",
        other => other,
    };
    format!("{os}-{arch}")
}

fn parse_answering_host_status(raw: &str) -> Result<Option<String>, ()> {
    let status: serde_json::Value = serde_json::from_str(raw).map_err(|_| ())?;
    if status.get("running").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(());
    }
    Ok(status
        .get("version")
        .and_then(serde_json::Value::as_str)
        .and_then(extract_version_token))
}

/// A version read from a command's output, redacted and bounded: probe snapshots keep it.
fn extract_version_token(raw: &str) -> Option<String> {
    extract_version_text(raw)
        .map(|v| crate::ssh::host_prepare::command_output_text(&v, None, MAX_VERSION_TEXT_BYTES))
}

/// Most bytes of a version a probe keeps.
const MAX_VERSION_TEXT_BYTES: usize = 128;

fn extract_version_text(raw: &str) -> Option<String> {
    let first_line = raw.lines().find(|l| !l.trim().is_empty())?.trim();
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(first_line)
        && let Some(v) = json.get("version").and_then(serde_json::Value::as_str)
    {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    for token in first_line.split_whitespace() {
        let cleaned = token.trim_matches([',', ';', '(', ')']);
        let stripped = cleaned.strip_prefix('v').unwrap_or(cleaned);
        if stripped.chars().next().is_some_and(|c| c.is_ascii_digit()) && stripped.contains('.') {
            return Some(stripped.to_owned());
        }
    }
    Some(first_line.to_owned())
}

const DEFAULT_NPM_REGISTRY_BASE_URL: &str = "https://registry.npmjs.org";
/// Reads a latest version out of a feed's response body.
type VersionParser = fn(&[u8]) -> Option<String>;
const VERSION_FETCH_TIMEOUT: Duration = Duration::from_secs(4);
const VERSION_CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_VERSION_RESPONSE_BYTES: usize = 64 * 1024;

fn is_valid_version_string(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed != "."
        && trimmed != ".."
        && trimmed.len() <= 128
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn extract_json_version_field(value: &serde_json::Value) -> Option<String> {
    for key in [
        "latestVersion",
        "targetVersion",
        "availableVersion",
        "version",
        "latest",
        "tag",
    ] {
        if let Some(raw) = value.get(key).and_then(serde_json::Value::as_str) {
            let trimmed = raw.trim();
            if is_valid_version_string(trimmed) {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

async fn fetch_bounded_text(url: &url::Url, timeout: Duration) -> Option<(u16, Vec<u8>)> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .redirect(crate::update::release_source::redirect_policy())
        .user_agent("goat2-host-fleet-updater")
        .build()
        .ok()?;
    let mut resp = client.get(url.clone()).send().await.ok()?;
    let status = resp.status().as_u16();
    if let Some(len) = resp.content_length()
        && len > MAX_VERSION_RESPONSE_BYTES as u64
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if body.len().saturating_add(chunk.len()) > MAX_VERSION_RESPONSE_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some((status, body))
}

/// One bound Pen 2 member, dialed as `<pen_proto>-<name>` (`<nodeId>` when unnamed): the hosts
/// `goat2-pen ssh-config` writes (pen/internal/state/names.go SSHAlias), never v1 Pen's `pen-<name>`,
/// which stays an alias so callers naming that form still match.
#[must_use]
pub fn pen_member_target(
    pen_proto: &str,
    node_id: &str,
    device_id: &str,
    name: &str,
) -> FleetTarget {
    let name = name.trim();
    let member = if name.is_empty() { node_id } else { name };
    let host = format!("{pen_proto}-{member}");
    let aliases = [
        format!("pen-{node_id}"),
        format!("pen-{member}"),
        format!("{pen_proto}-{node_id}"),
    ];
    let ids = [device_id, node_id, name, &host].map(str::to_owned);
    FleetTarget {
        id: device_id.to_owned(),
        machine_label: if name.is_empty() { device_id } else { name }.to_owned(),
        is_local: false,
        platform: "unknown".to_owned(),
        aliases: ids
            .into_iter()
            .chain(aliases)
            .filter(|a| !a.is_empty())
            .collect(),
        host,
    }
}

/// A runtime row on a machine: (target id, row runtime).
type RowKey = (String, String);

/// Real host-backed [`FleetBackend`]: this machine, Pen mesh members, and SSH hosts a caller names.
pub struct LiveFleetBackend {
    local_host_label: String,
    local_version: String,
    release_base_url: Option<String>,
    npm_registry_base_url: String,
    opencodex_latest_url: String,
    agy_manifest_base_url: String,
    remote_peers: RemotePeersFn,
    ssh_config_path: Option<PathBuf>,
    /// This host's GOAT 2 desktop app bundle, reported as the local desktop row when installed.
    desktop_app_path: Option<PathBuf>,
    /// This host's data dir, holding the runtime-locations record its serving host writes.
    data_dir: Option<PathBuf>,
    /// HOME the runtime probe and updates see (tests only).
    runtime_home: Option<PathBuf>,
    /// Folders searched for OpenCodex.app; None: /Applications and ~/Applications (tests only).
    runtime_app_dirs: Option<Vec<PathBuf>>,
    /// This machine's runtimes are found and updated the Windows way (runtime_install_windows):
    /// on Windows, and in tests that run that path with fake binaries on any machine.
    windows_runtimes: bool,
    /// PATH and PATHEXT the Windows probe uses instead of the host's (tests only).
    windows_path: Option<(std::ffi::OsString, Option<std::ffi::OsString>)>,
    /// Each checked runtime row's install identity and version, by (target id, row): an update
    /// runs only against the install that was checked (NEVER locked across `.await`).
    checked_installs: Mutex<HashMap<RowKey, (Option<String>, String)>>,
    /// Installs whose update command is still running after GOAT stopped waiting for it.
    running_updates: Arc<Mutex<HashSet<RowKey>>>,
    /// How long an update waits for its command before reporting it as still running; below the
    /// coordinator's apply_timeout (300 s) so the result says so instead of a bare timeout.
    update_wait: Duration,
    command_timeout: Duration,
    /// Short-held cache for resolved upstream latest versions (NEVER locked across `.await`).
    version_cache: Mutex<HashMap<String, (std::time::Instant, Option<String>)>>,
}

impl LiveFleetBackend {
    /// Creates a new [`LiveFleetBackend`].
    #[must_use]
    pub fn new(
        local_host_label: impl Into<String>,
        local_version: impl Into<String>,
        release_base_url: Option<String>,
        remote_peers: RemotePeersFn,
    ) -> Self {
        // The config the system ssh reads (Windows: the profile's, never HOME's).
        let ssh_config_path = crate::config::ssh_home_dir()
            .ok()
            .map(|h| h.join(".ssh").join("config"));
        Self {
            local_host_label: local_host_label.into(),
            local_version: local_version.into(),
            release_base_url: release_base_url.filter(|s| !s.trim().is_empty()),
            npm_registry_base_url: DEFAULT_NPM_REGISTRY_BASE_URL.to_string(),
            opencodex_latest_url: DEFAULT_OPENCODEX_LATEST_URL.to_string(),
            agy_manifest_base_url: DEFAULT_AGY_MANIFEST_BASE_URL.to_string(),
            remote_peers,
            ssh_config_path,
            desktop_app_path: None,
            data_dir: None,
            runtime_home: None,
            runtime_app_dirs: None,
            windows_runtimes: cfg!(windows),
            windows_path: None,
            checked_installs: Mutex::new(HashMap::new()),
            running_updates: Arc::new(Mutex::new(HashSet::new())),
            update_wait: Duration::from_secs(240),
            // The coordinator's 30-second host deadline must fire first so an unanswered
            // probe is reported as a timeout and remains retryable in the update dialog.
            command_timeout: Duration::from_secs(45),
            version_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Overrides the `~/.ssh/config` path read during target discovery (pass `None` to disable).
    #[must_use]
    pub fn with_ssh_config_path(mut self, path: Option<PathBuf>) -> Self {
        self.ssh_config_path = path;
        self
    }

    /// Sets the desktop app bundle probed for this machine's desktop row
    /// ([`goat2_fleet::desktop_app::installed_path`]).
    #[must_use]
    pub fn with_desktop_app_path(mut self, path: Option<PathBuf>) -> Self {
        self.desktop_app_path = path;
        self
    }

    /// Sets this host's data dir, where its serving host records the login-shell PATH and the
    /// provider binaries runtime probes and updates use ([super::runtime_install::write_record]).
    #[must_use]
    pub fn with_data_dir(mut self, data_dir: Option<PathBuf>) -> Self {
        self.data_dir = data_dir;
        self
    }

    /// Sets the HOME this machine's runtime probe and updates see (fixture layouts in tests).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_runtime_home(mut self, home: PathBuf) -> Self {
        self.runtime_home = Some(home);
        self
    }

    /// Sets the folders the runtime probe searches for OpenCodex.app (fixture layouts in tests).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_runtime_app_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.runtime_app_dirs = Some(dirs);
        self
    }

    /// Sets how long an update waits for its command (tests only).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_update_wait(mut self, wait: Duration) -> Self {
        self.update_wait = wait;
        self
    }

    /// Runs this machine's runtime probe and updates the Windows way with `path` and `pathext`
    /// (fake binaries in tests, on any machine).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_windows_runtimes(
        mut self,
        path: std::ffi::OsString,
        pathext: Option<std::ffi::OsString>,
    ) -> Self {
        self.windows_runtimes = true;
        self.windows_path = Some((path, pathext));
        self
    }

    /// Whether `target`'s runtimes are this machine's, found and updated the Windows way.
    fn windows_local(&self, target: &FleetTarget) -> bool {
        target.is_local && self.windows_runtimes
    }

    /// Overrides the timeout used for individual local and SSH subprocess commands.
    #[must_use]
    pub fn with_command_timeout(mut self, timeout: Duration) -> Self {
        self.command_timeout = timeout;
        self
    }

    /// Overrides the npm registry base URL used to check latest provider CLI versions (useful for
    /// deterministic loopback tests).
    #[must_use]
    pub fn with_npm_registry_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.npm_registry_base_url = base_url.into();
        self
    }

    /// Overrides the OpenCodex release `latest.json` URL (deterministic loopback tests).
    #[must_use]
    pub fn with_opencodex_latest_url(mut self, url: impl Into<String>) -> Self {
        self.opencodex_latest_url = url.into();
        self
    }

    /// Overrides the Antigravity CLI manifest base URL (deterministic loopback tests).
    #[must_use]
    pub fn with_agy_manifest_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.agy_manifest_base_url = base_url.into();
        self
    }

    fn cached_version(&self, cache_key: &str) -> Option<Option<String>> {
        let guard = self.version_cache.lock().unwrap_or_else(|e| e.into_inner());
        let (ts, val) = guard.get(cache_key)?;
        if ts.elapsed() < VERSION_CACHE_TTL {
            Some(val.clone())
        } else {
            None
        }
    }

    fn store_cached_version(&self, cache_key: String, value: Option<String>) {
        let mut guard = self.version_cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(cache_key, (std::time::Instant::now(), value));
    }

    /// Fetches the latest `goat2-host` server version from `release_base_url`: a host feed's tag,
    /// or `latest`, `manifest.json` or `latest.json` under a base, as `goat2 update` resolves it
    /// (crate::update::release_source).
    pub async fn fetch_latest_server_version(&self) -> Option<String> {
        let base_raw = self.release_base_url.as_deref()?;
        let cache_key = format!("server:{base_raw}");
        if let Some(hit) = self.cached_version(&cache_key) {
            return hit;
        }
        let source = crate::update::validate_release_base_url(base_raw).ok()?;
        let mut resolved = None;
        for (url, document) in crate::update::release_source::version_sources(&source) {
            let Some((200, body)) = fetch_bounded_text(&url, VERSION_FETCH_TIMEOUT).await else {
                continue;
            };
            if let Some(version) = crate::update::release_source::version_from(document, &body) {
                resolved = Some(version);
                break;
            }
        }

        self.store_cached_version(cache_key, resolved.clone());
        resolved
    }

    /// Resolves the latest published version of a provider CLI or OpenCodex runtime on a machine
    /// of `platform` (only Antigravity's feed is per platform), or says why it cannot
    /// ([`super::fleet_latest`]).
    pub async fn fetch_latest_runtime_version(
        &self,
        runtime: &str,
        platform: Option<RuntimePlatform>,
    ) -> Result<String, LatestVersionMiss> {
        let (cache_key, url_str, parse): (String, String, VersionParser) =
            match latest_version_source(runtime) {
                LatestVersionSource::None => return Err(LatestVersionMiss::NoFeed),
                LatestVersionSource::Npm(pkg) => {
                    let base = self.npm_registry_base_url.trim_end_matches('/');
                    let encoded = pkg.replace('/', "%2f");
                    (
                        format!("runtime:{runtime}"),
                        format!("{base}/{encoded}/latest"),
                        |body| {
                            serde_json::from_slice::<serde_json::Value>(body)
                                .ok()
                                .and_then(|json| extract_json_version_field(&json))
                        },
                    )
                }
                LatestVersionSource::OpenCodexRelease => (
                    format!("runtime:{runtime}"),
                    self.opencodex_latest_url.clone(),
                    parse_opencodex_latest,
                ),
                LatestVersionSource::AgyManifest => {
                    let target =
                        agy_manifest_target(platform.ok_or(LatestVersionMiss::PlatformUnknown)?);
                    let base = self.agy_manifest_base_url.trim_end_matches('/');
                    (
                        format!("runtime:{runtime}:{target}"),
                        format!("{base}/{target}.json"),
                        parse_agy_manifest,
                    )
                }
            };
        if let Some(hit) = self.cached_version(&cache_key) {
            return hit.ok_or(LatestVersionMiss::FeedUnreachable);
        }
        let resolved = match url::Url::parse(&url_str) {
            Ok(url) => match fetch_bounded_text(&url, VERSION_FETCH_TIMEOUT).await {
                Some((200, body)) => parse(&body),
                _ => None,
            },
            Err(_) => None,
        };
        self.store_cached_version(cache_key, resolved.clone());
        resolved.ok_or(LatestVersionMiss::FeedUnreachable)
    }

    async fn run_local_command(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<(bool, String, String), String> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new(program);
        cmd.no_console_window();
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(
            timeout,
            goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
        )
        .await
        .map_err(|_| format!("command `{program}` timed out after {}s", timeout.as_secs()))?
        .map_err(|e| format!("failed to execute `{program}`: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        Ok((output.status.success(), stdout, stderr))
    }

    async fn run_ssh_command(
        &self,
        host: &str,
        remote_cmd: &str,
        timeout: Duration,
    ) -> Result<(bool, String, String), String> {
        if !is_valid_ssh_host_alias(host) {
            return Err(format!("invalid SSH host alias: {host}"));
        }
        crate::ssh::pin::secure_all_in(None)?;
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new("ssh");
        cmd.no_console_window();
        cmd.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "PasswordAuthentication=no",
            "-o",
            "KbdInteractiveAuthentication=no",
            "-o",
            "ConnectTimeout=45",
            "--",
            host,
            remote_cmd,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        let output = tokio::time::timeout(
            timeout,
            goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
        )
        .await
        .map_err(|_| {
            format!(
                "SSH command to `{host}` timed out after {}s",
                timeout.as_secs()
            )
        })?
        .map_err(|e| format!("failed to invoke ssh for `{host}`: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        Ok((output.status.success(), stdout, stderr))
    }

    /// The command running `script` with `sh -c` on this machine (HOME as configured) or over SSH
    /// through the remote login shell.
    fn runtime_command(&self, target: &FleetTarget, script: &str) -> Result<Command, String> {
        let mut cmd = if target.is_local {
            if self.windows_runtimes {
                return Err(WINDOWS_SH.to_owned());
            }
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            let mut cmd = Command::new("sh");
            cmd.no_console_window();
            cmd.args(["-c", script]);
            if let Some(home) = &self.runtime_home {
                cmd.env("HOME", home);
            }
            cmd
        } else {
            if target.platform.starts_with("windows") {
                return Err(REMOTE_WINDOWS.to_owned());
            }
            if !is_valid_ssh_host_alias(&target.host) {
                return Err(format!("invalid SSH host alias: {}", target.host));
            }
            crate::ssh::pin::secure_all_in(None)?;
            // The remote login shell runs `sh -c '<script>'`, whatever shell it is.
            let remote = format!("sh -c {}", runtime_install::sh_quote(script));
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            let mut cmd = Command::new("ssh");
            cmd.no_console_window();
            cmd.args([
                "-o",
                "BatchMode=yes",
                "-o",
                "PasswordAuthentication=no",
                "-o",
                "KbdInteractiveAuthentication=no",
                "-o",
                "ConnectTimeout=45",
                "--",
                &target.host,
                &remote,
            ]);
            cmd
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Ok(cmd)
    }

    /// Runs a read-only runtime script (probe, version, role), stopped at `timeout`.
    async fn run_runtime_script(
        &self,
        target: &FleetTarget,
        script: &str,
        timeout: Duration,
    ) -> Result<ScriptOutput, String> {
        let mut cmd = self.runtime_command(target, script)?;
        cmd.kill_on_drop(true);
        // Spawned under the spawn lock (macOS close-on-exec race, docs/lanes/goat2_spawn_cloexec.md).
        let output = tokio::time::timeout(
            timeout,
            goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
        )
        .await
        .map_err(|_| format!("the command timed out after {}s", timeout.as_secs()))?
        .map_err(|e| format!("could not start the command: {e}"))?;
        Ok(ScriptOutput::from(output))
    }

    /// Runs an update script and never stops it: killing an installer midway leaves the runtime
    /// half replaced (GOAT 1 providerMaintenanceRunner.ts:193-195 runs installers without a
    /// timeout). After `wait` GOAT stops waiting and says so; the install stays marked as
    /// updating, and no other update of it starts, until the command ends.
    async fn run_update_script(
        &self,
        target: &FleetTarget,
        row: &str,
        script: &str,
        wait: Duration,
    ) -> Result<ScriptOutput, String> {
        let command = self.runtime_command(target, script);
        self.run_update_child(target, row, command, wait).await
    }

    /// [Self::run_update_script] for a command already built (a Windows native update).
    async fn run_update_child(
        &self,
        target: &FleetTarget,
        row: &str,
        command: Result<Command, String>,
        wait: Duration,
    ) -> Result<ScriptOutput, String> {
        let key = (target.id.clone(), row.to_owned());
        {
            let mut running = self
                .running_updates
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !running.insert(key.clone()) {
                return Err(format!(
                    "an update of {row} on {} is still running; check again when it ends",
                    where_label(target)
                ));
            }
        }
        let release = {
            let running = Arc::clone(&self.running_updates);
            let key = key.clone();
            move || {
                running
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&key);
            }
        };
        let child = match command.and_then(|mut cmd| {
            cmd.kill_on_drop(false);
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
                .map_err(|e| format!("could not start the command: {e}"))
        }) {
            Ok(child) => child,
            Err(err) => {
                release();
                return Err(err);
            }
        };
        let (done, result) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let output = child.wait_with_output().await;
            release();
            let _ = done.send(output);
        });
        match tokio::time::timeout(wait, result).await {
            Ok(Ok(Ok(output))) => Ok(ScriptOutput::from(output)),
            Ok(Ok(Err(err))) => Err(format!("could not wait for the command: {err}")),
            Ok(Err(_)) => Err("the command's waiter ended without a result".to_owned()),
            Err(_) => Err(format!(
                "is still running after {}s; GOAT leaves it to finish (stopping an installer midway can break the install) and will not start another update of {row} there until it ends. Check again in a few minutes",
                wait.as_secs()
            )),
        }
    }

    /// OpenCodex's read-only plan for updating `install` to `version` (`ocx update --plan --json`):
    /// the token to bind the update to, or why it must not start.
    async fn opencodex_plan(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: &str,
        version: &str,
    ) -> Result<OcxPlan, String> {
        let script = runtime_install::plan_command(install, login_path, version);
        // The plan resolves the version with a registry query (OpenCodex: 12 s timeout).
        let out = self
            .run_runtime_script(target, &script, Duration::from_secs(60))
            .await
            .map_err(|e| format!("OpenCodex's update plan on {}: {e}", where_label(target)))?;
        if out.code != Some(0) {
            return Err(format!(
                "OpenCodex's update plan on {} {}",
                where_label(target),
                out.failure()
            ));
        }
        read_ocx_plan(&out.stdout).map_err(|why| {
            format!(
                "OpenCodex will not update on {} now: {why}",
                where_label(target)
            )
        })
    }

    /// What the probe script found on `target`, and the login PATH updates there run under
    /// (None for a remote machine whose GOAT never recorded one).
    async fn runtime_facts(
        &self,
        target: &FleetTarget,
    ) -> Result<(ProbeFacts, Option<String>), String> {
        if self.windows_local(target) {
            return Ok(self.windows_runtime_facts().await);
        }
        let record = self
            .data_dir
            .as_ref()
            .filter(|_| target.is_local)
            .map(|dir| dir.join(runtime_install::RECORD_FILE));
        let script = runtime_install::probe_script(
            record.as_deref(),
            target.is_local,
            self.runtime_app_dirs.as_deref(),
        );
        let out = self
            .run_runtime_script(target, &script, self.command_timeout)
            .await?;
        if out.code != Some(0) {
            return Err(format!(
                "the runtime probe on {} {}",
                where_label(target),
                out.failure()
            ));
        }
        let facts = runtime_install::parse_probe(&out.stdout);
        let login_path = match &facts.record {
            Some(record) => Some(record.login_path.clone()),
            // This host's own PATH is its login-shell PATH (goat2-host hydrates it at start).
            None if target.is_local => std::env::var("PATH").ok().filter(|p| !p.is_empty()),
            None => None,
        };
        Ok((facts, login_path))
    }

    /// The OpenCodex Home/Child role, read from the machine's OpenCodex command.
    async fn opencodex_role(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> RoleRead {
        self.opencodex_role_sh(target, install, login_path).await
    }

    /// This Windows machine's runtimes, found in-process (runtime_install_windows), and the PATH
    /// updates run under: the serving host's recorded PATH, else this process's own.
    async fn windows_runtime_facts(&self) -> (ProbeFacts, Option<String>) {
        let record = self
            .data_dir
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join(runtime_install::RECORD_FILE)).ok())
            .and_then(|text| runtime_install::parse_record(&text));
        let (path, pathext) = match &self.windows_path {
            Some((path, pathext)) => (path.clone(), pathext.clone()),
            None => (
                record
                    .as_ref()
                    .map(|r| std::ffi::OsString::from(&r.login_path))
                    .or_else(|| std::env::var_os("PATH"))
                    .unwrap_or_default(),
                std::env::var_os("PATHEXT"),
            ),
        };
        let facts = super::runtime_install_windows::probe(&path, pathext.as_deref(), record).await;
        let login_path = (!path.is_empty()).then(|| path.to_string_lossy().into_owned());
        (facts, login_path)
    }

    async fn opencodex_role_sh(
        &self,
        target: &FleetTarget,
        install: &RuntimeInstall,
        login_path: Option<&str>,
    ) -> RoleRead {
        let command = runtime_install::sh_quote(&install.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(p)))
            .unwrap_or_default();
        let script = format!(
            "{path}{command} link status --json </dev/null 2>/dev/null || {command} status --json </dev/null 2>/dev/null\n"
        );
        match self
            .run_runtime_script(target, &script, self.command_timeout)
            .await
        {
            Ok(out) => read_opencodex_role(out.code == Some(0), &out.stdout),
            Err(err) => RoleRead::Unknown(err),
        }
    }
}

/// A finished command: its exit code (None when a signal ended it) and output.
struct ScriptOutput {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl From<std::process::Output> for ScriptOutput {
    fn from(output: std::process::Output) -> Self {
        Self {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}

impl ScriptOutput {
    /// "exited with code N: <what it printed>", redacted and bounded: stderr, else stdout (a tool
    /// such as `ocx update --json` reports its refusal there), else that it printed nothing.
    fn failure(&self) -> String {
        let status = match self.code {
            Some(code) => format!("exited with code {code}"),
            None => "was stopped by a signal".to_owned(),
        };
        let detail = [&self.stderr, &self.stdout]
            .into_iter()
            .map(|text| failure_detail(text))
            .find(|text| !text.is_empty());
        match detail {
            Some(detail) => format!("{status}: {detail}"),
            None => format!("{status} and printed nothing"),
        }
    }
}

/// A step only a POSIX shell runs (OpenCodex's role, sync and plan) asked of this Windows machine.
const WINDOWS_SH: &str =
    "This step runs through sh, which Windows does not have; run it on that machine.";
/// A Windows machine reached over SSH: its runtimes are checked by its own GOAT (this check runs
/// POSIX shell commands there).
const REMOTE_WINDOWS: &str = "GOAT checks a Windows machine's runtimes on that machine (its own GOAT does it); over SSH there is no sh to run the check.";

/// What OpenCodex's plan allows.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OcxPlan {
    /// Start the update, bound to this plan token.
    Apply(String),
    /// Already on the version.
    UpToDate,
}

/// Reads `ocx update --plan --json` (`ocx.update.plan/1`): an update OpenCodex reports in flight, a
/// refusal or a missing or malformed token stops it; Err is the reason, redacted and bounded.
fn read_ocx_plan(stdout: &str) -> Result<OcxPlan, String> {
    let plan: serde_json::Value = serde_json::from_str(stdout.trim())
        .map_err(|_| "its update plan was not JSON".to_owned())?;
    let text = |key: &str| {
        plan.get(key)
            .and_then(serde_json::Value::as_str)
            .map(|s| crate::ssh::host_prepare::command_output_text(s, None, 64))
    };
    if plan
        .get("updateInFlight")
        .and_then(serde_json::Value::as_bool)
        != Some(false)
    {
        return Err(
            "an OpenCodex update is in flight there (or OpenCodex cannot tell), so GOAT does not start another; check again later"
                .to_owned(),
        );
    }
    if text("reason").as_deref() == Some("up-to-date") {
        return Ok(OcxPlan::UpToDate);
    }
    if plan.get("canApply").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(format!(
            "OpenCodex refused the plan ({})",
            text("reason").unwrap_or_else(|| "no reason given".to_owned())
        ));
    }
    match plan.get("planToken").and_then(serde_json::Value::as_str) {
        Some(token) if runtime_install::is_plan_token(token) => {
            Ok(OcxPlan::Apply(token.to_owned()))
        }
        _ => Err("its update plan had no usable token".to_owned()),
    }
}

/// The one `ocx.update.result/1` object an OpenCodex pinned update prints on stdout.
fn ocx_result(stdout: &str) -> Option<serde_json::Value> {
    stdout
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
        .find(|v| {
            v.get("schema").and_then(serde_json::Value::as_str) == Some("ocx.update.result/1")
        })
}

/// A string field of that object, redacted and bounded.
fn ocx_result_field(result: &Option<serde_json::Value>, key: &str) -> Option<String> {
    result
        .as_ref()
        .and_then(|v| v.get(key))
        .and_then(serde_json::Value::as_str)
        .map(|s| crate::ssh::host_prepare::command_output_text(s, None, 64))
}

/// What a failed OpenCodex pinned update means, from its exit code and its one `ocx.update.result/1`
/// JSON object (OpenCodex `update.orchestrated/1`): 10 refused before any change, 11 failed with
/// the previous version verified active, 12 unverified or still running, 64 invalid usage.
fn ocx_update_failure(out: &ScriptOutput) -> String {
    let result = ocx_result(&out.stdout);
    let field = |key: &str| ocx_result_field(&result, key);
    let code = field("error").unwrap_or_else(|| "no error code".to_owned());
    let rolled_back = result
        .as_ref()
        .and_then(|v| v.get("rolledBack"))
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    let said = failure_detail(&out.stderr);
    let said = if said.is_empty() {
        String::new()
    } else {
        format!(" ({said})")
    };
    let meaning = match out.code {
        Some(10) => format!("OpenCodex refused the update before changing anything: {code}"),
        Some(11) => format!(
            "the update failed ({code}); OpenCodex verified {} is active again{}",
            field("fromVersion").unwrap_or_else(|| "the previous version".to_owned()),
            if rolled_back {
                " (its installer rolled back)"
            } else {
                ""
            }
        ),
        Some(12) => format!(
            "OpenCodex could not verify the update ({code}); it may still be finishing. GOAT does not retry it; check again later"
        ),
        Some(64) => "OpenCodex rejected the update command as invalid usage".to_owned(),
        _ => return out.failure(),
    };
    format!(
        "exited with code {}: {meaning}{said}",
        out.code.unwrap_or_default()
    )
}
const NO_LOGIN_PATH: &str = "GOAT on this machine has not recorded its login-shell PATH yet (it records it when it starts), so runtimes there cannot be updated from here; update GOAT on that machine, then check again.";

fn where_label(target: &FleetTarget) -> String {
    if target.is_local {
        "this machine".to_owned()
    } else {
        format!("`{}`", target.host)
    }
}

/// The row a probed install becomes: offered only when its kind has an update channel, the
/// machine's login PATH is known, its version was read and a newer one is published.
fn install_snapshot(
    install: &RuntimeInstall,
    current: Option<String>,
    latest: Result<String, LatestVersionMiss>,
    login_path_known: bool,
    role: &RoleRead,
) -> RuntimeProbeSnapshot {
    let available = latest.as_ref().ok().cloned();
    let update_avail = runtime_update_available(current.as_deref(), available.as_deref());
    // A machine whose OpenCodex role is unknown may be a Child: no update outside Home-first order.
    let unknown_role = match role {
        RoleRead::Unknown(why) if install.row == OPENCODEX_RUNTIME => {
            Some(unknown_role_reason(why))
        }
        _ => None,
    };
    let refusal = install.refusal().or(unknown_role);
    let (selectable, reason) = if current.is_some() && available.is_some() && !update_avail {
        (false, Some("up_to_date".to_owned()))
    } else if let Some(why) = refusal {
        (false, Some(why))
    } else if !login_path_known {
        (false, Some(NO_LOGIN_PATH.to_owned()))
    } else if current.is_none() {
        (
            false,
            Some(format!(
                "GOAT could not read the version of {}, so it will not update it.",
                install.command
            )),
        )
    } else if let Err(miss) = latest {
        (false, Some(miss.reason().to_owned()))
    } else {
        (true, None)
    };
    let is_ocx = install.runtime == OPENCODEX_RUNTIME;
    RuntimeProbeSnapshot {
        runtime: install.row.clone(),
        kind: if is_ocx {
            FleetRuntimeKind::Opencodex
        } else {
            FleetRuntimeKind::ProviderCli
        },
        open_codex_role: if install.row == OPENCODEX_RUNTIME {
            role.role()
        } else {
            None
        },
        current_version: current,
        available_version: available,
        selectable,
        reason,
    }
}

fn unknown_role_reason(why: &str) -> String {
    format!(
        "GOAT could not read this machine's OpenCodex role, Home or Child ({why}), so it does not update it outside the Home-first order; check again."
    )
}

/// Whether the install's command is an `ocx` to run (an app bundle row is not).
fn runs_ocx(install: &RuntimeInstall) -> bool {
    install.command.rsplit('/').next() == Some("ocx")
}

fn same_version(a: &str, b: &str) -> bool {
    a.trim().trim_start_matches('v') == b.trim().trim_start_matches('v')
}

#[async_trait]
impl FleetBackend for LiveFleetBackend {
    async fn discover_targets(&self, hosts_filter: Option<&[String]>) -> Vec<FleetTarget> {
        let mut targets = vec![FleetTarget {
            id: "local".to_string(),
            host: "local".to_string(),
            machine_label: self.local_host_label.clone(),
            is_local: true,
            platform: current_platform_string(),
            aliases: vec![
                "local".to_string(),
                "localhost".to_string(),
                self.local_host_label.clone(),
            ],
        }];

        targets.extend((self.remote_peers)());

        // Pen members are the fleet; an `~/.ssh/config` host joins only when named exactly.
        let named: HashSet<_> = hosts_filter
            .unwrap_or_default()
            .iter()
            .flat_map(|h| normalize_alias(h))
            .collect();
        if !named.is_empty()
            && let Some(ref ssh_config_path) = self.ssh_config_path
            && let Ok(contents) = tokio::fs::read_to_string(ssh_config_path).await
        {
            let is_named = |a: &String| normalize_alias(a).is_some_and(|k| named.contains(&k));
            for alias in parse_ssh_config_hosts(&contents)
                .into_iter()
                .filter(is_named)
            {
                targets.push(FleetTarget {
                    id: alias.clone(),
                    host: alias.clone(),
                    machine_label: alias.clone(),
                    is_local: false,
                    platform: "unknown".to_string(),
                    aliases: vec![alias],
                });
            }
        }

        filter_targets(deduplicate_targets(targets), hosts_filter)
    }

    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        if target.is_local {
            let platform = current_platform_string();
            let mut snapshots = Vec::new();

            // Report this host's GOAT 2 desktop app if it is installed or declared via env.
            let desktop_version = std::env::var("GOAT_DESKTOP_APP_VERSION")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty());
            let installed_app = match &self.desktop_app_path {
                Some(app) if tokio::fs::try_exists(app).await.unwrap_or(false) => Some(app),
                _ => None,
            };
            let desktop_version = match (desktop_version, installed_app) {
                (None, Some(app)) => tokio::fs::read_to_string(app.join("Contents/Info.plist"))
                    .await
                    .ok()
                    .and_then(|p| goat2_fleet::desktop_app::plist_short_version(&p)),
                (v, _) => v,
            };
            if desktop_version.is_some() || installed_app.is_some() {
                snapshots.push(ServerProbeSnapshot {
                    kind: FleetServerKind::DesktopApp,
                    platform: platform.clone(),
                    current_version: desktop_version,
                    available_version: None,
                    selectable: false,
                    reason: Some("managed by desktop app updater".to_string()),
                });
            }

            let available_version = self.fetch_latest_server_version().await;
            let update_avail = is_update_available(
                Some(self.local_version.as_str()),
                available_version.as_deref(),
            );
            let (selectable, reason) = if self.release_base_url.is_none() {
                (false, Some("release base URL not configured".to_string()))
            } else if available_version.is_none() {
                (
                    false,
                    Some("unable to determine latest release version".to_string()),
                )
            } else if !update_avail {
                (false, Some("up_to_date".to_string()))
            } else {
                (true, None)
            };

            snapshots.push(ServerProbeSnapshot {
                kind: FleetServerKind::HostServer,
                platform,
                current_version: Some(self.local_version.clone()),
                available_version,
                selectable,
                reason,
            });
            return Ok(snapshots);
        }

        let probe_cmd = "printf '%s\\n%s\\n' \"$(uname -s 2>/dev/null || true)\" \"$(uname -m 2>/dev/null || true)\"; \
                         if command -v goat2-host >/dev/null 2>&1; then goat2-host status 2>/dev/null; else ~/.local/bin/goat2-host status 2>/dev/null; fi";
        let (ok, stdout, stderr) = self
            .run_ssh_command(&target.host, probe_cmd, self.command_timeout)
            .await?;
        let mut lines = stdout.lines();
        let uname_s = lines.next().unwrap_or("");
        let uname_m = lines.next().unwrap_or("");
        let status_raw: String = lines.collect::<Vec<_>>().join("\n");
        let platform = normalize_uname_platform(uname_s, uname_m);
        let current_version = if ok {
            parse_answering_host_status(&status_raw)
        } else {
            Err(())
        };
        let Ok(current_version) = current_version else {
            let detail = failure_detail(&stderr);
            return Err(format!(
                "GOAT server unavailable or status invalid on `{}` (SSH login data directory){}",
                target.host,
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        };
        let available_version = self.fetch_latest_server_version().await;
        let update_avail =
            is_update_available(current_version.as_deref(), available_version.as_deref());
        let (selectable, reason) = if current_version.is_none() {
            (
                false,
                Some("unable to determine running server version".to_string()),
            )
        } else if self.release_base_url.is_none() {
            (false, Some("release base URL not configured".to_string()))
        } else if available_version.is_none() {
            (
                false,
                Some("unable to determine latest release version".to_string()),
            )
        } else if !update_avail {
            (false, Some("up_to_date".to_string()))
        } else {
            (true, None)
        };

        Ok(vec![ServerProbeSnapshot {
            kind: FleetServerKind::HostServer,
            platform,
            current_version,
            available_version,
            selectable,
            reason,
        }])
    }

    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        let (facts, login_path) = self.runtime_facts(target).await?;
        let platform = if target.is_local {
            local_platform()
        } else {
            facts.platform
        };
        let installs = runtime_install::installs(&facts);
        let role = match installs
            .iter()
            .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i))
        {
            Some(ocx) => {
                self.opencodex_role(target, ocx, login_path.as_deref())
                    .await
            }
            None => RoleRead::Unknown("no OpenCodex command to ask".into()),
        };
        let mut snapshots = Vec::new();
        for install in &installs {
            let current = (!install.version_text.is_empty())
                .then(|| extract_version_token(&install.version_text))
                .flatten();
            self.checked_installs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(
                    (target.id.clone(), install.row.clone()),
                    (current.clone(), install.identity()),
                );
            let latest = self
                .fetch_latest_runtime_version(&install.runtime, platform)
                .await;
            snapshots.push(install_snapshot(
                install,
                current,
                latest,
                login_path.is_some(),
                &role,
            ));
        }
        Ok(snapshots)
    }

    async fn apply_server_update(
        &self,
        target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        let Some(version_arg) = entry
            .available_version
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return Err(
                "latest server release version is unknown; cannot apply update".to_string(),
            );
        };
        if !entry.update_available {
            return Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::AlreadyCurrent,
                from_version: entry.current_version.clone(),
                to_version: entry.current_version.clone(),
            });
        }
        if entry.kind == FleetServerKind::DesktopApp {
            return Err(
                "desktop app updates must be applied by the desktop app updater".to_string(),
            );
        }

        let Some(ref base_url) = self.release_base_url else {
            return Err("release base URL is not configured".to_string());
        };
        crate::update::validate_release_base_url(base_url)?;

        let apply_timeout = Duration::from_secs(120);
        if target.is_local {
            let (ok, _stdout, stderr) = self
                .run_local_command(
                    "goat2-host",
                    &[
                        "update",
                        "--yes",
                        "--base-url",
                        base_url,
                        "--version",
                        version_arg,
                    ],
                    apply_timeout,
                )
                .await?;
            if !ok {
                return Err(format!(
                    "local server update failed: {}",
                    failure_detail(&stderr)
                ));
            }
        } else {
            let remote_base_url = crate::update::resolve_installer_base_url(base_url)?;
            let prep_req = crate::ssh::host_prepare::SshHostPrepareRequest {
                host: target.host.clone(),
                base_url: Some(remote_base_url),
                version: Some(version_arg.to_owned()),
                force_upgrade: true,
                ..Default::default()
            };
            // Keep inner timeouts strictly bounded below FleetUpdaterConfig::apply_timeout (300s).
            let prep_cfg = crate::ssh::host_prepare::SshHostPrepareConfig {
                command_timeout: Duration::from_secs(20),
                transfer_timeout: Duration::from_secs(90),
                install_timeout: Duration::from_secs(90),
                health_wait_timeout: Duration::from_secs(20),
                ..Default::default()
            };
            let prep_res = crate::ssh::host_prepare::prepare_host_with_config(
                &crate::ssh::host_prepare::ProcessSshTransport::default(),
                &prep_req,
                &prep_cfg,
            )
            .await;
            if prep_res.status != goat2_contracts::SshHostPrepareStatus::Ready {
                return Err(format!(
                    "remote server update failed on `{}` ({:?}): {}",
                    target.host,
                    prep_res.stage,
                    prep_res
                        .error
                        .unwrap_or_else(|| "host prepare did not reach ready state".to_owned())
                ));
            }
        }

        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: entry.current_version.clone(),
            to_version: entry.available_version.clone(),
        })
    }

    async fn apply_runtime_update(
        &self,
        target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        let Some(version) = entry
            .available_version
            .as_deref()
            .filter(|v| is_valid_version_string(v))
        else {
            return Err(format!(
                "latest version for `{}` is unknown; cannot apply update",
                entry.runtime
            ));
        };
        if !entry.update_available {
            return Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::AlreadyCurrent,
                from_version: entry.current_version.clone(),
                to_version: entry.current_version.clone(),
            });
        }
        // Probe again: the update runs against the install as it is now, never a stale snapshot.
        let (facts, login_path) = self.runtime_facts(target).await?;
        let Some(install) = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == entry.runtime)
        else {
            return Err(format!(
                "{} is no longer installed on {}",
                entry.runtime,
                where_label(target)
            ));
        };
        let current = extract_version_token(&install.version_text)
            .filter(|_| !install.version_text.is_empty());
        if let Some(now) = current.as_deref()
            && !runtime_update_available(Some(now), Some(version))
        {
            return Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::AlreadyCurrent,
                from_version: current.clone(),
                to_version: current.clone(),
            });
        }
        if current != entry.current_version {
            return Err(format!(
                "{} on {} changed from {} to {} since the check; check again",
                entry.runtime,
                where_label(target),
                entry.current_version.as_deref().unwrap_or("unknown"),
                current.as_deref().unwrap_or("unknown"),
            ));
        }
        // The same install the check offered: same command, real path and update channel.
        let checked = self
            .checked_installs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&(target.id.clone(), entry.runtime.clone()))
            .cloned();
        if checked != Some((entry.current_version.clone(), install.identity())) {
            return Err(format!(
                "{} on {} is not the install that was checked (it is now {}); check again",
                entry.runtime,
                where_label(target),
                install.command
            ));
        }
        if let Some(why) = install.refusal() {
            return Err(why);
        }
        // OpenCodex updates in Home-first order, so its role is read again: an unknown role or one
        // that is no longer the checked one stops the update.
        if install.row == OPENCODEX_RUNTIME {
            match self
                .opencodex_role(target, &install, login_path.as_deref())
                .await
            {
                RoleRead::Unknown(why) => return Err(unknown_role_reason(&why)),
                now if now.role() != entry.open_codex_role => {
                    let name = |role: Option<OpenCodexRole>| match role {
                        Some(OpenCodexRole::Home) => "Home",
                        Some(OpenCodexRole::Child) => "Child",
                        None => "standalone",
                    };
                    return Err(format!(
                        "OpenCodex's role on {} changed from {} to {} since the check; check again",
                        where_label(target),
                        name(entry.open_codex_role),
                        name(now.role())
                    ));
                }
                _ => {}
            }
        }
        let Some(login_path) = login_path else {
            return Err(NO_LOGIN_PATH.to_owned());
        };
        let windows = self.windows_local(target);
        // OpenCodex decides from its own install-local state whether an update may start: its
        // plan reads its on-disk update mutex, lease and marker (updateInFlight), and the update
        // is bound to that plan (--expect-plan), so a second controller, a restarted GOAT or an
        // earlier unverified update (exit 12) never starts another one.
        let plan_token = if !windows
            && matches!(
                install.kind,
                runtime_install::InstallKind::OpenCodexPackage { .. }
            ) {
            match self
                .opencodex_plan(target, &install, &login_path, version)
                .await?
            {
                OcxPlan::Apply(token) => Some(token),
                OcxPlan::UpToDate => {
                    return Ok(ApplyStepOutcome {
                        status: FleetApplyItemStatus::AlreadyCurrent,
                        from_version: current.clone(),
                        to_version: current.clone(),
                    });
                }
            }
        } else {
            None
        };
        let (label, out) = if windows {
            // Windows: a native program (node.exe with npm-cli.js, or the CLI's own updater),
            // never a shell (runtime_install_windows).
            let native =
                super::runtime_install_windows::update_command(&install, &login_path, version)?;
            let out = self
                .run_update_child(
                    target,
                    &entry.runtime,
                    Ok(native.command()),
                    self.update_wait,
                )
                .await
                .map_err(|e| format!("{} on {} {e}", native.label, where_label(target)))?;
            (native.label, out)
        } else {
            let command = runtime_install::update_command(
                &install,
                &login_path,
                version,
                plan_token.as_deref(),
            )?;
            let out = self
                .run_update_script(target, &entry.runtime, &command.script, self.update_wait)
                .await
                .map_err(|e| format!("{} on {} {e}", command.label, where_label(target)))?;
            (command.label, out)
        };
        if out.code != Some(0) {
            if matches!(
                install.kind,
                runtime_install::InstallKind::OpenCodexPackage { .. }
            ) {
                return Err(format!(
                    "{} on {} {}",
                    label,
                    where_label(target),
                    ocx_update_failure(&out)
                ));
            }
            return Err(format!(
                "{} on {} {}",
                label,
                where_label(target),
                out.failure()
            ));
        }
        let after = if windows {
            super::runtime_install_windows::current_version(&install, &login_path)
                .await
                .and_then(|text| {
                    extract_version_token(&text).ok_or_else(|| "it printed no version".to_owned())
                })
        } else {
            let check = runtime_install::version_command(&install, &login_path);
            match self
                .run_runtime_script(target, &check, self.command_timeout)
                .await
            {
                Ok(out) if out.code == Some(0) => extract_version_token(&out.stdout)
                    .filter(|_| !out.stdout.trim().is_empty())
                    .ok_or_else(|| "it printed no version".to_owned()),
                Ok(out) => Err(out.failure()),
                Err(e) => Err(e),
            }
        };
        let after = after.map_err(|why| {
            format!(
                "{} finished, but GOAT could not read the version of {} afterwards ({why}); check again",
                label, install.command
            )
        })?;
        let from = current.unwrap_or_default();
        if same_version(&after, &from) {
            return Err(format!(
                "{} finished, but {} still reports {after}{}",
                label,
                install.command,
                if install.shadowed.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({}; other copies on the login PATH: {})",
                        if install.first_on_path {
                            "it is first on the login PATH"
                        } else {
                            "it is the copy GOAT's provider runs, not the first on the login PATH"
                        },
                        install.shadowed.join(", ")
                    )
                }
            ));
        }
        // OpenCodex goes to exactly the offered version: a newer release must not move a Child
        // past its Home.
        if install.runtime == OPENCODEX_RUNTIME && !same_version(&after, version) {
            return Err(format!("OpenCodex came up on {after} instead of {version}"));
        }
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: Some(from),
            to_version: Some(after),
        })
    }

    async fn sync_opencodex(
        &self,
        target: &FleetTarget,
        _role: OpenCodexRole,
    ) -> Result<u32, String> {
        let sync_timeout = Duration::from_secs(30);
        let (facts, login_path) = self.runtime_facts(target).await?;
        let Some(ocx) = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i))
        else {
            return Err(format!(
                "OpenCodex is not installed on {}",
                where_label(target)
            ));
        };
        let command = runtime_install::sh_quote(&ocx.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(&p)))
            .unwrap_or_default();
        // P1-03.1: an OpenCodex Home's own sync also syncs every connected Child over SSH (its fan-out), with no GOAT
        // fence. GOAT syncs each Child itself over Pen, so a Home that fans out syncs itself alone (GOAT 1
        // OpenCodexSync.ts:225-231).
        let probe =
            format!("{path}{command} capabilities --contracts --json </dev/null 2>/dev/null\n");
        let contracts = self
            .run_runtime_script(target, &probe, self.command_timeout)
            .await
            .map_err(|e| format!("ocx capabilities on {}: {e}", where_label(target)))?;
        let script = super::opencodex_child_sync::home_sync_script(
            &path,
            &command,
            contracts.code,
            &contracts.stdout,
        )
        .map_err(|e| format!("ocx on {}: {e}", where_label(target)))?;
        let out = self
            .run_runtime_script(target, &script, sync_timeout)
            .await
            .map_err(|e| format!("ocx sync on {}: {e}", where_label(target)))?;
        if out.code != Some(0) {
            return Err(format!(
                "ocx sync on {} {}",
                where_label(target),
                out.failure()
            ));
        }
        Ok(parse_opencodex_sync_models_count(&out.stdout))
    }

    async fn latest_server_release(&self) -> Option<String> {
        self.fetch_latest_server_version().await
    }

    async fn home_link_status(&self, home: &FleetTarget) -> Result<String, String> {
        let (facts, login_path) = self.runtime_facts(home).await?;
        let Some(ocx) = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i))
        else {
            return Err(format!(
                "OpenCodex is not installed on {}",
                where_label(home)
            ));
        };
        let command = runtime_install::sh_quote(&ocx.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(&p)))
            .unwrap_or_default();
        let script = format!("{path}{command} link status --json </dev/null 2>/dev/null\n");
        let out = self
            .run_runtime_script(home, &script, self.command_timeout)
            .await
            .map_err(|e| format!("ocx link status on {}: {e}", where_label(home)))?;
        if out.code != Some(0) {
            return Err(format!(
                "ocx link status on {} {}",
                where_label(home),
                out.failure()
            ));
        }
        Ok(out.stdout)
    }

    async fn start_bound_child_sync(
        &self,
        link_id: &str,
    ) -> Result<
        tokio::sync::oneshot::Receiver<Result<BoundSyncEnd, String>>,
        OpenCodexChildSyncOutcome,
    > {
        let failed = |error: String| OpenCodexChildSyncOutcome::Failed {
            error: super::opencodex_child_sync::one_line(&error),
        };
        if !super::opencodex_child_sync::valid_link_id(link_id) {
            return Err(failed("not an OpenCodex link id".to_owned()));
        }
        let this = FleetTarget {
            id: "local".to_owned(),
            host: "local".to_owned(),
            machine_label: self.local_host_label.clone(),
            is_local: true,
            platform: "unknown".to_owned(),
            aliases: Vec::new(),
        };
        let (facts, login_path) = self.runtime_facts(&this).await.map_err(failed)?;
        let Some(ocx) = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i))
        else {
            return Err(failed(
                "OpenCodex is not installed on this machine".to_owned(),
            ));
        };
        // An older ocx would not bind the sync to the link: never run it unbound.
        if !super::opencodex_child_sync::supports_expect_link(&ocx.version_text) {
            return Err(OpenCodexChildSyncOutcome::Deferred {
                reason: goat2_contracts::OpenCodexSyncDeferralKnown::OpencodexTooOld.into(),
                busy_threads: None,
            });
        }
        let command = runtime_install::sh_quote(&ocx.command);
        let path = login_path
            .map(|p| format!("PATH={}; export PATH\n", runtime_install::sh_quote(&p)))
            .unwrap_or_default();
        let script =
            format!("{path}exec {command} sync --json --expect-link {link_id} </dev/null\n");
        let mut cmd = self.runtime_command(&this, &script).map_err(failed)?;
        // Never stopped: a sync stopped midway can leave the link half applied.
        cmd.kill_on_drop(false);
        let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map_err(|e| failed(format!("could not start ocx sync: {e}")))?;
        let (done, result) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let end = match child.wait_with_output().await {
                Ok(output) => {
                    let out = ScriptOutput::from(output);
                    Ok(BoundSyncEnd {
                        failure: out.failure(),
                        code: out.code,
                        stdout: out.stdout,
                        stderr: out.stderr,
                    })
                }
                Err(err) => Err(format!("could not wait for ocx sync: {err}")),
            };
            let _ = done.send(end);
        });
        Ok(result)
    }
}

// ============================================================================
// Deterministic unit tests
// ============================================================================

/// The fake fleet backend of the fleet updater tests; the facade test that drives it through a whole
/// host (goat2-host, service/host_tests.rs) uses it too (PART_HOT section 6).
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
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
            }
        }

        pub fn set_home_links(&self, status_json: &str) {
            *self.home_links.lock().unwrap() = Some(status_json.to_owned());
        }

        pub fn set_server_outcome(
            &self,
            entry_id: &str,
            outcome: Result<ApplyStepOutcome, String>,
        ) {
            self.apply_server_outcomes
                .lock()
                .unwrap()
                .insert(entry_id.to_string(), outcome);
        }

        pub fn set_runtime_outcome(
            &self,
            entry_id: &str,
            outcome: Result<ApplyStepOutcome, String>,
        ) {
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

        async fn probe_server(
            &self,
            target: &FleetTarget,
        ) -> Result<Vec<ServerProbeSnapshot>, String> {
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    use super::test_support::*;

    /// GOAT 1 #3262 (P0-01.5): a failed command's output is redacted and bounded before it
    /// becomes an error, which apply results carry to the UI and `tracing::warn!` writes to the
    /// host log.
    #[test]
    fn failure_detail_is_redacted_and_bounded() {
        let token = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
        let output = format!(
            "npm ERR! code E401\nfatal: Authorization: Bearer {token}\n{}\nnpm ERR! end\n",
            "x".repeat(100_000)
        );
        let detail = failure_detail(&output);
        assert!(!detail.contains(token), "command output kept a token");
        assert!(
            detail.len() <= crate::ssh::host_prepare::MAX_COMMAND_OUTPUT_DETAIL_BYTES,
            "command output kept unbounded: {} bytes",
            detail.len()
        );
        assert!(detail.starts_with("npm ERR! code E401"), "keeps the start");
        assert!(detail.ends_with("npm ERR! end"), "keeps the end");
        assert_eq!(failure_detail("  \n "), "");
        assert_eq!(failure_detail(" plain error \n"), "plain error");
    }

    /// Review R1 P1: versions a successful probe keeps are redacted and bounded.
    #[test]
    fn probed_runtime_versions_are_checked() {
        let token = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
        let long = "z".repeat(10_000);
        let kept = extract_version_token(&format!("Authorization: Bearer {token} {long}")).unwrap();
        assert!(!kept.contains(token), "version kept a token");
        assert!(kept.len() <= MAX_VERSION_TEXT_BYTES, "{} bytes", kept.len());
        assert_eq!(
            extract_version_token("2.1.3 (Claude Code)").as_deref(),
            Some("2.1.3")
        );
        assert!(
            !extract_version_token(&format!("{{\"version\":\"Bearer {token}\"}}"))
                .expect("version")
                .contains(token)
        );
    }

    #[tokio::test]
    async fn unavailable_remote_server_suppresses_runtimes() {
        let target = mk_target("remote", "remote", "remote", false, &[]);
        let backend = MockFleetBackend::new(vec![MockTargetBehavior {
            target: target.clone(),
            servers: Err("GOAT server unavailable".into()),
            runtimes: Ok(vec![mk_cli("codex", "1.0.0", "2.0.0")]),
            probe_delay: None,
            hang_probe: false,
        }]);
        let TargetProbeOutcome::Completed {
            servers,
            runtimes,
            errors,
            ..
        } = probe_single_target(&backend, &target, true).await
        else {
            panic!("probe incomplete")
        };
        assert!(servers.is_empty());
        assert!(runtimes.is_empty());
        assert!(
            errors
                .iter()
                .any(|e| e.error.contains("GOAT server unavailable"))
        );
    }

    #[test]
    fn answering_host_status_requires_true_running_field() {
        assert_eq!(
            parse_answering_host_status(r#"{"running":true,"version":"1.2.3"}"#),
            Ok(Some("1.2.3".into()))
        );
        assert_eq!(parse_answering_host_status(r#"{"running":true}"#), Ok(None));
        for raw in [
            r#"{"running":false}"#,
            r#"{}"#,
            r#"{"running":"true"}"#,
            "not json",
        ] {
            assert!(parse_answering_host_status(raw).is_err(), "{raw}");
        }
    }

    fn mk_opencodex(
        role: Option<OpenCodexRole>,
        current: &str,
        available: &str,
    ) -> RuntimeProbeSnapshot {
        RuntimeProbeSnapshot {
            runtime: OPENCODEX_RUNTIME.to_string(),
            kind: FleetRuntimeKind::Opencodex,
            open_codex_role: role,
            current_version: Some(current.to_string()),
            available_version: Some(available.to_string()),
            selectable: true,
            reason: None,
        }
    }

    #[tokio::test]
    async fn fleet_check_scans_local_and_remotes_in_parallel_with_bounded_concurrency() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "This Machine", true, &["localhost"]),
                servers: Ok(vec![
                    mk_server(FleetServerKind::DesktopApp, "1.0.0", "1.1.0"),
                    mk_server(FleetServerKind::HostServer, "1.0.0", "1.1.0"),
                ]),
                runtimes: Ok(vec![
                    mk_cli("codex", "0.5.0", "0.6.0"),
                    mk_opencodex(Some(OpenCodexRole::Home), "0.9.0", "0.10.0"),
                ]),
                probe_delay: Some(Duration::from_millis(25)),
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("alpha", "alpha", "Alpha", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![
                    mk_cli("claude", "2.0.0", "2.1.0"),
                    mk_opencodex(Some(OpenCodexRole::Child), "0.9.0", "0.10.0"),
                ]),
                probe_delay: Some(Duration::from_millis(25)),
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("beta", "beta", "Beta", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.1.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![mk_cli("agy", "1.0.0", "1.2.0")]),
                probe_delay: Some(Duration::from_millis(25)),
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("gamma", "gamma", "Gamma", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![mk_cli("cursor", "0.1.0", "0.2.0")]),
                probe_delay: Some(Duration::from_millis(25)),
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("delta", "delta", "Delta", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![mk_cli("opencode", "0.3.0", "0.4.0")]),
                probe_delay: Some(Duration::from_millis(25)),
                hang_probe: false,
            },
        ];

        let backend = Arc::new(MockFleetBackend::new(behaviors));
        let updater = FleetUpdater::with_config(
            Arc::clone(&backend) as Arc<dyn FleetBackend>,
            FleetUpdaterConfig {
                max_concurrency: 2,
                per_host_timeout: Duration::from_secs(5),
                check_soft_budget: Duration::from_secs(5),
                ..FleetUpdaterConfig::default()
            },
        );

        let result = updater.check(true, None).await;

        assert!(!result.checking_more);
        assert!(result.timed_out_hosts.is_empty());
        assert!(result.errors.is_empty());

        let peak = backend.peak_probes.load(Ordering::SeqCst);
        assert!(
            peak <= 2,
            "expected peak concurrent probes <= 2, observed {peak}"
        );
        assert!(peak >= 1);

        // Local entries must appear first (DesktopApp then HostServer), followed by remotes alphabetically.
        let server_ids: Vec<&str> = result
            .app_and_servers
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(
            server_ids,
            vec![
                "local:desktop",
                "local:server",
                "alpha:server",
                "beta:server",
                "delta:server",
                "gamma:server",
            ]
        );
        assert!(result.app_and_servers[0].is_local);
        assert_eq!(result.app_and_servers[0].kind, FleetServerKind::DesktopApp);
        assert!(result.app_and_servers[1].is_local);
        assert_eq!(result.app_and_servers[1].kind, FleetServerKind::HostServer);
        // Beta is already at 1.1.0 -> update_available == false.
        let beta = result
            .app_and_servers
            .iter()
            .find(|e| e.id == "beta:server")
            .unwrap();
        assert!(!beta.update_available);

        // Verify provider CLIs and OpenCodex roles are present.
        let local_ocx = result
            .runtimes
            .iter()
            .find(|r| r.id == "local:opencodex")
            .unwrap();
        assert_eq!(local_ocx.kind, FleetRuntimeKind::Opencodex);
        assert_eq!(local_ocx.open_codex_role, Some(OpenCodexRole::Home));

        let alpha_ocx = result
            .runtimes
            .iter()
            .find(|r| r.id == "alpha:opencodex")
            .unwrap();
        assert_eq!(alpha_ocx.kind, FleetRuntimeKind::Opencodex);
        assert_eq!(alpha_ocx.open_codex_role, Some(OpenCodexRole::Child));

        assert!(result.runtimes.iter().any(|r| {
            r.id == "local:codex" && r.kind == FleetRuntimeKind::ProviderCli && r.update_available
        }));
    }

    #[tokio::test]
    async fn concurrent_checks_share_discovery_and_probe() {
        let mut backend = MockFleetBackend::new(vec![MockTargetBehavior {
            target: mk_target("one", "one", "One", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        }]);
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        backend.discovery_pause = Some((entered.clone(), release.clone()));
        let backend = Arc::new(backend);
        let updater = Arc::new(FleetUpdater::new(backend.clone()));
        let first_updater = updater.clone();
        let first = tokio::spawn(async move { first_updater.check(false, None).await });
        tokio::time::timeout(Duration::from_secs(10), entered.notified())
            .await
            .unwrap();
        let mut second = Box::pin(updater.check(false, None));
        assert!(futures_util::poll!(second.as_mut()).is_pending());
        assert_eq!(backend.discovery_count.load(Ordering::SeqCst), 1);
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(10), first)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), second)
            .await
            .unwrap();
        assert_eq!(backend.discovery_count.load(Ordering::SeqCst), 1);
        assert_eq!(backend.probe_count("one"), 1);
    }

    #[tokio::test]
    async fn slow_fleet_probe_survives_repeated_checks() {
        tokio::time::pause();
        let backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
            target: mk_target("slow-box", "slow-box", "Slow Box", false, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "1.0.0",
                "1.1.0",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: Some(Duration::from_secs(20)),
            hang_probe: false,
        }]));
        let updater = FleetUpdater::with_config(
            backend.clone(),
            FleetUpdaterConfig {
                per_host_timeout: Duration::from_secs(30),
                check_soft_budget: Duration::from_secs(5),
                ..FleetUpdaterConfig::default()
            },
        );
        assert!(updater.check(false, None).await.checking_more);
        assert!(updater.check(false, None).await.checking_more);
        tokio::time::advance(Duration::from_secs(10)).await;
        let result = updater.check(false, None).await;
        assert!(!result.checking_more);
        assert!(
            result
                .app_and_servers
                .iter()
                .any(|row| row.host == "slow-box")
        );
        assert_eq!(backend.probe_count("slow-box"), 1);
    }

    #[tokio::test]
    async fn long_queued_scan_keeps_earlier_results_across_polls() {
        tokio::time::pause();
        let behaviors = ["a", "b", "c"]
            .into_iter()
            .map(|host| MockTargetBehavior {
                target: mk_target(host, host, host, false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: Some(Duration::from_secs(40)),
                hang_probe: false,
            })
            .collect();
        let backend = Arc::new(MockFleetBackend::new(behaviors));
        let updater = FleetUpdater::with_config(
            backend.clone(),
            FleetUpdaterConfig {
                max_concurrency: 1,
                per_host_timeout: Duration::from_secs(60),
                check_soft_budget: Duration::from_secs(5),
                ..FleetUpdaterConfig::default()
            },
        );
        let mut final_result = None;
        for _ in 0..30 {
            let result = updater.check(false, None).await;
            if !result.checking_more {
                final_result = Some(result);
                break;
            }
        }
        assert_eq!(
            final_result
                .expect("all queued probes must complete")
                .app_and_servers
                .len(),
            3
        );
        for host in ["a", "b", "c"] {
            assert_eq!(backend.probe_count(host), 1);
        }
    }

    #[tokio::test]
    async fn timed_out_probe_is_terminal_until_targeted_retry() {
        tokio::time::pause();
        let backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
            target: mk_target("slow-box", "slow-box", "Slow Box", false, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: true,
        }]));
        let updater = FleetUpdater::with_config(
            backend.clone(),
            FleetUpdaterConfig {
                per_host_timeout: Duration::from_secs(30),
                check_soft_budget: Duration::from_secs(5),
                ..FleetUpdaterConfig::default()
            },
        );
        assert!(updater.check(false, None).await.checking_more);
        tokio::time::advance(Duration::from_secs(25)).await;
        let result = updater.check(false, None).await;
        assert!(!result.checking_more);
        assert_eq!(result.timed_out_hosts, vec!["slow-box"]);
        assert_eq!(result.errors[0].error, "Slow Box did not answer in 30 s");
        assert!(!updater.check(false, None).await.checking_more);
        assert_eq!(backend.probe_count("slow-box"), 1);
        assert!(
            updater
                .check_with_force(false, Some(vec!["slow-box".into()]), true)
                .await
                .checking_more
        );
        assert_eq!(backend.probe_count("slow-box"), 2);
    }

    #[tokio::test]
    async fn targeted_refresh_preserves_other_targets_for_apply() {
        let behaviors = ["local", "remote"]
            .into_iter()
            .map(|host| MockTargetBehavior {
                target: mk_target(host, host, host, host == "local", &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            })
            .collect();
        let backend = Arc::new(MockFleetBackend::new(behaviors));
        let updater = FleetUpdater::new(backend.clone());
        assert_eq!(updater.check(false, None).await.app_and_servers.len(), 2);
        assert_eq!(
            updater
                .check_with_force(false, Some(vec!["remote".into()]), true)
                .await
                .app_and_servers
                .len(),
            1
        );
        assert_eq!(updater.last_check().unwrap().app_and_servers.len(), 2);
        assert_eq!(backend.probe_count("local"), 1);
        assert_eq!(backend.probe_count("remote"), 2);
    }

    #[tokio::test]
    async fn fleet_check_partial_progress_on_slow_host_sets_checking_more() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "Local", true, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![mk_cli("codex", "0.5.0", "0.6.0")]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("slow-box", "slow-box", "Slow Box", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: true,
            },
        ];

        // Case 1: per-host timeout triggers before soft budget.
        let backend = Arc::new(MockFleetBackend::new(behaviors.clone()));
        let updater = FleetUpdater::with_config(
            Arc::clone(&backend) as Arc<dyn FleetBackend>,
            FleetUpdaterConfig {
                max_concurrency: 4,
                per_host_timeout: Duration::from_millis(60),
                check_soft_budget: Duration::from_secs(5),
                ..FleetUpdaterConfig::default()
            },
        );

        let result = updater.check(true, None).await;
        assert!(!result.checking_more);
        assert_eq!(result.timed_out_hosts, vec!["slow-box"]);
        assert_eq!(result.errors[0].error, "Slow Box did not answer in 0.06 s");
        assert!(
            result
                .app_and_servers
                .iter()
                .any(|s| s.id == "local:server")
        );
        assert!(result.runtimes.iter().any(|r| r.id == "local:codex"));

        // Case 2: overall check_soft_budget fires before per_host_timeout.
        let backend_budget = Arc::new(MockFleetBackend::new(behaviors));
        let updater_budget = FleetUpdater::with_config(
            Arc::clone(&backend_budget) as Arc<dyn FleetBackend>,
            FleetUpdaterConfig {
                max_concurrency: 4,
                per_host_timeout: Duration::from_secs(10),
                check_soft_budget: Duration::from_millis(60),
                ..FleetUpdaterConfig::default()
            },
        );
        let budget_result = updater_budget.check(true, None).await;
        assert!(budget_result.checking_more);
        assert!(budget_result.timed_out_hosts.is_empty());
        assert!(
            budget_result
                .app_and_servers
                .iter()
                .any(|s| s.id == "local:server")
        );
    }

    #[tokio::test]
    async fn fleet_check_deduplicates_aliases_across_pen_and_ssh() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "Local", true, &["localhost"]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target(
                    "pen-mac-studio",
                    "pen-mac-studio",
                    "Mac Studio",
                    false,
                    &["mac-studio", "mac-studio.ts.net"],
                ),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target(
                    "mac-studio",
                    "mac-studio",
                    "mac-studio",
                    false,
                    &["MAC-STUDIO."],
                ),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
        ];

        let backend = Arc::new(MockFleetBackend::new(behaviors));
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        let result = updater.check(false, None).await;

        assert_eq!(result.app_and_servers.len(), 2);
        assert_eq!(backend.probe_count("local"), 1);
        assert_eq!(
            backend.probe_count("pen-mac-studio") + backend.probe_count("mac-studio"),
            1,
            "Pen and SSH aliases for the same machine must be probed exactly once"
        );
    }

    #[tokio::test]
    async fn fleet_apply_enforces_opencodex_home_before_children_even_when_reversed() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("home-box", "home-box", "Home Box", true, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Home),
                    "0.9.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-a", "child-a", "Child A", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.9.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-b", "child-b", "Child B", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.9.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
        ];

        let backend = Arc::new(MockFleetBackend::new(behaviors));
        // Add a delay to Home so any premature concurrent Child start would interleave in the trace.
        backend.set_runtime_delay("home-box:opencodex", Duration::from_millis(30));

        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);

        // Pass children BEFORE home to verify strict reordering.
        let result = updater
            .apply(
                vec![],
                vec![
                    "child-b:opencodex".to_string(),
                    "child-a:opencodex".to_string(),
                    "home-box:opencodex".to_string(),
                ],
            )
            .await;

        assert!(result.open_codex_order_enforced);
        assert_eq!(result.succeeded, 3);
        assert_eq!(result.failed, 0);
        assert_eq!(result.skipped, 0);

        let trace = backend.trace();
        assert_eq!(trace.len(), 6);
        assert_eq!(trace[0], "start:home-box:opencodex");
        assert_eq!(trace[1], "finish:home-box:opencodex");
        let child_events = &trace[2..];
        assert!(child_events.contains(&"start:child-a:opencodex".to_string()));
        assert!(child_events.contains(&"finish:child-a:opencodex".to_string()));
        assert!(child_events.contains(&"start:child-b:opencodex".to_string()));
        assert!(child_events.contains(&"finish:child-b:opencodex".to_string()));
    }

    #[tokio::test]
    async fn fleet_apply_home_failure_fail_closed_skips_all_children() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("home-box", "home-box", "Home Box", true, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Home),
                    "0.9.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-a", "child-a", "Child A", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.9.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-b", "child-b", "Child B", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.9.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
        ];

        let backend = Arc::new(MockFleetBackend::new(behaviors));
        backend.set_runtime_outcome(
            "home-box:opencodex",
            Err("checksum mismatch on home binary".to_string()),
        );

        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        let result = updater
            .apply(
                vec![],
                vec![
                    "child-b:opencodex".to_string(),
                    "home-box:opencodex".to_string(),
                    "child-a:opencodex".to_string(),
                ],
            )
            .await;

        assert!(result.open_codex_order_enforced);
        assert_eq!(result.failed, 1);
        assert_eq!(result.skipped, 2);
        assert_eq!(result.succeeded, 0);

        // Zero Child apply calls may have been executed.
        let trace = backend.trace();
        assert_eq!(
            trace,
            vec!["start:home-box:opencodex", "finish:home-box:opencodex"]
        );

        let home_item = result
            .runtimes
            .iter()
            .find(|r| r.id == "home-box:opencodex")
            .unwrap();
        assert_eq!(home_item.status, FleetApplyItemStatus::Failed);
        assert_eq!(home_item.open_codex_role, Some(OpenCodexRole::Home));

        for child_id in ["child-a:opencodex", "child-b:opencodex"] {
            let item = result.runtimes.iter().find(|r| r.id == child_id).unwrap();
            assert_eq!(item.status, FleetApplyItemStatus::Skipped);
            assert_eq!(item.open_codex_role, Some(OpenCodexRole::Child));
            let err = item.error.as_deref().unwrap_or("");
            assert!(
                err.contains("Home failed") && err.contains("checksum mismatch"),
                "expected skip reason referencing Home failure, got: {err}"
            );
        }
    }

    #[tokio::test]
    async fn fleet_apply_updates_servers_and_provider_clis_in_place() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "Local", true, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.0.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![mk_cli("codex", "0.5.0", "0.6.0")]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("remote-1", "remote-1", "Remote 1", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "1.1.0",
                    "1.1.0",
                )]),
                runtimes: Ok(vec![mk_cli("claude", "2.0.0", "2.1.0")]),
                probe_delay: None,
                hang_probe: false,
            },
        ];

        let backend = Arc::new(MockFleetBackend::new(behaviors));
        backend.set_server_outcome(
            "remote-1:server",
            Ok(ApplyStepOutcome {
                status: FleetApplyItemStatus::AlreadyCurrent,
                from_version: Some("1.1.0".to_string()),
                to_version: Some("1.1.0".to_string()),
            }),
        );

        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        // Deliberately test bare `<target.id>` ("remote-1") resolution AND unknown target handling.
        let result = updater
            .apply(
                vec![
                    "local:server".to_string(),
                    "remote-1".to_string(),
                    "ghost:server".to_string(),
                ],
                vec!["local:codex".to_string(), "remote-1:claude".to_string()],
            )
            .await;

        assert!(result.open_codex_order_enforced);
        assert_eq!(result.servers.len(), 3);
        assert_eq!(result.servers[0].id, "local:server");
        assert_eq!(result.servers[0].status, FleetApplyItemStatus::Updated);
        assert_eq!(result.servers[0].to_version.as_deref(), Some("1.1.0"));

        assert_eq!(result.servers[1].id, "remote-1:server");
        assert_eq!(
            result.servers[1].status,
            FleetApplyItemStatus::AlreadyCurrent
        );

        assert_eq!(result.servers[2].id, "ghost:server");
        assert_eq!(result.servers[2].status, FleetApplyItemStatus::Failed);
        assert!(
            result.servers[2]
                .error
                .as_deref()
                .unwrap_or("")
                .contains("unknown update target")
        );

        assert_eq!(result.runtimes.len(), 2);
        assert_eq!(result.runtimes[0].id, "local:codex");
        assert_eq!(result.runtimes[0].status, FleetApplyItemStatus::Updated);
        assert_eq!(result.runtimes[1].id, "remote-1:claude");
        assert_eq!(result.runtimes[1].status, FleetApplyItemStatus::Updated);

        assert_eq!(result.succeeded, 4);
        assert_eq!(result.failed, 1);
        assert_eq!(result.skipped, 0);
    }

    use super::super::opencodex_child_sync::{ChildSyncAnswer, ChildSyncer};

    const LINK_A: &str = "lnk_0000000000000a0a";
    const LINK_B: &str = "lnk_0000000000000b0b";
    /// The Home's `ocx link status --json` for child-a and child-b.
    const CHILD_LINKS: &str = r#"{"links":[{"id":"lnk_0000000000000a0a","alias":"child-a","direction":"hub-initiated","state":"connected"},{"id":"lnk_0000000000000b0b","alias":"child-b","direction":"hub-initiated","state":"connected"}]}"#;

    /// Stands in for the host's Pen side: answers per Child and records what it was asked.
    struct PenSyncerFake {
        answers: HashMap<String, ChildSyncAnswer>,
        asked: Mutex<Vec<(String, String)>>,
    }

    impl PenSyncerFake {
        fn answering(answers: &[(&str, ChildSyncAnswer)]) -> Self {
            Self {
                answers: answers
                    .iter()
                    .map(|(h, a)| ((*h).to_owned(), a.clone()))
                    .collect(),
                asked: Mutex::new(Vec::new()),
            }
        }
        fn asked(&self) -> Vec<(String, String)> {
            let mut asked = self.asked.lock().unwrap().clone();
            asked.sort();
            asked
        }
    }

    #[async_trait]
    impl ChildSyncer for PenSyncerFake {
        async fn child_sync(
            &self,
            child: &FleetTarget,
            link_id: &str,
            _deadline: Duration,
        ) -> ChildSyncAnswer {
            self.asked
                .lock()
                .unwrap()
                .push((child.host.clone(), link_id.to_owned()));
            self.answers[&child.host].clone()
        }
    }

    /// The Child side: admission stays closed (the hold lives) while `ocx` runs, also past the deadline, when the
    /// answer is unknown; the hold goes only when `ocx` ends.
    #[tokio::test(start_paused = true)]
    async fn a_bound_child_sync_holds_new_work_until_ocx_ends() {
        let backend = Arc::new(MockFleetBackend::new(Vec::new()));
        let (end, done) = tokio::sync::oneshot::channel();
        *backend.bound_sync.lock().unwrap() = Some(done);
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        let hold = Arc::new(());
        let outcome = updater
            .run_bound_child_sync(LINK_A, Box::new(Arc::clone(&hold)))
            .await;
        assert_eq!(
            outcome,
            OpenCodexChildSyncOutcome::Unknown {
                cause: goat2_contracts::OpenCodexSyncUnknownCauseKnown::TimedOut.into()
            }
        );
        assert_eq!(backend.trace(), vec![format!("bound-sync:{LINK_A}")]);
        assert_eq!(
            Arc::strong_count(&hold),
            2,
            "ocx still runs: new work stays held"
        );
        end.send(Ok(BoundSyncEnd {
            code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
            failure: String::new(),
        }))
        .unwrap();
        for _ in 0..100 {
            if Arc::strong_count(&hold) == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(Arc::strong_count(&hold), 1, "ocx ended: the hold is gone");

        // Refused by the link check: typed, and the hold goes with the answer.
        let (end, done) = tokio::sync::oneshot::channel();
        *backend.bound_sync.lock().unwrap() = Some(done);
        end.send(Ok(BoundSyncEnd {
            code: Some(5),
            stdout: String::new(),
            stderr: "{\"phase\":\"child_link_mismatch\",\"reason\":\"disconnected\"}\n".to_owned(),
            failure: "exited with code 5".to_owned(),
        }))
        .unwrap();
        let hold = Arc::new(());
        let outcome = updater
            .run_bound_child_sync(LINK_A, Box::new(Arc::clone(&hold)))
            .await;
        assert!(
            matches!(outcome, OpenCodexChildSyncOutcome::LinkMismatch { ref reason } if reason.as_str() == "disconnected"),
            "{outcome:?}"
        );
        assert_eq!(Arc::strong_count(&hold), 1);

        // A malformed link id runs nothing.
        let outcome = updater.run_bound_child_sync("lnk_x", Box::new(())).await;
        assert!(matches!(outcome, OpenCodexChildSyncOutcome::Failed { .. }));
        assert_eq!(backend.trace().len(), 2);
    }

    /// Review r1: one fenced sync at a time on a Child (a second Home request is busy, nothing runs), and a hung ocx
    /// does not hold the machine's work past the ceiling.
    #[tokio::test(start_paused = true)]
    async fn a_child_runs_one_bound_sync_at_a_time_and_a_hung_one_releases_the_hold() {
        let backend = Arc::new(MockFleetBackend::new(Vec::new()));
        let (end, done) = tokio::sync::oneshot::channel();
        *backend.bound_sync.lock().unwrap() = Some(done);
        let updater = Arc::new(FleetUpdater::new(
            Arc::clone(&backend) as Arc<dyn FleetBackend>
        ));
        let hold = Arc::new(());
        let first = {
            let updater = Arc::clone(&updater);
            let hold = Arc::clone(&hold);
            tokio::spawn(async move { updater.run_bound_child_sync(LINK_A, Box::new(hold)).await })
        };
        for _ in 0..100 {
            if backend.trace().len() == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(backend.trace().len(), 1);
        let second = updater.run_bound_child_sync(LINK_A, Box::new(())).await;
        assert!(
            matches!(&second, OpenCodexChildSyncOutcome::Deferred { reason, .. } if reason.as_str() == "busy"),
            "{second:?}"
        );
        assert_eq!(backend.trace().len(), 1, "the second request ran nothing");
        // ocx never ends: unknown at the deadline, and the hold goes at the ceiling.
        assert!(matches!(
            first.await.unwrap(),
            OpenCodexChildSyncOutcome::Unknown { .. }
        ));
        assert_eq!(Arc::strong_count(&hold), 2);
        tokio::time::sleep(super::super::opencodex_child_sync::HOLD_CEILING).await;
        for _ in 0..100 {
            if Arc::strong_count(&hold) == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(
            Arc::strong_count(&hold),
            1,
            "past the ceiling new work is admitted again"
        );
        drop(end);
    }

    fn home_and_children() -> Vec<MockTargetBehavior> {
        let opencodex = |id: &str, label: &str, local: bool, role| MockTargetBehavior {
            target: mk_target(id, id, label, local, &[]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(Some(role), "0.10.0", "0.10.0")]),
            probe_delay: None,
            hang_probe: false,
        };
        vec![
            opencodex("home-box", "Home Box", true, OpenCodexRole::Home),
            opencodex("child-a", "Child A", false, OpenCodexRole::Child),
            opencodex("child-b", "Child B", false, OpenCodexRole::Child),
        ]
    }

    #[tokio::test]
    async fn opencodex_sync_syncs_home_then_children_and_reports_models_loaded() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("home-box", "home-box", "Home Box", true, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Home),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-a", "child-a", "Child A", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-b", "child-b", "Child B", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("plain-box", "plain-box", "Plain Box", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_cli("codex", "0.6.0", "0.6.0")]),
                probe_delay: None,
                hang_probe: false,
            },
        ];

        let backend = Arc::new(MockFleetBackend::new(behaviors));
        backend.set_sync_delay("home-box", Duration::from_millis(30));
        backend.set_sync_outcome("home-box", Ok(14));
        backend.set_sync_outcome("child-a", Ok(14));
        backend.set_sync_outcome("child-b", Ok(14));

        backend.set_home_links(CHILD_LINKS);
        let syncer = Arc::new(PenSyncerFake::answering(&[
            (
                "child-a",
                ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 14 }),
            ),
            (
                "child-b",
                ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 14 }),
            ),
        ]));
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        updater.set_child_syncer(syncer.clone());
        let result = updater.opencodex_sync(None).await;

        assert_eq!(result.home_host.as_deref(), Some("home-box"));
        assert_eq!(result.synced_hosts, vec!["home-box", "child-a", "child-b"]);
        assert!(result.failed_hosts.is_empty());
        assert!(result.deferred_hosts.is_empty() && result.unknown_hosts.is_empty());
        assert_eq!(result.models_loaded, 14);

        // P1-03.1: the Home syncs itself first; each Child is asked over Pen for this Home's link to it, and no
        // `ocx sync` runs here on a Child's behalf.
        assert_eq!(
            backend.trace(),
            vec!["start:home-box:home", "finish:home-box:home"]
        );
        assert_eq!(
            syncer.asked(),
            vec![
                ("child-a".to_owned(), LINK_A.to_owned()),
                ("child-b".to_owned(), LINK_B.to_owned())
            ]
        );
    }

    /// P1-03.1 (GOAT 1 #3004): a Child's `ocx sync` restarts its OpenCodex runtime and ends the turns it relays. A host
    /// that cannot reach its Children over Pen (nothing there can hold their work) never runs it for them: they are
    /// deferred as not fenced. Before, the Home ran `ocx sync` on every Child over SSH.
    #[tokio::test]
    async fn opencodex_sync_never_runs_an_unfenced_child_sync() {
        let backend = Arc::new(MockFleetBackend::new(home_and_children()));
        backend.set_sync_outcome("home-box", Ok(14));
        backend.set_sync_outcome("child-a", Ok(14));
        backend.set_sync_outcome("child-b", Ok(14));
        backend.set_home_links(CHILD_LINKS);
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        let result = updater.opencodex_sync(None).await;

        assert_eq!(result.synced_hosts, vec!["home-box"]);
        assert_eq!(
            backend.trace(),
            vec!["start:home-box:home", "finish:home-box:home"]
        );
        let deferred: Vec<_> = result
            .deferred_hosts
            .iter()
            .map(|d| (d.host.as_str(), d.reason.as_str()))
            .collect();
        assert_eq!(
            deferred,
            vec![("child-a", "not_fenced"), ("child-b", "not_fenced")]
        );
    }

    /// A busy Child, a Child on another link, and one whose answer never came each land in their own list; none is
    /// reported as synced, and none is retried.
    #[tokio::test]
    async fn opencodex_sync_reports_busy_mismatched_and_unknown_children_apart() {
        let backend = Arc::new(MockFleetBackend::new(home_and_children()));
        backend.set_sync_outcome("home-box", Ok(14));
        backend.set_home_links(CHILD_LINKS);
        let syncer = Arc::new(PenSyncerFake::answering(&[
            (
                "child-a",
                ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Deferred {
                    reason: goat2_contracts::OpenCodexSyncDeferralKnown::Busy.into(),
                    busy_threads: Some(3),
                }),
            ),
            (
                "child-b",
                ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::LinkMismatch {
                    reason: goat2_contracts::OpenCodexLinkMismatchReasonKnown::OtherLink.into(),
                }),
            ),
        ]));
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        updater.set_child_syncer(syncer.clone());
        let result = updater.opencodex_sync(None).await;
        assert_eq!(result.synced_hosts, vec!["home-box"]);
        assert_eq!(result.deferred_hosts.len(), 1);
        assert_eq!(result.deferred_hosts[0].host, "child-a");
        assert_eq!(result.deferred_hosts[0].busy_threads, Some(3));
        assert_eq!(result.failed_hosts.len(), 1);
        assert_eq!(
            result.failed_hosts[0]
                .link_mismatch
                .as_ref()
                .map(|m| m.as_str()),
            Some("other_link")
        );

        let syncer = Arc::new(PenSyncerFake::answering(&[
            (
                "child-a",
                ChildSyncAnswer::Lost(
                    goat2_contracts::OpenCodexSyncUnknownCauseKnown::StreamLost.into(),
                ),
            ),
            (
                "child-b",
                ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 9 }),
            ),
        ]));
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        updater.set_child_syncer(syncer.clone());
        let result = updater.opencodex_sync(None).await;
        assert_eq!(result.synced_hosts, vec!["home-box", "child-b"]);
        assert_eq!(result.unknown_hosts.len(), 1);
        assert_eq!(result.unknown_hosts[0].host, "child-a");
        assert_eq!(result.unknown_hosts[0].cause.as_str(), "stream_lost");
        // Asked once each: an unknown outcome is never retried.
        assert_eq!(syncer.asked().len(), 2);
    }

    #[tokio::test]
    async fn opencodex_sync_home_failure_fail_closed_skips_children() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("home-box", "home-box", "Home Box", true, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Home),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-a", "child-a", "Child A", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-b", "child-b", "Child B", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
        ];

        let backend = Arc::new(MockFleetBackend::new(behaviors));
        backend.set_sync_outcome("home-box", Err("ocx daemon unreachable".to_string()));
        backend.set_sync_outcome("child-a", Ok(14));
        backend.set_sync_outcome("child-b", Ok(14));

        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        let result = updater.opencodex_sync(None).await;

        assert_eq!(result.home_host.as_deref(), Some("home-box"));
        assert!(result.synced_hosts.is_empty());
        assert_eq!(result.models_loaded, 0);
        assert_eq!(result.failed_hosts.len(), 3);

        // Zero Child sync calls may have run.
        let trace = backend.trace();
        assert_eq!(trace, vec!["start:home-box:home", "finish:home-box:home"]);

        assert_eq!(result.failed_hosts[0].host, "home-box");
        assert_eq!(result.failed_hosts[0].role, Some(OpenCodexRole::Home));
        for child_failure in &result.failed_hosts[1..] {
            assert_eq!(child_failure.role, Some(OpenCodexRole::Child));
            assert!(
                child_failure
                    .error
                    .contains("skipped because OpenCodex Home sync failed")
            );
        }
    }

    #[tokio::test]
    async fn opencodex_sync_partial_child_failure_reports_failed_host() {
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("home-box", "home-box", "Home Box", true, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Home),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-a", "child-a", "Child A", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-b", "child-b", "Child B", false, &[]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "0.10.0",
                    "0.10.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
        ];

        let backend = Arc::new(MockFleetBackend::new(behaviors));
        backend.set_sync_outcome("home-box", Ok(10));
        backend.set_home_links(CHILD_LINKS);
        let syncer = Arc::new(PenSyncerFake::answering(&[
            (
                "child-a",
                ChildSyncAnswer::Unreachable("ssh connection reset".to_string()),
            ),
            (
                "child-b",
                ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 10 }),
            ),
        ]));

        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        updater.set_child_syncer(syncer);
        let result = updater.opencodex_sync(None).await;

        assert_eq!(result.home_host.as_deref(), Some("home-box"));
        assert_eq!(result.synced_hosts, vec!["home-box", "child-b"]);
        assert_eq!(result.models_loaded, 10);
        assert_eq!(result.failed_hosts.len(), 1);
        assert_eq!(result.failed_hosts[0].host, "child-a");
        assert_eq!(result.failed_hosts[0].role, Some(OpenCodexRole::Child));
        assert!(
            result.failed_hosts[0]
                .error
                .contains("ssh connection reset")
        );
    }

    #[tokio::test]
    async fn fleet_apply_refuses_unknown_version_or_unselectable_instead_of_faking_already_current()
    {
        let backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
            target: mk_target("local", "local", "Home", true, &["local"]),
            servers: Ok(vec![ServerProbeSnapshot {
                kind: FleetServerKind::HostServer,
                platform: "linux-x64".into(),
                current_version: Some("0.1.0".into()),
                available_version: None,
                selectable: false,
                reason: Some("unable to determine latest release version".into()),
            }]),
            runtimes: Ok(vec![RuntimeProbeSnapshot {
                runtime: "codex".into(),
                kind: FleetRuntimeKind::ProviderCli,
                open_codex_role: None,
                current_version: Some("0.167.0".into()),
                available_version: None,
                selectable: false,
                reason: Some("latest_version_unknown".into()),
            }]),
            probe_delay: None,
            hang_probe: false,
        }]));
        let updater = FleetUpdater::new(backend.clone());
        let check = updater.check(true, None).await;
        assert!(!check.app_and_servers[0].selectable);
        assert!(!check.runtimes[0].selectable);

        let res = updater
            .apply(vec!["local:server".into()], vec!["local:codex".into()])
            .await;
        assert_eq!(res.succeeded, 0, "unknown version must never fake success");
        assert_eq!(res.failed, 2);
        assert_eq!(res.servers[0].status, FleetApplyItemStatus::Failed);
        assert_eq!(res.runtimes[0].status, FleetApplyItemStatus::Failed);
        assert!(
            backend.trace().is_empty(),
            "non-selectable unknown targets must not invoke apply"
        );
    }

    #[tokio::test]
    async fn fleet_apply_child_only_fails_closed_when_home_missing_or_outdated_and_allows_when_home_current()
     {
        // Case 1: Home is missing/unreachable -> Child-only apply MUST skip Child fail-closed.
        let missing_home_backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
            target: mk_target("child-1", "child-1", "Child 1", false, &["child-1"]),
            servers: Ok(vec![]),
            runtimes: Ok(vec![mk_opencodex(
                Some(OpenCodexRole::Child),
                "2.97.0",
                "2.98.0",
            )]),
            probe_delay: None,
            hang_probe: false,
        }]));
        let updater1 = FleetUpdater::new(missing_home_backend.clone());
        let res1 = updater1
            .apply(vec![], vec!["child-1:opencodex".into()])
            .await;
        assert!(res1.open_codex_order_enforced);
        assert_eq!(res1.skipped, 1);
        assert_eq!(res1.succeeded, 0);
        assert_eq!(res1.runtimes[0].status, FleetApplyItemStatus::Skipped);
        assert!(
            missing_home_backend.trace().is_empty(),
            "Child must not execute when Home is missing"
        );

        // Case 2: Home exists in fleet but is outdated and NOT selected -> Child-only apply skips fail-closed.
        let outdated_home_backend = Arc::new(MockFleetBackend::new(vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "Home", true, &["local"]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Home),
                    "2.97.0",
                    "2.98.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-1", "child-1", "Child 1", false, &["child-1"]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "2.97.0",
                    "2.98.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
        ]));
        let updater2 = FleetUpdater::new(outdated_home_backend.clone());
        let res2 = updater2
            .apply(vec![], vec!["child-1:opencodex".into()])
            .await;
        assert_eq!(res2.skipped, 1);
        assert_eq!(res2.succeeded, 0);
        assert!(
            outdated_home_backend.trace().is_empty(),
            "Child must not execute ahead of an outdated Home"
        );

        // Case 3: Home is confirmed present AND already up to date -> Child-only apply succeeds.
        let current_home_backend = Arc::new(MockFleetBackend::new(vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "Home", true, &["local"]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Home),
                    "2.98.0",
                    "2.98.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-1", "child-1", "Child 1", false, &["child-1"]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "2.97.0",
                    "2.98.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
        ]));
        let updater3 = FleetUpdater::new(current_home_backend.clone());
        let res3 = updater3
            .apply(vec![], vec!["child-1:opencodex".into()])
            .await;
        assert_eq!(res3.succeeded, 1);
        assert_eq!(res3.skipped, 0);
        assert_eq!(res3.runtimes[0].status, FleetApplyItemStatus::Updated);
    }

    #[tokio::test]
    async fn opencodex_sync_missing_or_probe_failed_home_fails_closed_without_syncing_children() {
        let backend = Arc::new(MockFleetBackend::new(vec![
            MockTargetBehavior {
                target: mk_target("home-box", "home-box", "Home Box", false, &["home-box"]),
                servers: Ok(vec![]),
                runtimes: Err("ssh connection refused".into()),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("child-1", "child-1", "Child 1", false, &["child-1"]),
                servers: Ok(vec![]),
                runtimes: Ok(vec![mk_opencodex(
                    Some(OpenCodexRole::Child),
                    "2.98.0",
                    "2.98.0",
                )]),
                probe_delay: None,
                hang_probe: false,
            },
        ]));
        let updater = FleetUpdater::new(backend.clone());
        let res = updater.opencodex_sync(None).await;
        assert_eq!(res.home_host, None);
        assert!(
            res.synced_hosts.is_empty(),
            "Children must not sync without confirmed Home"
        );
        assert_eq!(res.models_loaded, 0);
        assert!(
            backend.trace().is_empty(),
            "sync_opencodex must never be called on Children when Home probe failed"
        );
        assert!(
            res.failed_hosts
                .iter()
                .any(|f| f.host == "child-1" && f.role == Some(OpenCodexRole::Child))
        );
        assert!(res.failed_hosts.iter().any(|f| f.host == "home-box"));
    }

    #[tokio::test]
    async fn live_backend_resolves_real_server_and_runtime_versions_from_http_and_fails_closed_when_unknown()
     {
        use axum::{Router, routing::get};

        let app = Router::new()
            .route("/latest", get(|| async { "0.9.5\n" }))
            .route(
                "/{pkg}/latest",
                get(
                    |axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                        if pkg == "@openai/codex" || pkg == "@openai%2fcodex" {
                            (
                                axum::http::StatusCode::OK,
                                r#"{"name":"@openai/codex","version":"0.170.0"}"#,
                            )
                        } else {
                            (
                                axum::http::StatusCode::NOT_FOUND,
                                r#"{"error":"not found"}"#,
                            )
                        }
                    },
                ),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let backend =
            LiveFleetBackend::new("Local Box", "0.9.0", Some(base.clone()), Arc::new(Vec::new))
                .with_ssh_config_path(None)
                .with_npm_registry_base_url(base);

        // Server probe resolves real latest version 0.9.5 vs current 0.9.0 -> selectable = true.
        let local_target = mk_target("local", "local", "Local Box", true, &["local"]);
        let server_snaps = backend.probe_server(&local_target).await.unwrap();
        let host_snap = server_snaps
            .iter()
            .find(|s| s.kind == FleetServerKind::HostServer)
            .expect("host server snap");
        assert_eq!(host_snap.available_version.as_deref(), Some("0.9.5"));
        assert!(host_snap.selectable);
        assert_eq!(host_snap.reason, None);

        // Runtime lookup resolves real npm version for codex; a 404 package reads as an unreachable feed.
        assert_eq!(
            backend.fetch_latest_runtime_version("codex", None).await,
            Ok("0.170.0".to_string())
        );
        assert_eq!(
            backend.fetch_latest_runtime_version("claude", None).await,
            Err(LatestVersionMiss::FeedUnreachable)
        );

        // Apply on unknown-version entry fails closed instead of returning AlreadyCurrent.
        let unknown_entry = FleetRuntimeUpdateEntry {
            id: "local:claude".into(),
            host: "local".into(),
            machine_label: "Local Box".into(),
            runtime: "claude".into(),
            kind: FleetRuntimeKind::ProviderCli,
            open_codex_role: None,
            current_version: Some("1.0.0".into()),
            available_version: None,
            update_available: false,
            selectable: false,
            reason: Some("latest_version_unknown".into()),
        };
        let err = backend
            .apply_runtime_update(&local_target, &unknown_entry)
            .await
            .unwrap_err();
        assert!(err.contains("unknown"), "unexpected error: {err}");

        server_handle.abort();
    }
    /// The fleet finds the newest server release as `goat2 update` does: a nightly host feed names
    /// it by tag, and a stable base's `latest` may answer with a redirect, as GitHub's
    /// `releases/latest/download/latest` does.
    #[tokio::test]
    async fn the_server_release_comes_from_a_host_feed_or_a_redirecting_latest() {
        use axum::routing::get;
        let tag = "goat2-v0.2.0-nightly.20261204.1";
        let feed = serde_json::json!({
            "schemaVersion": 1,
            "tag": tag,
            "version": "0.2.0-nightly.20261204.1",
            "channel": "nightly",
            "commit": "0".repeat(40),
            "shortSha": "0".repeat(12),
            "sha256sumsUrl": "https://github.com/goat-si/goat2-releases/releases/download/x/SHA256SUMS",
            "archives": {},
        })
        .to_string();
        let app = axum::Router::new()
            .route(
                "/main/feeds/host-nightly.json",
                get(move || {
                    let feed = feed.clone();
                    async move { feed }
                }),
            )
            .route(
                "/releases/latest/download/latest",
                get(|| async {
                    (
                        axum::http::StatusCode::FOUND,
                        [(
                            axum::http::header::LOCATION,
                            // GitHub redirects to a signed asset URL with a query string.
                            "/releases/download/goat2-v0.3.0/latest?X-Amz-Signature=abc&response-content-disposition=attachment",
                        )],
                    )
                }),
            )
            .route(
                "/releases/download/goat2-v0.3.0/latest",
                get(|| async { "goat2-v0.3.0\n" }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let nightly = LiveFleetBackend::new(
            "Local Box",
            "goat2-v0.1.0-nightly.20261201.1",
            Some(format!("http://{addr}/main/feeds/host-nightly.json")),
            Arc::new(Vec::new),
        );
        assert_eq!(
            nightly.fetch_latest_server_version().await.as_deref(),
            Some(tag)
        );

        let stable = LiveFleetBackend::new(
            "Local Box",
            "goat2-v0.2.0",
            Some(format!("http://{addr}/releases/latest/download/")),
            Arc::new(Vec::new),
        );
        assert_eq!(
            stable.fetch_latest_server_version().await.as_deref(),
            Some("goat2-v0.3.0")
        );
        server.abort();
    }
    /// An older GOAT 2 release is never offered as a server update (a stale feed or latest would
    /// otherwise roll the host back through an explicit --version); other versions compare as before.
    #[test]
    fn an_older_release_is_not_an_update() {
        let now = "goat2-v0.2.0-nightly.20261204.2";
        assert!(!is_update_available(
            Some(now),
            Some("goat2-v0.2.0-nightly.20261204.1")
        ));
        assert!(!is_update_available(Some(now), Some("goat2-v0.1.9")));
        assert!(!is_update_available(Some(now), Some(now)));
        assert!(is_update_available(
            Some(now),
            Some("goat2-v0.2.0-nightly.20261205.1")
        ));
        assert!(is_update_available(Some(now), Some("goat2-v0.2.0")));
        assert!(is_update_available(Some("0.0.0+dev"), Some("goat2-v0.1.0")));
        assert!(is_update_available(Some("0.170.0"), Some("0.169.0")));
    }

    #[tokio::test]
    async fn fleet_apply_enforces_hub_before_children_for_servers_including_desktop_app_and_failure()
     {
        // 1. Hub runs an outdated DesktopApp (.3) + HostServer (.3); user selects only a Child (.3 -> .6).
        //    Child MUST be skipped fail-closed because Hub is still on .3.
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "mbp-hub", true, &[]),
                servers: Ok(vec![
                    ServerProbeSnapshot {
                        kind: FleetServerKind::DesktopApp,
                        platform: "darwin-arm64".into(),
                        current_version: Some("0.1.0-nightly.20261205.3".into()),
                        available_version: None,
                        selectable: false,
                        reason: Some("managed by desktop app updater".into()),
                    },
                    mk_server(
                        FleetServerKind::HostServer,
                        "goat2-v0.1.0-nightly.20261205.3",
                        "goat2-v0.1.0-nightly.20261205.6",
                    ),
                ]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
        ];
        let backend = Arc::new(MockFleetBackend::new(behaviors));
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        let res = updater.apply(vec!["cc-01:server".into()], vec![]).await;
        assert_eq!(res.servers.len(), 1);
        assert_eq!(res.servers[0].status, FleetApplyItemStatus::Skipped);
        assert!(
            res.servers[0]
                .error
                .as_deref()
                .unwrap_or("")
                .contains("Hub `local`"),
            "{:?}",
            res.servers[0]
        );
        assert!(
            backend.trace().is_empty(),
            "child server must not run while Hub is behind"
        );

        // 2. Headless Hub + Child selected in reversed order: Hub executes FIRST, then Child.
        let ordered_behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "hub", true, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
        ];
        let ordered_backend = Arc::new(MockFleetBackend::new(ordered_behaviors));
        let ordered_updater =
            FleetUpdater::new(Arc::clone(&ordered_backend) as Arc<dyn FleetBackend>);
        let ordered_res = ordered_updater
            .apply(vec!["cc-01:server".into(), "local:server".into()], vec![])
            .await;
        assert_eq!(ordered_res.succeeded, 2);
        let events = ordered_backend.trace();
        assert_eq!(
            events,
            vec!["server:local:server", "server:cc-01:server"],
            "Hub must apply strictly before Child even when reversed"
        );

        // 3. Hub server fails -> Child server is skipped fail-closed and never executes.
        let fail_behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "hub", true, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
        ];
        let fail_backend = Arc::new(MockFleetBackend::new(fail_behaviors));
        fail_backend.set_server_outcome("local:server", Err("ed25519 cap exceeded".into()));
        let fail_updater = FleetUpdater::new(Arc::clone(&fail_backend) as Arc<dyn FleetBackend>);
        let fail_res = fail_updater
            .apply(vec!["local:server".into(), "cc-01:server".into()], vec![])
            .await;
        assert_eq!(fail_res.failed, 1);
        assert_eq!(fail_res.skipped, 1);
        assert_eq!(fail_res.servers[1].status, FleetApplyItemStatus::Skipped);
        assert_eq!(fail_backend.trace(), vec!["server:local:server"]);
    }

    #[tokio::test]
    async fn fleet_apply_empty_hub_hosts_fails_closed_for_remote_child() {
        // Local Hub probe fails so snapshot has only remote child server and hub_hosts is empty.
        // Remote child MUST NOT be promoted to hub_servers or updated without Hub confirmation.
        let behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "mbp-hub", true, &[]),
                servers: Err("local hub probe timed out".into()),
                runtimes: Err("local hub probe timed out".into()),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
        ];
        let backend = Arc::new(MockFleetBackend::new(behaviors));
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        let res = updater.apply(vec!["cc-01:server".into()], vec![]).await;
        assert_eq!(res.servers.len(), 1);
        assert_eq!(res.succeeded, 0, "remote child must not update without Hub");
        assert_eq!(res.skipped, 1);
        assert_eq!(res.servers[0].status, FleetApplyItemStatus::Skipped);
        let err = res.servers[0].error.as_deref().unwrap_or("");
        assert!(
            err.contains("Hub") && err.contains("unavailable"),
            "expected fail-closed Hub unavailable reason, got: {err}"
        );
        assert!(
            backend.trace().is_empty(),
            "remote child apply must not execute when Hub status is unavailable: {:?}",
            backend.trace()
        );
    }

    #[tokio::test]
    async fn fleet_apply_blank_or_none_child_available_version_fails_closed() {
        // 1. Outdated Hub + selectable remote child with whitespace-only available_version.
        let blank_behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "mbp-hub", true, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
                servers: Ok(vec![ServerProbeSnapshot {
                    kind: FleetServerKind::HostServer,
                    platform: "linux-x64".into(),
                    current_version: Some("goat2-v0.1.0-nightly.20261205.3".into()),
                    available_version: Some("   ".into()),
                    selectable: true,
                    reason: None,
                }]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
        ];
        let blank_backend = Arc::new(MockFleetBackend::new(blank_behaviors));
        let blank_updater = FleetUpdater::new(Arc::clone(&blank_backend) as Arc<dyn FleetBackend>);
        let blank_res = blank_updater
            .apply(vec!["cc-01:server".into()], vec![])
            .await;
        assert_eq!(blank_res.servers.len(), 1);
        assert_eq!(
            blank_res.succeeded, 0,
            "blank available_version child must fail closed: {:?}",
            blank_res.servers[0]
        );
        assert!(
            matches!(
                blank_res.servers[0].status,
                FleetApplyItemStatus::Skipped | FleetApplyItemStatus::Failed
            ),
            "{:?}",
            blank_res.servers[0]
        );
        assert!(
            blank_backend.trace().is_empty(),
            "blank available_version child must not execute: {:?}",
            blank_backend.trace()
        );

        // 2. Outdated Hub + selectable remote child with None available_version.
        let none_behaviors = vec![
            MockTargetBehavior {
                target: mk_target("local", "local", "mbp-hub", true, &[]),
                servers: Ok(vec![mk_server(
                    FleetServerKind::HostServer,
                    "goat2-v0.1.0-nightly.20261205.3",
                    "goat2-v0.1.0-nightly.20261205.6",
                )]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
            MockTargetBehavior {
                target: mk_target("cc-01", "goat2-pen-cc-01", "cc-01", false, &[]),
                servers: Ok(vec![ServerProbeSnapshot {
                    kind: FleetServerKind::HostServer,
                    platform: "linux-x64".into(),
                    current_version: Some("goat2-v0.1.0-nightly.20261205.3".into()),
                    available_version: None,
                    selectable: true,
                    reason: None,
                }]),
                runtimes: Ok(vec![]),
                probe_delay: None,
                hang_probe: false,
            },
        ];
        let none_backend = Arc::new(MockFleetBackend::new(none_behaviors));
        let none_updater = FleetUpdater::new(Arc::clone(&none_backend) as Arc<dyn FleetBackend>);
        let none_res = none_updater
            .apply(vec!["cc-01:server".into()], vec![])
            .await;
        assert_eq!(none_res.succeeded, 0);
        assert!(none_backend.trace().is_empty());

        // 3. Direct child-barrier check: blank and None child target versions fail closed even if
        //    reached directly with a known up-to-date Hub host.
        let hub_hosts: HashSet<String> = ["local".to_owned()].into_iter().collect();
        let hub_entries = vec![FleetServerUpdateEntry {
            id: "local:server".into(),
            host: "local".into(),
            machine_label: "mbp-hub".into(),
            platform: "darwin-arm64".into(),
            is_local: true,
            kind: FleetServerKind::HostServer,
            current_version: Some("goat2-v0.1.0-nightly.20261205.6".into()),
            available_version: Some("goat2-v0.1.0-nightly.20261205.6".into()),
            update_available: false,
            selectable: false,
            reason: Some("up_to_date".into()),
        }];
        let updated_hub_versions = HashMap::new();
        for avail in [None, Some("".to_owned()), Some("   \t ".to_owned())] {
            let child_entry = FleetServerUpdateEntry {
                id: "cc-01:server".into(),
                host: "goat2-pen-cc-01".into(),
                machine_label: "cc-01".into(),
                platform: "linux-x64".into(),
                is_local: false,
                kind: FleetServerKind::HostServer,
                current_version: Some("goat2-v0.1.0-nightly.20261205.3".into()),
                available_version: avail.clone(),
                update_available: false,
                selectable: true,
                reason: None,
            };
            let reason = child_server_hub_block_reason(
                &child_entry,
                &hub_hosts,
                None,
                &hub_entries,
                &updated_hub_versions,
            );
            assert_eq!(
                reason.as_deref(),
                Some("child target version unknown; cannot verify Hub-first ordering"),
                "expected fail-closed barrier for available_version={avail:?}"
            );
        }
    }

    #[tokio::test]
    async fn fleet_apply_local_only_standalone_server_succeeds_without_hub_block() {
        let behaviors = vec![MockTargetBehavior {
            target: mk_target("local", "local", "Local Box", true, &[]),
            servers: Ok(vec![mk_server(
                FleetServerKind::HostServer,
                "goat2-v0.1.0-nightly.20261205.3",
                "goat2-v0.1.0-nightly.20261205.6",
            )]),
            runtimes: Ok(vec![]),
            probe_delay: None,
            hang_probe: false,
        }];
        let backend = Arc::new(MockFleetBackend::new(behaviors));
        let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
        let res = updater.apply(vec!["local:server".into()], vec![]).await;
        assert_eq!(res.succeeded, 1);
        assert_eq!(res.failed, 0);
        assert_eq!(res.skipped, 0);
        assert_eq!(res.servers[0].status, FleetApplyItemStatus::Updated);
        assert_eq!(backend.trace(), vec!["server:local:server"]);
    }
}

#[cfg(test)]
#[path = "fleet_updater_install_tests.rs"]
mod install_tests;
