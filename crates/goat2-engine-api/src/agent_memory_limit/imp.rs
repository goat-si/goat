#![cfg(target_os = "linux")]
use super::policy::{self, Config};
use super::{AgentScope, LimitState, LimitStatus, MemoryLimit, Shared};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
/// A `busctl` call is ended after this; its D-Bus timeout is shorter.
pub(super) const CALL_DEADLINE: Duration = Duration::from_secs(3);
/// How long an adopted child may take to show up in its scope (the scope starts after the call).
const JOIN_DEADLINE: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(2);

/// The answer of one check.
#[derive(Debug)]
pub(super) struct Probe {
    pub(super) state: LimitState,
    pub(super) reason: Option<String>,
    /// The answer may change (the manager refused or did not answer): check again later.
    pub(super) transient: bool,
    pub(super) config: Option<Config>,
    pub(super) busctl: Option<PathBuf>,
    pub(super) bound: Option<String>,
    pub(super) bus_env: Vec<(String, String)>,
}

/// The kept answer, and when to check again after one that may change.
struct Kept {
    probe: Arc<Probe>,
    retry_at: Option<Instant>,
    failures: u32,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
/// One check at a time; others wait for its answer.
static CHECKING: Mutex<()> = Mutex::new(());
static CONFINED: AtomicU64 = AtomicU64::new(0);
static PARTIAL: AtomicU64 = AtomicU64::new(0);
static FELL_BACK: AtomicU64 = AtomicU64::new(0);
static LAST_FALLBACK: Mutex<Option<String>> = Mutex::new(None);
static NEXT_UNIT: AtomicU64 = AtomicU64::new(0);

fn kept() -> std::sync::MutexGuard<'static, Option<Kept>> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

fn fresh() -> Option<Arc<Probe>> {
    kept()
        .as_ref()
        .filter(|k| k.retry_at.is_none_or(|at| Instant::now() < at))
        .map(|k| Arc::clone(&k.probe))
}

/// The kept answer, checking the machine when there is none or a retry is due.
pub(super) fn probe() -> Arc<Probe> {
    if let Some(probe) = fresh() {
        return probe;
    }
    let _checking = CHECKING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(probe) = fresh() {
        return probe;
    }
    let failures = kept().as_ref().map_or(0, |k| k.failures);
    let probe = Arc::new(Probe::run(&Machine::this()));
    if probe.state == LimitState::Available {
        probe.sweep_stale();
    }
    keep(Arc::clone(&probe), failures);
    probe
}

fn keep(probe: Arc<Probe>, failures: u32) {
    let (retry_at, failures) = if probe.transient {
        (
            Some(Instant::now() + policy::backoff(failures)),
            failures + 1,
        )
    } else {
        (None, 0)
    };
    *kept() = Some(Kept {
        probe,
        retry_at,
        failures,
    });
}

/// A call for a child timed out: stop trying until the backoff passes, so later children do not
/// each wait for an unresponsive manager. The bus details stay, so scopes already made can
/// still be stopped.
fn suspend(from: &Probe, reason: &str) {
    let failures = kept().as_ref().map_or(0, |k| k.failures);
    keep(
        Arc::new(Probe {
            state: LimitState::Unavailable,
            reason: Some(reason.to_owned()),
            transient: true,
            config: from.config.clone(),
            busctl: from.busctl.clone(),
            bound: from.bound.clone(),
            bus_env: from.bus_env.clone(),
        }),
        failures,
    );
}

/// What the check reads from the machine; tests pass their own.
pub(super) struct Machine {
    pub(super) max: Option<String>,
    pub(super) high: Option<String>,
    pub(super) runtime_dir: Option<String>,
    pub(super) bus_address: Option<String>,
    pub(super) busctl: Option<PathBuf>,
    pub(super) sleep: Option<PathBuf>,
}

impl Machine {
    fn this() -> Self {
        let env = |name: &str| std::env::var(name).ok();
        let first = |paths: [&str; 2]| paths.iter().map(PathBuf::from).find(|p| p.is_file());
        Self {
            max: env("GOAT2_AGENT_MEMORY_MAX"),
            high: env("GOAT2_AGENT_MEMORY_HIGH"),
            runtime_dir: env("XDG_RUNTIME_DIR"),
            bus_address: env("DBUS_SESSION_BUS_ADDRESS"),
            busctl: first(["/usr/bin/busctl", "/bin/busctl"]),
            sleep: first(["/usr/bin/sleep", "/bin/sleep"]),
        }
    }
}

/// Why a call failed; a timeout suspends placing for a while.
pub(super) struct Failure {
    pub(super) reason: String,
    pub(super) timed_out: bool,
}

impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Self {
            reason,
            timed_out: false,
        }
    }
}

