//! The standalone OpenCode 2 probe.
//!
//! Port of `apps/engine-helper/src/engines/opencode2/probe.ts` `probeOpenCode2` (:213-386):
//! selection precedes startup and the running server's version is authoritative. One 25-second
//! budget (`startedAt + 25_000`) covers selection, startup, the inventory reads, the catalog and
//! usage, so the answer arrives before the host's 30-second probe cap: when the budget runs out (or
//! OpenCode is still activating its plugins) the answer is a warning that models will appear on the
//! next check. The model catalog counts only after two matching non-empty reads 250 ms apart
//! (within 5 s). Usage comes from the server's own limits route, falling back to the legacy Go
//! credentials only when that route does not exist (and never for an external server). The runtime
//! is closed within 3 s on every path; a close that does not finish fails the probe.

mod catalog;
mod inventory;

use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use goat2_contracts::{ProviderCapabilities, ProviderProbeResult};
use goat2_engine_api::{EngineError, LaunchSpec};
use goat2_engine_sdk::catalog::ProbeCatalogUpdate;
use serde_json::{Value, json};
use tokio::{io::AsyncReadExt as _, sync::oneshot, time::Instant};

use super::{
    capabilities::advertised_native_goals,
    runtime::{self, Options, Runtime, Startup},
    sdk_call::{self, CallError},
    usage_limits,
};
use crate::{
    common::usage_limits::unavailable_usage_snapshot,
    runtime::http::{Http, Request},
    seam::{ExternalServer, ProbeParams, ProbeReport, UsageReport},
    select::{self, Generation, Probed},
};

use inventory::{CatalogModel, Names};

/// probe.ts:218: the shared probe budget.
const BUDGET: Duration = Duration::from_secs(25);
/// probe.ts:259: the most one startup may take.
const STARTUP_CAP: Duration = Duration::from_secs(15);
/// probe.ts:367: the bound on closing the runtime.
const CLOSE_BOUND: Duration = Duration::from_secs(3);
/// opencode/usageLimits.ts `OPENCODE_USAGE_TIMEOUT_MS`.
const GO_USAGE_TIMEOUT: Duration = Duration::from_secs(5);

const PENDING: &str =
    "OpenCode is still starting its plugins; models will appear on the next check.";
const NO_MODELS: &str = "OpenCode 2 is running, but it did not list any models yet.";
const UNAUTHORIZED: &str =
    "OpenCode server rejected authentication. Check the server URL and password.";
const UNREACHABLE: &str = "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct.";
const NOT_PROBED: &str = "OpenCode could not be probed";

/// The probe's clock (probe.ts `now` / `sleep` dependencies): elapsed time since an origin.
#[async_trait]
pub(super) trait Clock: Send + Sync {
    fn now(&self) -> Duration;
    async fn sleep(&self, duration: Duration);
}

/// Wall time from a fixed origin.
pub(super) struct RealClock(Instant);

impl RealClock {
    pub(super) fn new() -> Self {
        Self(Instant::now())
    }

    /// A clock whose origin is `origin` (the dispatch's start, before selection).
    pub(super) fn since(origin: Instant) -> Self {
        Self(origin)
    }
}

#[async_trait]
impl Clock for RealClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

/// The budget's end on the probe's clock.
pub(super) struct Timing {
    pub clock: Arc<dyn Clock>,
    pub deadline: Duration,
}

/// What the legacy Go reader is asked (probe.ts:335-340).
#[derive(Debug, Clone)]
pub(super) struct GoUsageRequest {
    pub instance_id: String,
    pub checked_at: String,
    pub launch: Option<LaunchSpec>,
    pub timeout: Duration,
}

/// The legacy Go credential reader (`readOpenCodeGoUsageLimits`).
pub(super) type GoUsage =
    Arc<dyn Fn(GoUsageRequest) -> Pin<Box<dyn Future<Output = UsageReport> + Send>> + Send + Sync>;

