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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::fleet_update::{
    FleetApplyItemResult, FleetApplyItemStatus, FleetApplyWaitReason, FleetApplyWaitReasonKnown,
    FleetApplyWaiting, FleetHostError, FleetHostErrorReasonKnown, FleetRuntimeKind,
    FleetRuntimeUpdateEntry, FleetServerKind, FleetServerUpdateEntry, FleetUpdateApplyResult,
    FleetUpdateCheckResult, OpenCodexChildSyncOutcome, OpenCodexHostSyncFailure, OpenCodexRole,
    OpenCodexSyncResult,
};
use tokio::process::Command;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

use goat2_host_kit::alias::normalize_alias;

use super::fleet_latest::{
    DEFAULT_AGY_MANIFEST_BASE_URL, DEFAULT_CURSOR_INSTALL_URL, DEFAULT_OPENCODEX_LATEST_URL,
    LatestVersionMiss, LatestVersionSource, RuntimePlatform, agy_manifest_target,
    latest_version_source, local_platform, parse_agy_manifest, parse_cursor_install_script,
    parse_opencodex_latest, runtime_update_available,
};
use super::runtime_install::{self, ProbeFacts, RuntimeInstall};

mod entries;
mod live_backend;
mod live_backend_feed;
mod live_backend_guard;
mod live_backend_ops;
mod live_backend_runtime;
mod members;
mod rollout;
pub use rollout::{AbortOnDrop, Rollout, RolloutChild, RolloutStep};
mod targets;
mod versions;

use entries::*;
use live_backend::*;
use live_backend_guard::*;
use live_backend_runtime::*;
use members::*;
pub use targets::*;
pub use versions::*;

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
    /// How long this machine waits for a Pen member that applies its own updates to answer one
    /// apply (its server and runtime updates together: downloads and installers).
    pub member_apply_wait: Duration,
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
            member_apply_wait: Duration::from_secs(15 * 60),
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
    /// The renamed npm package this update moves off (#4751).
    pub migrate_from: Option<String>,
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

    /// Forgets feed reads that failed, so a forced check reads them again (#4769).
    fn forget_failed_feeds(&self) {}

    /// Starts replacing this machine's own server with the release [FleetBackend::apply_server_update]
    /// staged for it, detached so it outlives the restart it causes. [FleetUpdater] calls it once an
    /// apply has finished every other item, right before the apply answers, so that answer (to this
    /// machine's client, or to the machine that asked over Pen) goes out before this host restarts.
    /// Ok when nothing was staged.
    /// `interrupt_running`: a person's "Force update now" (#4750): the restart does not wait for
    /// working threads.
    async fn start_staged_server_update(&self, interrupt_running: bool) -> Result<(), String> {
        let _ = interrupt_running;
        Ok(())
    }

    /// Resolves once no update this machine started here is still running: an update command GOAT
    /// stopped waiting for, or this machine's own server updater (bounded by
    /// [super::auto_update::UPDATER_DEADLINE]). The Update dialog's admission hold lasts until then.
    async fn local_updates_settled(&self) {}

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
    /// Pen members (by target id) that apply their own updates over Pen: their rows are sent to them.
    self_applying: HashSet<String>,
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
        /// A Pen member that applies its own updates over Pen (its rows are its own report).
        applies_itself: bool,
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