impl From<&str> for Failure {
    fn from(reason: &str) -> Self {
        reason.to_owned().into()
    }
}

impl Probe {
    fn off(state: LimitState, reason: impl Into<String>, config: Option<Config>) -> Self {
        Self {
            state,
            reason: Some(reason.into()),
            transient: false,
            config,
            busctl: None,
            bound: None,
            bus_env: Vec::new(),
        }
    }

    pub(super) fn run(machine: &Machine) -> Self {
        let config = match policy::config(machine.max.as_deref(), machine.high.as_deref()) {
            Ok(Some(config)) => config,
            Ok(None) => {
                return Self::off(LimitState::Disabled, "GOAT2_AGENT_MEMORY_MAX is off", None);
            }
            // A limit was asked for and cannot be given: a warning in diagnostics, and every
            // agent counted as running without one (an "off" here would hide a typo).
            Err(reason) => return Self::off(LimitState::Unavailable, reason, None),
        };
        let unavailable =
            |reason: &str| Self::off(LimitState::Unavailable, reason, Some(config.clone()));
        if !Path::new(CGROUP_ROOT).join("cgroup.controllers").is_file() {
            return unavailable("cgroup v2 is not mounted at /sys/fs/cgroup");
        }
        let own = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        let Some(own_path) = policy::cgroup_path(&own) else {
            return unavailable("this host has no cgroup v2 path");
        };
        if policy::inside_agent_scope(own_path) {
            return Self::off(
                LimitState::Disabled,
                "this host runs inside an agent's memory scope and keeps its agents there",
                Some(config),
            );
        }
        let Some(busctl) = machine.busctl.clone() else {
            return unavailable("busctl (systemd) is not installed");
        };
        let Some(runtime_dir) = machine.runtime_dir.clone().filter(|d| !d.is_empty()) else {
            return unavailable("XDG_RUNTIME_DIR is not set (no systemd user session)");
        };
        let mut bus_env = vec![("XDG_RUNTIME_DIR".to_owned(), runtime_dir)];
        if let Some(address) = machine.bus_address.clone().filter(|a| !a.is_empty()) {
            bus_env.push(("DBUS_SESSION_BUS_ADDRESS".to_owned(), address));
        }
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let mut probe = Self {
            state: LimitState::Available,
            reason: None,
            transient: false,
            config: Some(config),
            busctl: Some(busctl),
            bound: policy::own_user_service(own_path, uid),
            bus_env,
        };
        if let Err(reason) = probe.trial(machine.sleep.as_deref()) {
            probe.state = LimitState::Unavailable;
            probe.reason = Some(reason);
            probe.transient = true;
        }
        probe
    }