/// probe.ts:24-36 `OpenCode2ProbeDependencies`.
pub(super) struct Deps {
    /// The generation already selected (index.ts passes it); None selects here.
    pub selected: Option<Probed>,
    /// When the probe began on [Deps::clock] (index.ts charges selection to the budget).
    pub started_at: Option<Duration>,
    pub clock: Arc<dyn Clock>,
    /// Test seam: start a server instead of `opencode serve`.
    #[cfg(test)]
    pub launcher: Option<runtime::Launcher>,
    /// Test seam: the legacy Go reader; None reads the real credentials (owned servers only).
    pub go_usage: Option<GoUsage>,
}

impl Default for Deps {
    fn default() -> Self {
        Self {
            selected: None,
            started_at: None,
            clock: Arc::new(RealClock::new()),
            #[cfg(test)]
            launcher: None,
            go_usage: None,
        }
    }
}

impl Deps {
    fn startup(&self, timeout: Duration) -> Startup {
        Startup {
            timeout,
            cancel: None,
            #[cfg(test)]
            launcher: self.launcher.clone(),
        }
    }
}

/// What the probe knew when it stopped.
struct Known {
    installed: bool,
    version: Option<String>,
}

/// capabilities.ts:103-107 `capabilitiesForOpenCode2`.
pub(super) fn capabilities_for(version: &str) -> ProviderCapabilities {
    let mut capabilities = goat2_engine_sdk::capabilities::opencode2();
    capabilities.turns.supports_native_goals = Some(advertised_native_goals(version));
    capabilities
}

fn result(fields: Value) -> Result<ProviderProbeResult, EngineError> {
    serde_json::from_value(fields)
        .map_err(|_| EngineError::Transport("invalid OpenCode probe result".into()))
}

fn report(
    probe: ProviderProbeResult,
    capabilities: Option<ProviderCapabilities>,
    usage: UsageReport,
    catalog: ProbeCatalogUpdate,
) -> ProbeReport {
    ProbeReport {
        probe,
        capabilities,
        usage,
        catalog,
    }
}

/// probe.ts:219-223: a warning while OpenCode is still activating (or the budget ran out).
fn pending(known: &Known) -> Result<ProbeReport, EngineError> {
    let version = known.version.clone().unwrap_or_default();
    let probe = result(json!({
        "installed": known.installed,
        "version": version,
        "status": "warning",
        "auth": {"status": "unknown"},
        "models": [],
        "checkedAt": crate::sink::iso_now(),
        "message": PENDING,
    }))?;
    Ok(report(
        probe,
        Some(capabilities_for(&version)),
        UsageReport::Unchanged,
        ProbeCatalogUpdate::Unchanged,
    ))
}

/// probe.ts:368-385: the error answer (no capabilities).
fn failed(known: &Known, external: bool, detail: &str) -> Result<ProbeReport, EngineError> {
    if external {
        let lower = detail.to_lowercase();
        let unauthorized = ["401", "unauthorized", "rejected the password"]
            .iter()
            .any(|needle| lower.contains(needle));
        let probe = result(json!({
            "installed": true,
            "version": known.version,
            "status": "error",
            "auth": {"status": if unauthorized { "unauthenticated" } else { "unknown" }},
            "models": [],
            "checkedAt": crate::sink::iso_now(),
            "message": if unauthorized { UNAUTHORIZED } else { UNREACHABLE },
        }))?;
        return Ok(report(
            probe,
            None,
            UsageReport::Unchanged,
            ProbeCatalogUpdate::Unchanged,
        ));
    }
    let probe = result(json!({
        "installed": known.installed,
        "version": known.version,
        "cli": if known.installed { "present" } else { "missing" },
        "status": "error",
        "auth": {"status": "unknown"},
        "models": [],
        "checkedAt": crate::sink::iso_now(),
        "message": NOT_PROBED,
    }))?;
    let usage = if known.installed {
        UsageReport::Unchanged
    } else {
        UsageReport::Clear
    };
    Ok(report(probe, None, usage, ProbeCatalogUpdate::Unchanged))
}

