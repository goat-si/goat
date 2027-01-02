#![cfg(target_os = "linux")]
use super::policy::{self, Config, Features};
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
/// How often [keep_detached] looks again for processes that were started while it moved their parents, and how
/// long it goes on: the thread of the agent waits for it.
const KEEP_ROUNDS: usize = 10;
const KEEP_DEADLINE: Duration = Duration::from_secs(5);
/// The `oom_score_adj` of a command in its own scope: when the whole machine runs out of memory, the
/// kernel picks it before the agent (0).
const TOOL_OOM_SCORE_ADJ: i32 = 500;

/// The answer of one check.
#[derive(Debug)]
pub(super) struct Probe {
    pub(super) state: LimitState,
    pub(super) reason: Option<String>,
    /// The answer may change (the manager refused or did not answer): check again later.
    pub(super) transient: bool,
    pub(super) config: Option<Config>,
    /// The limits of a command's own scope; None: commands share their agent's scope.
    pub(super) tool: Option<Config>,
    /// What this manager has not refused as unknown so far.
    pub(super) features: Mutex<Features>,
    /// The check scope's `memory.oom.group`: true when the kernel ends the whole scope at once.
    pub(super) oom_group: Option<bool>,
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
static TOOLS_CONFINED: AtomicU64 = AtomicU64::new(0);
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
            tool: from.tool.clone(),
            features: Mutex::new(from.features()),
            oom_group: from.oom_group,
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
    pub(super) tool_max: Option<String>,
    pub(super) tool_high: Option<String>,
    /// Physical RAM in bytes.
    pub(super) physical: Option<u64>,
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
            tool_max: env("GOAT2_TOOL_MEMORY_MAX"),
            tool_high: env("GOAT2_TOOL_MEMORY_HIGH"),
            physical: std::fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|text| policy::mem_total(&text)),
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