    /// Adopt a real `sleep` child the way agents are adopted and read its scope's `memory.max`.
    fn trial(&self, sleep: Option<&Path>) -> Result<(), String> {
        let sleep = sleep.ok_or("sleep is not installed for the memory limit check")?;
        let mut command = Command::new(sleep);
        command
            .arg("30")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = crate::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|e| format!("could not start the memory limit check: {e}"))?;
        let start_time = start_time(child.id());
        let result = self
            .adopt(child.id(), start_time)
            .map_err(|failure| failure.reason)
            .and_then(|(scope, _)| {
                let path = cgroup_of(child.id()).ok_or("the check child has no cgroup")?;
                let file = Path::new(CGROUP_ROOT)
                    .join(path.trim_start_matches('/'))
                    .join("memory.max");
                let value = std::fs::read_to_string(&file).map_err(|_| {
                    "the memory controller is not delegated to the systemd user manager".to_owned()
                })?;
                let value = value.trim();
                if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
                    Ok(scope)
                } else {
                    Err(format!(
                        "the check scope's memory.max is {value:?}, not a limit"
                    ))
                }
            });
        let _ = child.kill();
        let _ = child.wait();
        if let Ok(scope) = &result {
            let _ = self.call(&policy::stop_args(scope.unit()));
        }
        result.map(drop)
    }

    /// Move `pid` into a new limited scope, wait (bounded) until it is there, then bring
    /// the processes it started meanwhile. Returns the scope and how many of those stayed outside.
    pub(super) fn adopt(
        &self,
        pid: u32,
        start_time: Option<u64>,
    ) -> Result<(AgentScope, usize), Failure> {
        let config = self.config.as_ref().ok_or("no memory limit configured")?;
        if !same_process(pid, start_time) {
            return Err(CHILD_GONE.into());
        }
        let unit = policy::unit_name(
            std::process::id(),
            pid,
            NEXT_UNIT.fetch_add(1, Ordering::Relaxed),
        );
        self.call(&policy::start_args(
            &unit,
            pid,
            config,
            self.bound.as_deref(),
        ))?;
        let deadline = Instant::now() + JOIN_DEADLINE;
        loop {
            match cgroup_of(pid) {
                None => return Err("the child exited before it joined its scope".into()),
                // Moved; still the child (its pid was not reused meanwhile)? Otherwise the
                // scope holds another process: neither claim nor stop it.
                Some(path) if path.ends_with(&format!("/{unit}")) => {
                    if same_process(pid, start_time) {
                        break;
                    }
                    return Err(CHILD_GONE.into());
                }
                Some(_) if Instant::now() >= deadline => {
                    return Err("the child did not join its scope in time".into());
                }
                Some(_) => std::thread::sleep(POLL),
            }
        }
        let scope = AgentScope { unit };
        let outside = self.capture(pid, &scope);
        Ok((scope, outside))
    }

    /// Put `pid` (and what it started meanwhile) into the existing `scope`.
    fn join(
        &self,
        scope: &AgentScope,
        pid: u32,
        start_time: Option<u64>,
    ) -> Result<usize, Failure> {
        if !same_process(pid, start_time) {
            return Err(CHILD_GONE.into());
        }
        self.call(&policy::attach_args(scope.unit(), &[pid]))?;
        if !same_process(pid, start_time) {
            return Err(CHILD_GONE.into());
        }
        Ok(self.capture(pid, scope))
    }

    /// Attach `root`'s descendants and process group that are not in `scope` yet (all at once,
    /// then one by one when that fails, e.g. one of them exited). Returns how many live ones stayed
    /// outside.
    fn capture(&self, root: u32, scope: &AgentScope) -> usize {
        let suffix = format!("/{}", scope.unit());
        let outside = || -> Vec<u32> {
            policy::descendants(root, &processes())
                .into_iter()
                .filter(|&pid| cgroup_of(pid).is_some_and(|path| !path.ends_with(&suffix)))
                .collect()
        };
        let stray = outside();
        if stray.is_empty() {
            return 0;
        }
        if self
            .call(&policy::attach_args(scope.unit(), &stray))
            .is_err()
        {
            for pid in stray {
                let _ = self.call(&policy::attach_args(scope.unit(), &[pid]));
            }
        }
        outside().len()
    }

    /// Stop scopes of hosts that are gone (their processes end with them).
    fn sweep_stale(&self) {
        retry_pending_stops(self);
        let Ok(listed) = self.call_output(&policy::list_args(), true) else {
            return;
        };
        let own = std::process::id();
        for unit in policy::listed_units(&listed) {
            let gone = policy::unit_host_pid(&unit)
                .is_some_and(|host| host != own && !Path::new(&format!("/proc/{host}")).exists());
            if gone {
                let _ = self.call(&policy::stop_args(&unit));
            }
        }
    }

    /// One `busctl --user call` to the systemd user manager, bounded by [CALL_DEADLINE].
    pub(super) fn call(&self, args: &[String]) -> Result<(), Failure> {
        self.call_output(args, false).map(drop)
    }

    fn call_output(&self, args: &[String], json: bool) -> Result<String, Failure> {
        let busctl = self.busctl.as_ref().ok_or("busctl is not installed")?;
        let mut command = Command::new(busctl);
        command.args(["--user", "--timeout=2"]);
        if json {
            command.arg("--json=short");
        }
        command
            .arg("call")
            .args([
                "org.freedesktop.systemd1",
                "/org/freedesktop/systemd1",
                "org.freedesktop.systemd1.Manager",
            ])
            .args(args)
            .env_clear()
            .envs(self.bus_env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(if json { Stdio::piped() } else { Stdio::null() })
            .stderr(Stdio::piped());
        let mut child = crate::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|e| format!("could not run busctl: {e}"))?;
        let deadline = Instant::now() + CALL_DEADLINE;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
                Ok(None) | Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Failure {
                        reason: "the systemd user manager did not answer in time".to_owned(),
                        timed_out: true,
                    });
                }
            }
        };
        let read = |pipe: Option<&mut dyn Read>| {
            let mut text = String::new();
            if let Some(pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            text
        };
        if status.success() {
            return Ok(read(child.stdout.as_mut().map(|p| p as &mut dyn Read)));
        }
        let stderr = read(child.stderr.as_mut().map(|p| p as &mut dyn Read));
        Err(format!("systemd refused: {}", policy::short_reason(&stderr)).into())
    }
}