/// probe.ts:43-57 `selectBinary`: `<binary> <args> --version` in the probe folder with the
/// instance env, 10 s, 64 KiB of output. Err(false) = the binary is missing.
async fn select_binary(launch: Option<&LaunchSpec>, cwd: Option<&Path>) -> Result<Probed, bool> {
    use goat2_engine_sdk::process::{ChildProcess, Launch};
    const MAX_OUTPUT: u64 = 64 * 1024;
    let program = launch
        .and_then(|spec| spec.binary.clone())
        .filter(|binary| !binary.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("opencode"));
    let mut command = Launch::new(program).without_host_identity();
    if let Some(spec) = launch {
        command.args.extend(spec.args.iter().map(Into::into));
        command.env_set.extend(
            spec.env
                .iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
    }
    command.args.push("--version".into());
    command.cwd = cwd.map(Path::to_path_buf);
    let mut child = ChildProcess::spawn(&command)
        .map_err(|error| error.kind() != std::io::ErrorKind::NotFound)?;
    let Some(stdout) = child.take_stdout() else {
        child.shutdown().await;
        return Err(true);
    };
    let run = async {
        let mut bytes = Vec::new();
        stdout
            .take(MAX_OUTPUT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| true)?;
        if bytes.len() as u64 > MAX_OUTPUT {
            return Err(true);
        }
        let status = child.wait().await.map_err(|_| true)?;
        if !status.success() {
            return Err(true);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let output = tokio::time::timeout(Duration::from_secs(10), run).await;
    child.shutdown().await;
    let stdout = output.map_err(|_| true)??;
    select::classify_cli(&stdout)
        .or_else(|| select::classify_cli(&child.stderr_tail()))
        .ok_or(true)
}

/// Why an inventory read failed.
enum ReadError {
    TimedOut,
    Call(CallError),
    Invalid,
}

/// probe.ts:274-283: the model list (within 20 s) and the provider names (within 3 s; optional).
/// A failed model read drops the provider read in flight.
async fn read_inventory(
    http: &Http,
    directory: &str,
    cap: Duration,
) -> Result<(Vec<CatalogModel>, Names), ReadError> {
    let get = |path: &'static str, bound: Duration| async move {
        let request = sdk_call::located(Request::get(path), Some(directory));
        match tokio::time::timeout(bound, sdk_call::call(http, request, sdk_call::INVENTORY)).await
        {
            Err(_) | Ok(Err(CallError::Timeout)) => Err(ReadError::TimedOut),
            Ok(Err(error)) => Err(ReadError::Call(error)),
            Ok(Ok(value)) => Ok(value),
        }
    };
    let models = async {
        let value = get("/api/model", cap.min(Duration::from_secs(20))).await?;
        inventory::read_models(&value).ok_or(ReadError::Invalid)
    };
    let names = async {
        let names = get("/api/provider", cap.min(Duration::from_secs(3)))
            .await
            .ok()
            .and_then(|value| inventory::provider_names(&value))
            .unwrap_or_default();
        Ok::<_, ReadError>(names)
    };
    tokio::try_join!(models, names)
}

/// Drain the event stream for [catalog::Scans] until told to stop, then hand the runtime back
/// (probe.ts:120-137: a stream failure just ends the follower).
async fn follow(
    mut runtime: Runtime,
    scans: catalog::Scans,
    mut stop: oneshot::Receiver<()>,
) -> Runtime {
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => break,
            event = runtime.next_value() => match event {
                Ok(event) => scans.observe(&event),
                Err(_) => break,
            },
        }
    }
    runtime
}

/// The OpenCode 2 probe (probe.ts:214-386).
pub(super) async fn probe(params: ProbeParams, deps: Deps) -> Result<ProbeReport, EngineError> {
    let external = params
        .external
        .clone()
        .filter(|server| !server.url.trim().is_empty());
    let mut known = Known {
        installed: external.is_some(),
        version: None,
    };
    match run(&params, &deps, external.as_ref(), &mut known).await {
        Ok(Some(report)) => Ok(report),
        Ok(None) => pending(&known),
        Err(detail) => failed(&known, external.is_some(), &detail),
    }
}

