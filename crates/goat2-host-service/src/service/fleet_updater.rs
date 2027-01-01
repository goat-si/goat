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
    DEFAULT_AGY_MANIFEST_BASE_URL, DEFAULT_OPENCODEX_LATEST_URL, LatestVersionMiss,
    LatestVersionSource, RuntimePlatform, agy_manifest_target, latest_version_source,
    local_platform, parse_agy_manifest, parse_opencodex_latest, runtime_update_available,
};
use super::runtime_install::{self, ProbeFacts, RuntimeInstall};

mod apply;
mod apply_workers;
mod check;
mod entries;
#[path = "fleet_hub.rs"]
mod fleet_hub;
mod live_backend;
mod live_backend_feed;
mod live_backend_fence;
mod live_backend_guard;
mod live_backend_home;
mod live_backend_ops;
mod live_backend_runtime;
mod members;
mod rollout;
mod sync;
pub use rollout::{AbortOnDrop, Rollout, RolloutChild, RolloutStep};
mod targets;
mod versions;
pub(crate) use versions::current_host_feed_tag;

use crate::service::fleet_member::FleetRole;
use apply::tally;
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
    pub open_codex_role: Option<RoleRead>,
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
    /// Whether SSH configuration routes this Pen member alias on this machine.
    async fn ssh_route_configured(&self, _host: &str) -> bool {
        true
    }
    /// Starts no further installer, unless one runs now (false): this host is about to stop with nobody watching.
    fn close_installs(&self) -> bool {
        true
    }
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

    /// This machine's own OpenCodex Home links (`ocx link status --json`), for a decommission.
    async fn local_home_links(&self) -> super::opencodex_home_links::HomeLinksRead {
        super::opencodex_home_links::HomeLinksRead::Unreadable
    }

    /// A plain `ocx link revoke --link-id <link_id> --json` on this machine's own OpenCodex: true once it answered that
    /// link id (OpenCodex answers a link already gone the same way).
    async fn local_home_link_revoke(&self, link_id: &str) -> bool {
        let _ = link_id;
        false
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

type ProbeCache = Arc<Mutex<HashMap<(FleetTarget, bool, Option<bool>), CachedProbe>>>;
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
    /// Most recent check result containing local rows (including `member_report`), so
    /// [`crate::service::auto_update::AutoUpdateRunner`] can immediately clear resolved failure state.
    last_local_check: Mutex<Option<FleetUpdateCheckResult>>,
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
    /// This machine's OpenCodex Child link over Pen 2 (`opencodex_child_link`); shares [Self::child_flight].
    child_link: Arc<super::opencodex_child_link::ChildLinkSupervisor>,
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
        let child_flight = Arc::new(tokio::sync::Mutex::new(()));
        Self {
            backend,
            config,
            cache: Mutex::new(None),
            last_local_check: Mutex::new(None),
            probes: Arc::new(Mutex::new(HashMap::new())),
            probe_changed: Arc::new(Notify::new()),
            probe_semaphore,
            discoveries: Arc::new(Mutex::new(HashMap::new())),
            child_syncer: std::sync::OnceLock::new(),
            member_reader: std::sync::OnceLock::new(),
            activity: std::sync::OnceLock::new(),
            sync_flight: tokio::sync::Mutex::new(()),
            apply_flight: tokio::sync::Mutex::new(()),
            child_link: Arc::new(super::opencodex_child_link::ChildLinkSupervisor::new(
                super::opencodex_child_link::ChildLinkConfig::default(),
                Arc::clone(&child_flight),
            )),
            child_flight,
            rollout: std::sync::OnceLock::new(),
        }
    }

    /// This machine's OpenCodex Child link supervisor (peer RPC `opencodex_child_link`).
    #[must_use]
    pub fn child_link(&self) -> &Arc<super::opencodex_child_link::ChildLinkSupervisor> {
        &self.child_link
    }

    /// Most recent check snapshot that probed local rows (including `member_report`).
    pub(crate) fn latest_local_check(&self) -> Option<FleetUpdateCheckResult> {
        self.last_local_check
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(super) fn record_local_check(&self, result: &FleetUpdateCheckResult) {
        let has_local = result.runtimes.iter().any(|r| r.host == "local")
            || result.app_and_servers.iter().any(|s| s.host == "local");
        if has_local {
            *self
                .last_local_check
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(result.clone());
        }
    }

    /// This machine's own OpenCodex Home links (decommission; [FleetBackend::local_home_links]).
    pub async fn local_home_links(&self) -> super::opencodex_home_links::HomeLinksRead {
        self.backend.local_home_links().await
    }

    /// Revokes one link on this machine's own OpenCodex Home (decommission; [FleetBackend::local_home_link_revoke]).
    pub async fn local_home_link_revoke(&self, link_id: &str) -> bool {
        self.backend.local_home_link_revoke(link_id).await
    }

    /// Lets `opencodex_sync` ask Children over Pen for a fenced sync (P1-03.1). The first call wins.
    pub fn set_child_syncer(&self, syncer: Arc<dyn super::opencodex_child_sync::ChildSyncer>) {
        let _ = self.child_syncer.set(syncer);
    }

    /// Lets the Update dialog's applies wait for idle machines (#4750). The first call wins.
    pub fn set_activity_reader(&self, reader: Arc<dyn ActivityReader>) {
        self.child_link.set_activity(Arc::clone(&reader));
        let _ = self.activity.set(reader);
    }

    /// Lets checks ask Pen members for their own update report (#4264). The first call wins.
    pub fn set_member_reader(&self, reader: Arc<dyn super::fleet_member::MemberReader>) {
        let _ = self.member_reader.set(reader);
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
            Ok(found) => found
                .clone()
                .ok_or_else(|| "fleet discovery task stopped without a result".to_owned())?,
            Err(_) => Err("fleet discovery task stopped without a result".to_owned()),
        }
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
                    // A Home that updates itself must not read this machine as an idle one.
                    if snap.open_codex_role == Some(RoleRead::Silent) {
                        errors.push(FleetHostError {
                            host: target.host.clone(),
                            error: SILENT_OPENCODEX.to_owned(),
                            reason: None,
                        });
                    }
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
    /// Set under running_updates' lock, for good.
    installs_closed: std::sync::atomic::AtomicBool,
    /// This machine's server release an apply staged; its restart starts when that apply ends
    /// ([FleetBackend::start_staged_server_update]).
    staged_server: Mutex<Option<String>>,
    /// How long an update waits for its command before reporting it as still running; below the
    /// coordinator's apply_timeout (300 s) so the result says so instead of a bare timeout.
    update_wait: Duration,
    command_timeout: Duration,
    /// Short-held cache for resolved upstream latest versions (NEVER locked across `.await`).
    version_cache: Mutex<HashMap<String, (std::time::Instant, Option<String>)>>,
    /// Whether updates are refused while this process's server updater may restart it (always in
    /// production; fixture backends in tests opt out, since the fence is shared by the whole process).
    updater_fence: bool,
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
    /// [FleetBackend::close_installs].
    pub fn close_installs(&self) -> bool {
        self.backend.close_installs()
    }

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

#[cfg(test)]
#[path = "fleet_hub_tests.rs"]
mod fleet_hub_tests;