fn cgroup_of(pid: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    policy::cgroup_path(&text).map(str::to_owned)
}

/// Every process as (pid, parent, process group).
fn processes() -> Vec<(u32, u32, i32)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(|pid| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let (parent, group) = policy::stat_parent_group(&stat)?;
            Some((pid, parent, group))
        })
        .collect()
}

fn note(counter: &AtomicU64, reason: String) {
    counter.fetch_add(1, Ordering::Relaxed);
    *LAST_FALLBACK.lock().unwrap_or_else(PoisonError::into_inner) = Some(reason);
}

/// Place `pid` with the answer `probe` gives (blocking; runs on the placement thread).
pub(super) fn place_with(
    limit: &MemoryLimit,
    shared: &Shared,
    probe: &Probe,
) -> Option<AgentScope> {
    let (pid, start_time) = (shared.pid, shared.start_time);
    // The owner is gone (the child was stopped) or the child already exited: nothing to place,
    // and nothing must be moved (its pid may belong to another process by now).
    if shared.released.load(Ordering::SeqCst) || !same_process(pid, start_time) {
        return None;
    }
    if probe.state != LimitState::Available {
        if probe.state == LimitState::Unavailable {
            note(
                &FELL_BACK,
                probe
                    .reason
                    .clone()
                    .unwrap_or_else(|| "unavailable".to_owned()),
            );
        }
        return None;
    }
    let placed = match limit {
        MemoryLimit::None => return None,
        MemoryLimit::Own => probe
            .adopt(pid, start_time)
            .map(|(scope, outside)| (scope, outside, true)),
        // A session process joins the session's scope; if that scope is gone, its own.
        MemoryLimit::Join(scope) => match probe.join(scope, pid, start_time) {
            Ok(outside) => Ok((scope.clone(), outside, false)),
            Err(failure) if failure.timed_out || failure.reason == CHILD_GONE => Err(failure),
            Err(_) => probe
                .adopt(pid, start_time)
                .map(|(scope, outside)| (scope, outside, true)),
        },
    };
    match placed {
        Ok((scope, outside, owned)) => {
            CONFINED.fetch_add(1, Ordering::Relaxed);
            // The manager answers: stops that failed earlier get another try.
            retry_pending_stops(probe);
            if outside > 0 {
                note(
                    &PARTIAL,
                    format!("{outside} early processes stayed outside {}", scope.unit()),
                );
            }
            if owned {
                shared.made(scope.clone());
            }
            Some(scope)
        }
        Err(failure) if failure.reason == CHILD_GONE => None,
        Err(failure) => {
            if failure.timed_out {
                suspend(probe, &failure.reason);
            }
            note(&FELL_BACK, failure.reason);
            None
        }
    }
}