/// Ok(None) = the pending warning.
async fn run(
    params: &ProbeParams,
    deps: &Deps,
    external: Option<&ExternalServer>,
    known: &mut Known,
) -> Result<Option<ProbeReport>, String> {
    let clock = deps.clock.clone();
    let budget = deps.started_at.unwrap_or_else(|| clock.now()) + BUDGET;
    let selected = match (&deps.selected, external) {
        (Some(selected), _) => selected.clone(),
        (None, Some(server)) => select::external(server).await.map_err(str::to_owned)?,
        (None, None) => select_binary(params.launch.as_ref(), params.cwd.as_deref())
            .await
            .map_err(|installed| {
                known.installed = installed;
                "Invalid version".to_owned()
            })?,
    };
    known.installed = true;
    known.version = Some(selected.version.clone());
    if selected.generation != Generation::V2 {
        return Err("Not OpenCode 2".into());
    }
    let cwd = params
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let remaining = budget.saturating_sub(clock.now());
    if remaining.is_zero() {
        return Ok(None);
    }
    let bound_at = Instant::now() + remaining;
    let started = runtime::connect_with(
        Options {
            cwd: cwd.clone(),
            launch: params.launch.clone(),
            external: external.cloned(),
            skill_dirs: Vec::new(),
            session: false,
        },
        runtime::classify,
        deps.startup(STARTUP_CAP.min(remaining)),
    )
    .await;
    let runtime = match started {
        Ok(runtime) => runtime,
        // probe.ts:264: a startup that outlives the budget is the pending warning.
        Err(_) if Instant::now() >= bound_at => return Ok(None),
        Err(error) => return Err(error),
    };
    let http = runtime.http.clone();
    let version = runtime.version.clone();
    let scans = catalog::Scans::default();
    let (stop, stopped) = oneshot::channel();
    let follower = tokio::spawn(follow(runtime, scans.clone(), stopped));
    let timing = Timing {
        clock: clock.clone(),
        deadline: budget,
    };
    let answer = inventory_and_lists(
        params, deps, external, known, &http, &cwd, &version, &timing, &scans,
    )
    .await;
    let _ = stop.send(());
    let closed = match follower.await {
        Ok(mut runtime) => tokio::time::timeout(CLOSE_BOUND, runtime.close())
            .await
            .is_ok(),
        Err(_) => false,
    };
    if !closed {
        return Err("OpenCode 2 server cleanup failed".into());
    }
    answer
}