/// Whether threads are working on fleet machines, for the Update dialog's applies, which wait for an
/// idle machine unless a person forces them (#4750). Automatic updates keep their own gate
/// ([crate::service::auto_update]).
#[async_trait]
pub trait ActivityReader: Send + Sync {
    /// Closes admission of new runs on this machine and answers the hold while no thread works under
    /// it (dropping it reopens admission); None while threads are working.
    fn hold_local(&self) -> Option<Box<dyn Send + Sync>>;
    /// Closes admission of new runs on this machine whatever runs now (a person's forced apply);
    /// dropping it reopens admission. None when this machine cannot be held (no host).
    fn hold_local_now(&self) -> Option<Box<dyn Send + Sync>> {
        None
    }
    /// Threads working on this machine now; None when it cannot tell.
    fn local_busy(&self) -> Option<u32>;
    /// Threads working on another fleet machine, read live; None when that cannot be read (no Pen
    /// status, e.g. an SSH-only machine), which counts as busy.
    async fn machine_busy(&self, target_id: &str) -> Option<u32>;
}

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
    /// Reads whether threads work on fleet machines (#4750); unset (tests), applies do not wait.
    activity: std::sync::OnceLock<Arc<dyn ActivityReader>>,
    /// One `opencodex_sync` at a time (it runs outside the host's command lock).
    sync_flight: tokio::sync::Mutex<()>,
    /// One apply at a time on this machine: this machine's own, or one a Pen member's asker sent
    /// ([FleetUpdater::member_apply], which is refused while another runs).
    apply_flight: tokio::sync::Mutex<()>,
    /// One fenced Child sync at a time on this machine; a second request meanwhile is deferred as busy.
    child_flight: Arc<tokio::sync::Mutex<()>>,
    /// `<dataDir>/fleet-rollout.json` (#4768): Child servers to update once this Hub is back.
    rollout: std::sync::OnceLock<std::path::PathBuf>,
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
            activity: std::sync::OnceLock::new(),
            sync_flight: tokio::sync::Mutex::new(()),
            apply_flight: tokio::sync::Mutex::new(()),
            child_flight: Arc::new(tokio::sync::Mutex::new(())),
            rollout: std::sync::OnceLock::new(),
        }
    }

    /// Lets `opencodex_sync` ask Children over Pen for a fenced sync (P1-03.1). The first call wins.
    pub fn set_child_syncer(&self, syncer: Arc<dyn super::opencodex_child_sync::ChildSyncer>) {
        let _ = self.child_syncer.set(syncer);
    }

    /// Lets the Update dialog's applies wait for idle machines (#4750). The first call wins.
    pub fn set_activity_reader(&self, reader: Arc<dyn ActivityReader>) {
        let _ = self.activity.set(reader);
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
        if force {
            self.backend.forget_failed_feeds();
        }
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
        let mut self_applying: HashSet<String> = HashSet::new();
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
                    applies_itself,
                } => {
                    if applies_itself {
                        self_applying.insert(target.id.clone());
                    }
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
            self_applying,
        };
        if filter_slice.is_some() {
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(previous) = guard.as_ref() {
                let filtered_ids: HashSet<_> = targets.iter().map(|target| &target.id).collect();
                for id in &previous.self_applying {
                    if !filtered_ids.contains(id) {
                        snapshot.self_applying.insert(id.clone());
                    }
                }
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
        self.apply_with(server_ids, runtime_ids, false).await
    }

    /// The Update dialog's apply (#4750): each selected row waits (skipped, with
    /// [goat2_contracts::FleetApplyWaiting]) while threads work on its machine or that cannot be
    /// read, unless `force`, a person's "Force update now", runs it anyway. This machine closes
    /// admission of new runs while its own rows update (the hold automatic updates take).
    pub async fn apply_with(
        &self,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        force: bool,
    ) -> FleetUpdateApplyResult {
        let _flight = self.apply_flight.lock().await;
        let server_ids = dedup_preserve_order(server_ids);
        let runtime_ids = dedup_preserve_order(runtime_ids);
        let snapshot = self
            .ensure_snapshot_for_ids(&server_ids, &runtime_ids)
            .await;
        self.apply_on(
            snapshot,
            server_ids,
            runtime_ids,
            &HashMap::new(),
            ApplyMode::Fleet,
            Gate::from_force(force),
        )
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
        let _flight = self.apply_flight.lock().await;
        let server_ids = dedup_preserve_order(server_ids);
        let runtime_ids = dedup_preserve_order(runtime_ids);

        let snapshot = self
            .ensure_snapshot_for_ids(&server_ids, &runtime_ids)
            .await;
        self.apply_on(
            snapshot,
            server_ids,
            runtime_ids,
            expected,
            ApplyMode::Fleet,
            // Automatic updates hold this machine idle and check Children themselves.
            Gate::Automatic,
        )
        .await
    }

    /// Another machine's Update dialog asks this machine, a Pen member, to apply some of its own rows
    /// (`fleet_update_apply` over Pen): ids as this machine reports them (`local:server`,
    /// `local:<runtime>`); any other id is refused, so an asker never reaches a third machine through
    /// this one. The rows are read from a fresh check of this machine. The asker already ordered the
    /// fleet (Hub and OpenCodex Home first), so this machine's own view of the fleet does not order
    /// them again. A server update here restarts this host only after this answer is returned
    /// ([FleetBackend::start_staged_server_update]). Refused while another apply runs here.
    pub async fn member_apply(
        &self,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        force: bool,
    ) -> FleetUpdateApplyResult {
        let server_ids = dedup_preserve_order(server_ids);
        let runtime_ids = dedup_preserve_order(runtime_ids);
        let Ok(_flight) = self.apply_flight.try_lock() else {
            return refused_apply(
                &server_ids,
                &runtime_ids,
                "another update is running on that machine; check again when it ends",
            );
        };
        let _ = self
            .check_within(
                true,
                Some(vec!["local".to_owned()]),
                false,
                self.config.per_host_timeout,
                true,
            )
            .await;
        let snapshot = self.read_cache().unwrap_or_else(empty_snapshot);
        self.apply_on(
            snapshot,
            server_ids,
            runtime_ids,
            &HashMap::new(),
            ApplyMode::Member,
            Gate::from_force(force),
        )
        .await
    }

    async fn apply_on(
        &self,
        snapshot: CachedFleetSnapshot,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        expected: &HashMap<String, String>,
        mode: ApplyMode,
        gate: Gate,
    ) -> FleetUpdateApplyResult {
        // Pen members that apply their own updates get their rows in one request each (members.rs).
        let reader = match mode {
            ApplyMode::Fleet => self.member_reader.get().cloned(),
            ApplyMode::Member => None,
        };
        let self_applying =
            |target: &FleetTarget| reader.is_some() && snapshot.self_applying.contains(&target.id);
        // A member asked by an automatic round or a forced apply runs its rows; asked by the dialog,
        // it lets them wait for its own threads too.
        let mut batches = MemberBatches::forced(gate != Gate::Idle);
        // #4750: which machines' rows wait, and this machine's admission hold while its rows run.
        let (waiting, holds) = self
            .activity_gate(
                &snapshot,
                &server_ids,
                &runtime_ids,
                mode,
                gate,
                &self_applying,
            )
            .await;
        // This machine's admission stays closed until what this apply started here has ended (an installer
        // GOAT stopped waiting for, this machine's own server updater), also when this apply is cancelled.
        let _settling = self.settling(holds);
        let waiting_on = |target: &FleetTarget| waiting.get(&target.id).cloned();

        let mut resolved_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        let mut server_results: Vec<(usize, FleetApplyItemResult)> = Vec::new();
        for (idx, req_id) in server_ids.iter().enumerate() {
            if let Some((entry, target)) =
                resolve_server_entry(&snapshot, req_id).filter(|(_, t)| mode.reaches(t))
            {
                if let Some(short_circuit) = check_server_entry_actionable(entry) {
                    server_results.push((idx, short_circuit));
                } else if let Some(wait) = waiting_on(target) {
                    server_results.push((idx, waiting_server_result(entry, target, wait)));
                } else if self_applying(target) {
                    batches.add_server(target, idx, entry.clone());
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
            if let Some((entry, target)) =
                resolve_runtime_entry(&snapshot, req_id).filter(|(_, t)| mode.reaches(t))
            {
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
                        waiting: None,
                    });
                    continue;
                }
                if let Some(wait) = waiting_on(target) {
                    pre_failed_runtimes.push(waiting_runtime_result(entry, target, wait));
                    continue;
                }
                if self_applying(target) {
                    batches.add_runtime(target, entry.clone());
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

        // 1. Apply selected servers with strict Hub-before-Children ordering.
        // Only the local host (`is_local`) is the GOAT server Hub for this fleet apply.
        // Remote peers are never server Hubs just because they run OpenCodex Home (ordered
        // independently in step 3/4) or report a DesktopApp row.
        let hub_hosts: HashSet<String> = snapshot
            .check_result
            .app_and_servers
            .iter()
            .filter(|s| s.is_local)
            .map(|s| s.host.clone())
            .collect();

        let mut hub_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        let mut child_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> = Vec::new();
        for item in resolved_servers {
            // A member's own apply: its asker already put Hubs first.
            if mode == ApplyMode::Member
                || hub_hosts.contains(&item.1.host)
                || (hub_hosts.is_empty() && item.1.is_local)
            {
                hub_servers.push(item);
            } else {
                child_servers.push(item);
            }
        }
        let mut phased = batches.phase(&hub_hosts);
        let member_wait = self.config.member_apply_wait;

        let (mut executed_hub_servers, hub_members) = tokio::join!(
            self.run_server_applies(hub_servers),
            run_member_batches(
                reader.clone(),
                std::mem::take(&mut phased.hubs),
                member_wait
            )
        );
        // A Hub updated here (this machine's own server) or by a member itself is staged, and runs its
        // new version only after the restart that follows this apply: it does not count as on that
        // version for its children yet. A Hub updated over SSH was restarted and checked healthy.
        let restarts_later: HashSet<String> = hub_members
            .servers
            .iter()
            .map(|(_, res)| res.id.clone())
            .chain(std::iter::once("local:server".to_owned()))
            .collect();
        executed_hub_servers.extend(hub_members.servers);
        let mut member_runtimes = hub_members.runtimes;
        let mut hub_server_failure: Option<String> = None;
        let mut updated_hub_versions: HashMap<String, Option<String>> = HashMap::new();
        let mut restarting_hub: Option<String> = None;
        for (_, res) in &executed_hub_servers {
            match res.status {
                FleetApplyItemStatus::Updated if restarts_later.contains(&res.id) => {
                    restarting_hub.get_or_insert_with(|| res.host.clone());
                }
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
        let local_restart_version = executed_hub_servers
            .iter()
            .find(|(_, res)| {
                res.id == "local:server" && res.status == FleetApplyItemStatus::Updated
            })
            .and_then(|(_, res)| res.to_version.clone());
        server_results.extend(executed_hub_servers);

        let hub_block = |entry: &FleetServerUpdateEntry| {
            // A child with nothing to change waits for no Hub (its apply changes nothing there).
            if !entry.update_available {
                return None;
            }
            if let Some(hub) = &restarting_hub {
                return Some(format!(
                    "Hub `{hub}` restarts onto its new server after this update; update `{}` again once it is back",
                    entry.host
                ));
            }
            child_server_hub_block_reason(
                entry,
                &hub_hosts,
                hub_server_failure.as_deref(),
                &snapshot.check_result.app_and_servers,
                &updated_hub_versions,
            )
        };
        let mut allowed_child_servers: Vec<(usize, FleetServerUpdateEntry, FleetTarget)> =
            Vec::new();
        // Children skipped only because this Hub restarts onto its new server: recorded before that
        // restart, then applied once it is back (#4768, fleet_updater/rollout.rs).
        let mut after_restart: Vec<String> = Vec::new();
        for (idx, entry, target) in child_servers {
            if let Some(reason) = hub_block(&entry) {
                if local_restart_version.is_some() {
                    after_restart.push(entry.id.clone());
                }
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
                        waiting: None,
                    },
                ));
            } else {
                allowed_child_servers.push((idx, entry, target));
            }
        }

        for batch in &mut phased.child_servers {
            if local_restart_version.is_some() {
                after_restart.extend(batch.server_ids_blocked_by(hub_block));
            }
            batch.gate_servers(hub_block);
        }
        let (executed_child_servers, child_server_members) = tokio::join!(
            self.run_server_applies(allowed_child_servers),
            run_member_batches(
                reader.clone(),
                std::mem::take(&mut phased.child_servers),
                member_wait
            )
        );
        server_results.extend(executed_child_servers);
        server_results.extend(child_server_members.servers);
        member_runtimes.extend(child_server_members.runtimes);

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
        let mut had_selected_home = !opencodex_homes.is_empty();
        // Homes on members that apply their own updates went out with the Hub or child servers.
        for (role, outcome) in &member_runtimes {
            if *role != Some(OpenCodexRole::Home) {
                continue;
            }
            had_selected_home = true;
            if home_failure.is_none() {
                home_failure = home_failure_of(outcome);
            }
        }
        runtimes.extend(member_runtimes.into_iter().map(|(_, item)| item));
        for (entry, target) in opencodex_homes {
            let outcome = if let Some(short_circuit) = check_runtime_entry_actionable(&entry) {
                short_circuit
            } else {
                self.execute_single_runtime_apply(&target, &entry).await
            };
            if home_failure.is_none() {
                home_failure = home_failure_of(&outcome);
            }
            runtimes.push(outcome);
        }

        // Fail-closed: if Children are selected without a selected Home, verify a Home is
        // confirmed present and already up to date in the fleet snapshot before updating Children
        // (a member's own apply: its asker did).
        let selected_children =
            !opencodex_children.is_empty() || phased.children.iter().any(|b| b.has_child());
        if mode == ApplyMode::Fleet && !had_selected_home && selected_children {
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
                    waiting: None,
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

        // 4. Members with an OpenCodex Child row go after every Home (that row skipped when a Home
        // failed); their server row is checked against the Hubs unless it is one.
        if !phased.children.is_empty() {
            for batch in &mut phased.children {
                batch.gate_servers(|entry| {
                    if hub_hosts.contains(&entry.host) {
                        None
                    } else {
                        hub_block(entry)
                    }
                });
                if let Some(err) = &home_failure {
                    batch.skip_children(err);
                }
            }
            let late = run_member_batches(reader.clone(), phased.children, member_wait).await;
            server_results.extend(late.servers);
            runtimes.extend(late.runtimes.into_iter().map(|(_, item)| item));
        }

        server_results.sort_by_key(|(idx, _)| *idx);
        let mut servers: Vec<FleetApplyItemResult> =
            server_results.into_iter().map(|(_, item)| item).collect();

        if mode == ApplyMode::Fleet
            && let Some(version) = &local_restart_version
        {
            self.record_rollout(version, gate == Gate::Forced, &after_restart);
        }

        // This machine's own server restarts last, once everything else is done and right before
        // this answer goes out (to this machine's client, or to the machine that asked over Pen).
        if let Some(own) = servers
            .iter_mut()
            .find(|item| item.id == "local:server" && item.status == FleetApplyItemStatus::Updated)
            && let Err(err) = self
                .backend
                .start_staged_server_update(gate == Gate::Forced)
                .await
        {
            own.status = FleetApplyItemStatus::Failed;
            own.to_version = None;
            own.error = Some(format!(
                "the new server release was installed, but its restart did not start: {err}"
            ));
        }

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
                // Its steps share a budget inside this limit, so they answer first (#4769).
                within(
                    self.config.sync_timeout,
                    self.backend.sync_opencodex(&home, OpenCodexRole::Home),
                ),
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
            // A remote server waits for this machine's server (the Hub), so its apply needs the
            // local server row: a check filtered to remote hosts left it out of the cache.
            let needs_local_hub = server_ids.iter().any(|id| {
                resolve_server_entry(&cached, id).is_some_and(|(entry, _)| !entry.is_local)
            });
            let has_local_hub = cached
                .check_result
                .app_and_servers
                .iter()
                .any(|s| s.is_local);
            if all_servers_known && all_runtimes_known && (!needs_local_hub || has_local_hub) {
                return cached;
            }
        }

        let _ = self.check(true, None).await;
        self.read_cache().unwrap_or_else(empty_snapshot)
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
                            waiting: None,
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
                            waiting: None,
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
                applies_itself: false,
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
        applies_itself: false,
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
    cursor_install_url: String,
    remote_peers: RemotePeersFn,
    ssh_config_path: Option<PathBuf>,
    /// Whether this host is owned by the desktop app (`HostOwner::App`) or runs as a headless
    /// background service (`HostOwner::Service`). Only app-owned hosts probe `desktop_app_path`.
    host_owner: crate::config::HostOwner,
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
    /// This machine's server release an apply staged; its restart starts when that apply ends
    /// ([FleetBackend::start_staged_server_update]).
    staged_server: Mutex<Option<String>>,
    /// How long an update waits for its command before reporting it as still running; below the
    /// coordinator's apply_timeout (300 s) so the result says so instead of a bare timeout.
    update_wait: Duration,
    command_timeout: Duration,
    /// Short-held cache for resolved upstream latest versions (NEVER locked across `.await`).
    version_cache: Mutex<HashMap<String, (std::time::Instant, Option<String>)>>,
}

/// A finished command: its exit code (None when a signal ended it) and output.
struct ScriptOutput {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

// ============================================================================
// Deterministic unit tests
// ============================================================================

/// The fake fleet backend of the fleet updater tests; the facade test that drives it through a whole
/// host (goat2-host, service/host_tests.rs) uses it too (PART_HOT section 6).
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

/// Admission holds released only once this machine's own updates have ended
/// ([FleetBackend::local_updates_settled]): dropping them, also when the apply holding them is
/// cancelled, hands them to a watcher that releases them then (#4750 review).
pub struct SettlingHolds {
    holds: Vec<Box<dyn Send + Sync>>,
    backend: Arc<dyn FleetBackend>,
}

impl Drop for SettlingHolds {
    fn drop(&mut self) {
        let holds = std::mem::take(&mut self.holds);
        if holds.is_empty() {
            return;
        }
        let backend = Arc::clone(&self.backend);
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move {
                    backend.local_updates_settled().await;
                    drop(holds);
                });
            }
            // No runtime left (the host is shutting down): nothing runs on this machine anymore.
            Err(_) => drop(holds),
        }
    }
}

impl FleetUpdater {
    pub(crate) fn settling(&self, holds: Vec<Box<dyn Send + Sync>>) -> SettlingHolds {
        SettlingHolds {
            holds,
            backend: Arc::clone(&self.backend),
        }
    }

    /// Automatic updates hand their round's admission hold here: dropping the result releases it only
    /// once this machine's own updates have ended.
    #[must_use]
    pub fn settling_hold(&self, hold: Box<dyn Send + Sync>) -> Box<dyn Send + Sync> {
        Box::new(self.settling(vec![hold]))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "fleet_updater_install_tests.rs"]
mod install_tests;