impl Failure {
    /// Trying another scope would not help: the manager is not answering or the child is gone.
    fn is_final(&self) -> bool {
        self.timed_out || self.reason == CHILD_GONE
    }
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
            tool: None,
            features: Mutex::new(Features::ALL),
            oom_group: None,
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
        let tool = match policy::tool_config(
            machine.tool_max.as_deref(),
            machine.tool_high.as_deref(),
            &config,
            machine.physical,
        ) {
            Ok(tool) => tool,
            Err(reason) => return unavailable(&reason),
        };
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
            tool,
            features: Mutex::new(Features::ALL),
            oom_group: None,
            busctl: Some(busctl),
            bound: policy::own_user_service(own_path, uid),
            bus_env,
        };
        match probe.trial(machine.sleep.as_deref()) {
            Ok(oom_group) => probe.oom_group = oom_group,
            Err(reason) => {
                probe.state = LimitState::Unavailable;
                probe.reason = Some(reason);
                probe.transient = true;
            }
        }
        probe
    }

    fn features(&self) -> Features {
        *self.features.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What systemd does to a scope after an out-of-memory kill in it, for diagnostics.
    fn oom_policy(&self) -> Option<&'static str> {
        if self.state != LimitState::Available {
            None
        } else if self.oom_group == Some(true) {
            Some("kill")
        } else {
            self.features().oom_policy.then_some("continue")
        }
    }

    /// Adopt a real `sleep` child the way agents are adopted and read its scope's `memory.max`.
    /// Returns its `memory.oom.group`, where the kernel has one.
    fn trial(&self, sleep: Option<&Path>) -> Result<Option<bool>, String> {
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
                let dir = Path::new(CGROUP_ROOT).join(path.trim_start_matches('/'));
                let value = std::fs::read_to_string(dir.join("memory.max")).map_err(|_| {
                    "the memory controller is not delegated to the systemd user manager".to_owned()
                })?;
                let value = value.trim();
                if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
                    let group = std::fs::read_to_string(dir.join("memory.oom.group")).ok();
                    Ok((scope, group.map(|text| text.trim() == "1")))
                } else {
                    Err(format!(
                        "the check scope's memory.max is {value:?}, not a limit"
                    ))
                }
            });
        let _ = child.kill();
        let _ = child.wait();
        if let Ok((scope, _)) = &result {
            let _ = self.call(&policy::stop_args(scope.unit()));
        }
        result.map(|(_, oom_group)| oom_group)
    }

    /// Move `pid` into a new limited scope, wait (bounded) until it is there, then bring
    /// the processes it started meanwhile. Returns the scope and how many of those stayed outside.
    pub(super) fn adopt(
        &self,
        pid: u32,
        start_time: Option<u64>,
    ) -> Result<(AgentScope, usize), Failure> {
        let scope = self.adopt_alone(pid, start_time)?;
        let outside = self.capture(pid, &scope);
        Ok((scope, outside))
    }

    /// [Self::adopt] without what the process started.
    fn adopt_alone(&self, pid: u32, start_time: Option<u64>) -> Result<AgentScope, Failure> {
        let config = self.config.as_ref().ok_or("no memory limit configured")?;
        let unit = policy::unit_name(
            std::process::id(),
            pid,
            NEXT_UNIT.fetch_add(1, Ordering::Relaxed),
        );
        self.enter(unit, pid, start_time, |unit, features| {
            policy::start_args(unit, pid, config, self.bound.as_deref(), features)
        })
    }

    /// [Self::adopt] for one command: its own scope with the `config` limits, bound to the scope
    /// `agent` when there is one.
    fn adopt_tool(
        &self,
        config: &Config,
        agent: Option<&AgentScope>,
        pid: u32,
        start_time: Option<u64>,
    ) -> Result<(AgentScope, usize), Failure> {
        let unit = policy::tool_unit_name(
            std::process::id(),
            pid,
            NEXT_UNIT.fetch_add(1, Ordering::Relaxed),
        );
        let (agent, bound) = (agent.map(AgentScope::unit), self.bound.as_deref());
        let scope = self.enter(unit, pid, start_time, |unit, features| {
            policy::tool_start_args(unit, pid, config, agent, bound, features)
        })?;
        let outside = self.capture(pid, &scope);
        raise_oom_scores(&scope, pid, start_time);
        Ok((scope, outside))
    }

    /// Place a command of the session in the scope `agent`: its own scope, else that session's
    /// scope, else (the session's scope is gone) its own without a session. Returns the scope, how
    /// many early processes stayed outside, and whether the scope belongs to this command.
    fn place_tool(
        &self,
        agent: &AgentScope,
        pid: u32,
        start_time: Option<u64>,
    ) -> Result<(AgentScope, usize, bool), Failure> {
        let Some(config) = self.tool.as_ref() else {
            return self.join_or_adopt(agent, pid, start_time);
        };
        let refused = match self.adopt_tool(config, Some(agent), pid, start_time) {
            Ok((scope, outside)) => return Ok((scope, outside, true)),
            Err(failure) if failure.is_final() => return Err(failure),
            // A short command that already ended and left nothing running: nothing to place.
            Err(_) if ended(pid) && policy::descendants(pid, &processes()).is_empty() => {
                return Err(CHILD_GONE.into());
            }
            Err(failure) => failure.reason,
        };
        match self.join(agent, pid, start_time) {
            Ok(outside) => {
                // It shares the agent's limit after all: at least be the first one killed there.
                if same_process(pid, start_time) {
                    raise_oom_score(pid, TOOL_OOM_SCORE_ADJ);
                }
                set_last_fallback(format!("a command shares its agent's scope: {refused}"));
                Ok((agent.clone(), outside, false))
            }
            Err(failure) if failure.is_final() => Err(failure),
            Err(_) => self
                .adopt_tool(config, None, pid, start_time)
                .map(|(scope, outside)| (scope, outside, true)),
        }
    }

    /// Put `pid` into the session's scope; if that scope is gone, into its own.
    fn join_or_adopt(
        &self,
        scope: &AgentScope,
        pid: u32,
        start_time: Option<u64>,
    ) -> Result<(AgentScope, usize, bool), Failure> {
        match self.join(scope, pid, start_time) {
            Ok(outside) => Ok((scope.clone(), outside, false)),
            Err(failure) if failure.is_final() => Err(failure),
            Err(_) => self
                .adopt(pid, start_time)
                .map(|(scope, outside)| (scope, outside, true)),
        }
    }

    /// Start a scope with `args`, again without a property this manager does not know. What it
    /// refused is remembered, so later scopes ask once.
    fn start_scope(&self, args: impl Fn(Features) -> Vec<String>) -> Result<(), Failure> {
        let mut features = self.features();
        loop {
            let Err(failure) = self.call(&args(features)) else {
                return Ok(());
            };
            let Some(fewer) = features.without_refused(&failure.reason) else {
                return Err(failure);
            };
            features = fewer;
            let mut known = self.features.lock().unwrap_or_else(PoisonError::into_inner);
            *known = known.without_refused(&failure.reason).unwrap_or(*known);
        }
    }

    /// Start the scope `unit` for `pid` with `args` and wait (bounded) until it is there.
    fn enter(
        &self,
        unit: String,
        pid: u32,
        start_time: Option<u64>,
        args: impl Fn(&str, Features) -> Vec<String>,
    ) -> Result<AgentScope, Failure> {
        if !same_process(pid, start_time) {
            return Err(CHILD_GONE.into());
        }
        self.start_scope(|features| args(&unit, features))?;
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
        Ok(AgentScope { unit })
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

    /// Move what left the process tree of `agent` out of its scope into a new one. What one of its commands put into a
    /// scope of its own stays there.
    pub(super) fn keep_detached(&self, agent: u32) -> Result<Option<AgentScope>, String> {
        let host = std::process::id();
        let path = cgroup_of(agent).unwrap_or_default();
        let Some(unit) = policy::scope_of(&path, host, agent) else {
            return Ok(None);
        };
        // It ended by itself and is only still listed. Its stop is an ordinary one.
        if ended(agent) {
            return Ok(None);
        }
        let agent_started = start_time(agent);
        let in_scope = |pid: &u32| {
            cgroup_of(*pid).is_some_and(|path| path.split('/').any(|part| part == unit))
        };
        // Each with the start time it had while it was in the scope, so no later process is taken for it.
        let waiting = || -> Vec<(u32, Option<u64>)> {
            let rows = processes();
            let members: Vec<u32> = (rows.iter().map(|(pid, ..)| *pid))
                .filter(|pid| in_scope(pid) && !ended(*pid) && is_ours(*pid))
                .collect();
            (policy::detached(agent, host, &members, &rows).into_iter())
                .map(|pid| (pid, start_time(pid)))
                .filter(|(pid, _)| in_scope(pid))
                .collect()
        };
        let deadline = Instant::now() + KEEP_DEADLINE;
        let mut scope = None;
        let mut why = "its commands keep starting processes".to_owned();
        for _ in 0..KEEP_ROUNDS {
            let left = waiting();
            // Without the agent, its own programs look like something that it left running.
            if ended(agent) || !same_process(agent, agent_started) {
                return Err("the agent ended meanwhile".to_owned());
            }
            let Some(&(first, started)) = left.first() else {
                return Ok(scope);
            };
            if Instant::now() >= deadline {
                break;
            }
            let moved = match &scope {
                Some(scope) => self.attach(scope, &left, deadline),
                None => (self.adopt_alone(first, started)).map(|made| scope = Some(made)),
            };
            if let Err(failure) = moved {
                // The process exited, or the new scope emptied and is gone. Look again.
                why = failure.reason;
                scope = None;
            }
        }
        Err(why)
    }

    /// Attach `left` to `scope`, all at once, then one by one until `deadline` when that is refused, e.g. because
    /// one of them exited. An error when none could be attached.
    fn attach(
        &self,
        scope: &AgentScope,
        left: &[(u32, Option<u64>)],
        deadline: Instant,
    ) -> Result<(), Failure> {
        let all: Vec<u32> = left.iter().map(|(pid, _)| *pid).collect();
        let mut answer = self.call(&policy::attach_args(scope.unit(), &all));
        if answer.is_err() && left.len() > 1 {
            for (pid, started) in left {
                if Instant::now() >= deadline {
                    break;
                }
                let one = policy::attach_args(scope.unit(), &[*pid]);
                if same_process(*pid, *started) && self.call(&one).is_ok() {
                    answer = Ok(());
                }
            }
        }
        answer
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

/// Raise `pid`'s `oom_score_adj` to `target` unless it is that high already. Best effort: the process may
/// be gone or belong to another user. True when it was raised.
fn raise_oom_score(pid: u32, target: i32) -> bool {
    let file = format!("/proc/{pid}/oom_score_adj");
    std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
        .is_some_and(|score| score < target)
        && std::fs::write(&file, target.to_string()).is_ok()
}

/// [raise_oom_score] for the command `root` and everything it started before that (later processes
/// inherit the score). Each pid is checked right before the write: it still is the same process, in
/// `scope`.
fn raise_oom_scores(scope: &AgentScope, root: u32, start_time: Option<u64>) {
    let suffix = format!("/{}", scope.unit());
    if !same_process(root, start_time) {
        return;
    }
    raise_oom_score(root, TOOL_OOM_SCORE_ADJ);
    // A process not raised yet may start another one meanwhile: look again while there are any.
    for _ in 0..3 {
        let mut raised = false;
        for pid in policy::descendants(root, &processes()) {
            let started = self::start_time(pid);
            if cgroup_of(pid).is_some_and(|path| path.ends_with(&suffix))
                && same_process(pid, started)
            {
                raised |= raise_oom_score(pid, TOOL_OOM_SCORE_ADJ);
            }
        }
        if !raised {
            return;
        }
    }
}

fn note(counter: &AtomicU64, reason: String) {
    counter.fetch_add(1, Ordering::Relaxed);
    set_last_fallback(reason);
}

fn set_last_fallback(reason: String) {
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
        MemoryLimit::Join(scope) => probe.join_or_adopt(scope, pid, start_time),
        MemoryLimit::ToolOf(agent) => probe.place_tool(agent, pid, start_time),
    };
    match placed {
        Ok((scope, outside, owned)) => {
            CONFINED.fetch_add(1, Ordering::Relaxed);
            if owned && scope.unit().starts_with(policy::TOOL_PREFIX) {
                TOOLS_CONFINED.fetch_add(1, Ordering::Relaxed);
            }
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

/// [super::keep_detached]. Without a kept answer this host has made no scope.
pub(super) fn keep_detached(agent: u32) -> Result<Option<AgentScope>, String> {
    // The answer keeps the bus details even while placing is suspended.
    let probe = kept().as_ref().map(|k| Arc::clone(&k.probe));
    probe.map_or(Ok(None), |probe| probe.keep_detached(agent))
}

/// Whether `pid` runs as this host's user. What a command runs as somebody else (`sudo`) is not for GOAT to move.
fn is_ours(pid: u32) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|entry| entry.uid() == uid)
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

/// True when `pid` ended (reaped or not).
fn ended(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |s| policy::stat_ended(&s))
}

const CHILD_GONE: &str = "the child exited before it was placed";

pub(super) fn status() -> LimitStatus {
    let probe = probe();
    let config = probe.config.as_ref();
    LimitStatus {
        state: probe.state,
        memory_max: config.map(|c| c.max_text.clone()),
        memory_high: config.and_then(|c| c.high.as_ref().map(|(_, text)| text.clone())),
        oom_policy: probe.oom_policy().map(str::to_owned),
        tool_memory_max: probe.tool.as_ref().map(|c| c.max_text.clone()),
        bound_to: probe.bound.clone(),
        reason: probe.reason.clone(),
        confined: CONFINED.load(Ordering::Relaxed),
        tool_scopes_confined: TOOLS_CONFINED.load(Ordering::Relaxed),
        partial: PARTIAL.load(Ordering::Relaxed),
        fell_back: FELL_BACK.load(Ordering::Relaxed),
        last_fallback: LAST_FALLBACK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
    }
}