/// probe.ts:265-366: everything that reads the running server.
// discipline-allow: suppression-reason one argument per probe.ts dependency (clock, budget, select, readers); a struct would only rename them
#[allow(clippy::too_many_arguments)]
async fn inventory_and_lists(
    params: &ProbeParams,
    deps: &Deps,
    external: Option<&ExternalServer>,
    known: &mut Known,
    http: &Http,
    cwd: &Path,
    version: &str,
    timing: &Timing,
    scans: &catalog::Scans,
) -> Result<Option<ProbeReport>, String> {
    let clock = &timing.clock;
    let budget = timing.deadline;
    if !runtime::classify(version).is_some_and(|(is_v2, found)| is_v2 && found == version) {
        return Err("Invalid running version".into());
    }
    known.version = Some(version.to_owned());
    let directory = cwd.to_string_lossy().into_owned();
    let first = loop {
        let remaining = budget.saturating_sub(clock.now());
        if remaining.is_zero() {
            return Ok(None);
        }
        match read_inventory(http, &directory, remaining).await {
            Ok(first) => break first,
            Err(error) => {
                if clock.now() >= budget || matches!(error, ReadError::TimedOut) {
                    return Ok(None);
                }
                if !matches!(&error, ReadError::Call(call) if inventory::activating(call)) {
                    return Err("Invalid model catalog".into());
                }
                clock
                    .sleep(Duration::from_secs(1).min(budget.saturating_sub(clock.now())))
                    .await;
            }
        }
    };
    let mut previous = inventory::fingerprint(&first.0, &first.1);
    let deadline = (clock.now() + Duration::from_secs(5)).min(budget);
    let mut settled = None;
    while clock.now() < deadline {
        clock
            .sleep(Duration::from_millis(250).min(deadline.saturating_sub(clock.now())))
            .await;
        let remaining = deadline.saturating_sub(clock.now());
        if remaining.is_zero() {
            break;
        }
        let Ok(current) = read_inventory(http, &directory, remaining).await else {
            break;
        };
        let next = inventory::fingerprint(&current.0, &current.1);
        if next.is_some() && next == previous {
            settled = Some(current);
            break;
        }
        previous = next;
    }
    let Some((models, names)) = settled else {
        return Ok(None);
    };
    let inventory = inventory::project_models(&models, &names);
    let ready = !inventory.is_empty();
    let catalog = catalog::read(http, params.cwd.as_deref(), timing, scans).await;
    let checked_at = crate::sink::iso_now();
    let instance_id = if params.instance_id.is_empty() {
        "opencode"
    } else {
        params.instance_id.as_str()
    };
    let usage = usage(
        params,
        deps,
        external,
        http,
        &directory,
        instance_id,
        &checked_at,
        timing,
    )
    .await;
    let count = inventory.len();
    let probe = serde_json::from_value(json!({
        "installed": known.installed,
        "version": version,
        "status": if ready { "ready" } else { "warning" },
        "auth": {"status": if ready { "authenticated" } else { "unknown" }},
        "models": inventory,
        "checkedAt": checked_at,
        "message": if ready {
            format!("OpenCode {version} lists {count} model{}.", if count == 1 { "" } else { "s" })
        } else {
            NO_MODELS.to_owned()
        },
    }))
    .map_err(|_| "invalid OpenCode probe result".to_owned())?;
    Ok(Some(report(
        probe,
        Some(capabilities_for(version)),
        usage,
        catalog,
    )))
}

/// probe.ts:315-350: the server's limits, else (404/405/html only) the legacy Go credentials,
/// never for an external server unless a reader was injected.
// discipline-allow: suppression-reason one argument per probe.ts usage input (clock, budget, server, readers); a struct would only rename them
#[allow(clippy::too_many_arguments)]
async fn usage(
    params: &ProbeParams,
    deps: &Deps,
    external: Option<&ExternalServer>,
    http: &Http,
    directory: &str,
    instance_id: &str,
    checked_at: &str,
    timing: &Timing,
) -> UsageReport {
    let remaining = timing.deadline.saturating_sub(timing.clock.now());
    if remaining.is_zero() {
        return UsageReport::Unchanged;
    }
    let timeout = usage_limits::TIMEOUT.min(remaining);
    if let Some(server) =
        usage_limits::read(http, Some(directory), instance_id, checked_at, timeout).await
    {
        return server;
    }
    let remaining = timing.deadline.saturating_sub(timing.clock.now());
    if remaining.is_zero() || (deps.go_usage.is_none() && external.is_some()) {
        return UsageReport::Unchanged;
    }
    let request = GoUsageRequest {
        instance_id: instance_id.to_owned(),
        checked_at: checked_at.to_owned(),
        launch: params.launch.clone(),
        timeout: GO_USAGE_TIMEOUT.min(remaining),
    };
    match &deps.go_usage {
        Some(reader) => reader(request).await,
        None => go_usage(request).await,
    }
}

/// The real legacy reader ([crate::v1::read_go_usage]) within the request's bound.
async fn go_usage(request: GoUsageRequest) -> UsageReport {
    let read = crate::v1::read_go_usage(
        &request.instance_id,
        &request.checked_at,
        request.launch.as_ref(),
    );
    match tokio::time::timeout(request.timeout, read).await {
        Ok(report) => report,
        Err(_) => UsageReport::Snapshot(unavailable_usage_snapshot(
            request.instance_id.into(),
            request.checked_at,
        )),
    }
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "probe_entry_tests.rs"]
mod entry_tests;