/// Run `work` on its own thread; when no thread can be started, the child keeps no limit.
fn background(shared: Arc<Shared>, work: impl FnOnce(&Shared) + Send + 'static) {
    let worker = Arc::clone(&shared);
    let started = std::thread::Builder::new()
        .name("goat2-agent-scope".to_owned())
        .spawn(move || work(&worker));
    if started.is_err() {
        note(
            &FELL_BACK,
            "could not start the placement thread".to_owned(),
        );
        shared.finish(None);
    }
}

pub(super) fn start(limit: MemoryLimit, shared: Arc<Shared>) {
    start_with(limit, shared, probe);
}

/// [start] with the answer from `source` (tests delay or replace it).
pub(super) fn start_with(
    limit: MemoryLimit,
    shared: Arc<Shared>,
    source: impl FnOnce() -> Arc<Probe> + Send + 'static,
) {
    background(shared, move |shared| {
        let scope = place_with(&limit, shared, &source());
        shared.finish(scope);
    });
}

/// Pauses before each try of a scope stop; one that still fails waits in [PENDING_STOPS].
const STOP_PAUSES: [Duration; 5] = [
    Duration::ZERO,
    Duration::from_secs(2),
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(300),
];
/// Scopes whose stop kept failing; tried again when the manager answers (a placement or a check).
static PENDING_STOPS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn stop_scope(probe: &Probe, unit: &str) -> bool {
    match probe.call(&policy::stop_args(unit)) {
        Ok(()) => true,
        // Already gone (collected once it emptied): nothing left to stop.
        Err(failure) => failure.reason.contains("not loaded"),
    }
}

fn retry_pending_stops(probe: &Probe) {
    let pending =
        std::mem::take(&mut *PENDING_STOPS.lock().unwrap_or_else(PoisonError::into_inner));
    for unit in pending {
        if !stop_scope(probe, &unit) {
            PENDING_STOPS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(unit);
        }
    }
}

/// Stop `scope` (its processes get SIGTERM, then SIGKILL after 5 s) on its own thread, trying
/// again with pauses while the manager does not answer.
pub(super) fn stop_in_background(scope: AgentScope) {
    let unit = scope.unit;
    let started = std::thread::Builder::new()
        .name("goat2-agent-scope-stop".to_owned())
        .spawn({
            let unit = unit.clone();
            move || {
                for pause in STOP_PAUSES {
                    std::thread::sleep(pause);
                    // The kept answer keeps the bus details even while placing is suspended.
                    let Some(probe) = kept().as_ref().map(|k| Arc::clone(&k.probe)) else {
                        return;
                    };
                    if probe.busctl.is_some() && stop_scope(&probe, &unit) {
                        return;
                    }
                }
                PENDING_STOPS
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(unit);
            }
        });
    if started.is_err() {
        PENDING_STOPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(unit);
    }
}

/// The start time of `pid` (clock ticks after boot), which tells it apart from a later process
/// with the same pid.
pub(super) fn start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    policy::stat_start_time(&stat)
}

/// True while `pid` is still the process whose start time was `start_time`.
fn same_process(pid: u32, start_time: Option<u64>) -> bool {
    match start_time {
        Some(expected) => self::start_time(pid) == Some(expected),
        None => false,
    }
}

const CHILD_GONE: &str = "the child exited before it was placed";

pub(super) fn status() -> LimitStatus {
    let probe = probe();
    let config = probe.config.as_ref();
    LimitStatus {
        state: probe.state,
        memory_max: config.map(|c| c.max_text.clone()),
        memory_high: config.and_then(|c| c.high.as_ref().map(|(_, text)| text.clone())),
        bound_to: probe.bound.clone(),
        reason: probe.reason.clone(),
        confined: CONFINED.load(Ordering::Relaxed),
        partial: PARTIAL.load(Ordering::Relaxed),
        fell_back: FELL_BACK.load(Ordering::Relaxed),
        last_fallback: LAST_FALLBACK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
    }
}
