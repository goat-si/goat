//! Per-agent memory limits on Linux (PERF-P1-07).
//!
//! A runaway agent, or a build its tools start, can take the whole machine's memory and push the
//! host into OOM. On Linux, when the user's systemd manager owns a cgroup v2 tree with the memory
//! controller, an agent child that opts in ([MemoryLimit::Own]) is moved, right after it is spawned,
//! into a transient scope of its own (`goat2-agent-<host pid>-<pid>-<n>.scope`) with `MemoryMax` and
//! `MemoryHigh`. The kernel then OOM-kills inside that scope instead of anywhere on the host. Processes
//! that belong to an agent session but are started by the host ([MemoryLimit::Join], e.g. ACP
//! client terminals) join the session's scope, so they share its budget.
//!
//! The child is spawned exactly as before; [place] returns at once and a background thread adopts
//! it (systemd `StartTransientUnit` with `PIDs`, sent with `busctl --user`), then attaches every process
//! the child started meanwhile (its descendants and its process group). Nothing runs between the
//! spawn and the agent's own exec and nothing on the start path waits for systemd, so pid, process
//! group, stdio, spawn errors, start time and stop handling stay what they were; a failure only
//! leaves that agent without a limit. Dropping the owning [Placement] (the child's
//! `ChildProcess`) stops the scope, which ends detached descendants too. When the host is its own user
//! service the scopes are bound to it (they stop after it, also when it crashes and restarts), and
//! each check stops scopes left behind by hosts that are gone.
//!
//! The host checks whether this works (cgroup v2, not already inside an agent scope, a user bus, a
//! real trial on a `sleep` child) and keeps the answer, with its reason, for [status], which host
//! diagnostics report. A check or call that failed in a way that can recover (the manager refused or
//! did not answer) is tried again after a backoff of 30 s doubling to 30 min. Other systems compile
//! only the no-op surface.
//!
//! Settings (host environment, read at each check): `GOAT2_AGENT_MEMORY_MAX` (unset: `80%` of physical
//! RAM; `off` disables; else `<n>[K|M|G|T]` or `1%`..`100%`) and `GOAT2_AGENT_MEMORY_HIGH` (unset: `70%`
//! when the maximum is the default, none when the maximum is set; `off`: none). A byte size below
//! 64M is refused (no agent starts in it). A value that is not a usable size leaves agents without a
//! limit and the state [LimitState::Unavailable] with the reason, never "off". The limits apply to
//! each agent on its own; they are a safety net against one runaway, not a budget for all agents
//! together, and not a security boundary (the scope is delegated to the user's own manager).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// How a spawned child is placed for memory limits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MemoryLimit {
    /// Left where the host is (probes, sign-in, short helpers).
    #[default]
    None,
    /// An agent session: its own scope with the host's limits.
    Own,
    /// A process of an agent session started by the host: joins that session's scope.
    Join(AgentScope),
}

/// The transient scope an agent was moved into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentScope {
    unit: String,
}

impl AgentScope {
    /// The systemd unit name (`goat2-agent-...scope`).
    pub fn unit(&self) -> &str {
        &self.unit
    }
}

/// Whether agents get a memory limit on this host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitState {
    /// Agent sessions are moved into limited scopes.
    Available,
    /// Turned off by a setting, or not wanted here (a host inside an agent scope).
    Disabled,
    /// Wanted, but this host cannot do it now (no cgroup v2, user bus or memory controller, the
    /// manager refused or did not answer, or the setting is not a usable size).
    Unavailable,
    /// Not Linux.
    Unsupported,
}

impl LimitState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Disabled => "disabled",
            Self::Unavailable => "unavailable",
            Self::Unsupported => "unsupported",
        }
    }
}

/// The host's memory limit setup and what happened to the agents started since.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitStatus {
    pub state: LimitState,
    /// The `MemoryMax` each agent scope gets, as configured (`80%`, `16G`).
    pub memory_max: Option<String>,
    pub memory_high: Option<String>,
    /// The host's own service unit the scopes are bound to (they stop after it stops).
    pub bound_to: Option<String>,
    /// Why the state is not [LimitState::Available].
    pub reason: Option<String>,
    /// Children moved into (or joined to) a scope.
    pub confined: u64,
    /// Of those, children some of whose early processes stayed outside their scope.
    pub partial: u64,
    /// Children that asked for a limit and run without one.
    pub fell_back: u64,
    /// Why the last child ran without a limit, or had processes left outside.
    pub last_fallback: Option<String>,
}

/// The host's memory limit setup. Blocking: it may run the check (bounded to a few seconds), so
/// call it off async threads.
pub fn status() -> LimitStatus {
    imp::status()
}

/// What a placement shares with its background work.
struct Shared {
    /// The child, and its start time (Linux clock ticks after boot) read at once after its spawn,
    /// while it cannot have been reaped: placing checks it is still that process (no pid reuse).
    /// Only the Linux placement reads them.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pid: u32,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    start_time: Option<u64>,
    /// None while the child is being placed; then the scope it is in, if any.
    result: tokio::sync::watch::Sender<Option<Option<AgentScope>>>,
    /// The owning [Placement] was dropped: the scope it made must stop.
    released: AtomicBool,
    /// The scope this placement made (and so stops), once made.
    owned: Mutex<Option<AgentScope>>,
}

impl Shared {
    fn finish(&self, scope: Option<AgentScope>) {
        self.result.send_replace(Some(scope));
    }

    /// Record the scope this placement made; stop it at once when its owner is already gone.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn made(&self, scope: AgentScope) {
        *self.owned.lock().unwrap_or_else(PoisonError::into_inner) = Some(scope);
        if self.released.load(Ordering::SeqCst) {
            self.stop_owned();
        }
    }

    fn stop_owned(&self) {
        let scope = self
            .owned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(scope) = scope {
            imp::stop_in_background(scope);
        }
    }
}

/// Where a child is placed for memory limits; the result comes from a background thread. The
/// placement [place] returns owns the scope it makes: dropping it stops that scope (ending every
/// process still in it). [Self::watcher] copies only watch.
pub struct Placement {
    shared: Option<Arc<Shared>>,
    owner: bool,
}

impl Placement {
    /// No placement: the child stays where the host is.
    pub fn none() -> Self {
        Self {
            shared: None,
            owner: false,
        }
    }

    /// The scope, when placing finished and the child is in one.
    pub fn current(&self) -> Option<AgentScope> {
        self.shared
            .as_ref()
            .and_then(|shared| shared.result.borrow().clone().flatten())
    }

    /// True once placing finished (at once for [Self::none]).
    pub fn is_settled(&self) -> bool {
        self.shared
            .as_ref()
            .is_none_or(|shared| shared.result.borrow().is_some())
    }

    /// Wait until placing finished; the scope the child is in, if any.
    pub async fn wait(&self) -> Option<AgentScope> {
        let shared = self.shared.as_ref()?;
        let mut result = shared.result.subscribe();
        let settled = result.wait_for(Option::is_some).await;
        settled.ok().and_then(|value| value.clone().flatten())
    }

    /// A copy that watches the same placement and never stops its scope.
    pub fn watcher(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            owner: false,
        }
    }
}

impl Drop for Placement {
    fn drop(&mut self) {
        if let (true, Some(shared)) = (self.owner, &self.shared) {
            shared.released.store(true, Ordering::SeqCst);
            shared.stop_owned();
        }
    }
}

impl std::fmt::Debug for Placement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Placement")
            .field("settled", &self.is_settled())
            .field("scope", &self.current())
            .field("owner", &self.owner)
            .finish()
    }
}

/// Place the just-spawned child `pid` as `limit` asks. Returns at once; a background thread
/// does the work and never fails the child: one that cannot be placed runs without a limit and
/// [status] counts it. Keep the returned placement as long as the child: dropping it stops the
/// scope it made.
pub fn place(pid: u32, limit: &MemoryLimit) -> Placement {
    if *limit == MemoryLimit::None {
        return Placement::none();
    }
    let (result, _) = tokio::sync::watch::channel(None);
    let shared = Arc::new(Shared {
        pid,
        start_time: imp::start_time(pid),
        result,
        released: AtomicBool::new(false),
        owned: Mutex::new(None),
    });
    imp::start(limit.clone(), Arc::clone(&shared));
    Placement {
        shared: Some(shared),
        owner: true,
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::{AgentScope, LimitState, LimitStatus, MemoryLimit, Shared};
    use std::sync::Arc;

    pub(super) fn status() -> LimitStatus {
        LimitStatus {
            state: LimitState::Unsupported,
            memory_max: None,
            memory_high: None,
            bound_to: None,
            reason: Some("per-agent memory limits use Linux cgroup v2".to_owned()),
            confined: 0,
            partial: 0,
            fell_back: 0,
            last_fallback: None,
        }
    }

    pub(super) fn start_time(_pid: u32) -> Option<u64> {
        None
    }

    pub(super) fn start(_limit: MemoryLimit, shared: Arc<Shared>) {
        shared.finish(None);
    }

    pub(super) fn stop_in_background(_scope: AgentScope) {}
}

#[cfg(any(target_os = "linux", test))]
mod policy {
    pub(super) const DEFAULT_MAX: &str = "80%";
    pub(super) const DEFAULT_HIGH: &str = "70%";
    pub(super) const UNIT_PREFIX: &str = "goat2-agent-";
    /// The smallest byte budget accepted: below it an agent is OOM-killed or throttled at start.
    pub(super) const MIN_BYTES: u64 = 64 << 20;

    /// A systemd memory size: bytes, or a share of physical RAM in units of 0.01 %.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Size {
        Bytes(u64),
        Permyriad(u32),
    }

    impl Size {
        /// `<n>` with an optional K, M, G or T (powers of 1024, as systemd reads them), or
        /// `<n>%` from 1 to 100.
        pub(super) fn parse(text: &str) -> Result<Self, String> {
            let text = text.trim();
            let bad = || format!("not a memory size: {text:?} (use e.g. 80% or 16G)");
            if let Some(percent) = text.strip_suffix('%') {
                let value: u32 = digits(percent).ok_or_else(bad)?;
                return if (1..=100).contains(&value) {
                    Ok(Self::Permyriad(value * 100))
                } else {
                    Err(bad())
                };
            }
            let (number, shift) = match text.chars().last().map(|c| c.to_ascii_uppercase()) {
                Some('K') => (&text[..text.len() - 1], 10),
                Some('M') => (&text[..text.len() - 1], 20),
                Some('G') => (&text[..text.len() - 1], 30),
                Some('T') => (&text[..text.len() - 1], 40),
                _ => (text, 0),
            };
            let value: u64 = digits(number).ok_or_else(bad)?;
            let bytes = value.checked_mul(1u64 << shift).ok_or_else(bad)?;
            if bytes == 0 {
                return Err(bad());
            }
            Ok(Self::Bytes(bytes))
        }

        /// [Self::parse] for a setting: a byte size must be at least [MIN_BYTES].
        fn parse_budget(text: &str) -> Result<Self, String> {
            match Self::parse(text)? {
                Self::Bytes(bytes) if bytes < MIN_BYTES => Err(format!(
                    "{:?} is below the 64M an agent needs to start (use e.g. 80% or 16G)",
                    text.trim()
                )),
                size => Ok(size),
            }
        }

        /// The `StartTransientUnit` property for `name` (`MemoryMax`, `MemoryHigh`): `t` bytes, or the
        /// `...Scale` form systemd uses for percentages (`u32::MAX` is 100 %).
        pub(super) fn property(self, name: &str) -> [String; 3] {
            match self {
                Self::Bytes(bytes) => [name.to_owned(), "t".to_owned(), bytes.to_string()],
                Self::Permyriad(permyriad) => {
                    let scale = u64::from(permyriad) * u64::from(u32::MAX) / 10_000;
                    [format!("{name}Scale"), "u".to_owned(), scale.to_string()]
                }
            }
        }
    }

    fn digits<T: std::str::FromStr>(text: &str) -> Option<T> {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    }

    /// The limits each agent scope gets.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(super) struct Config {
        pub(super) max: Size,
        pub(super) max_text: String,
        pub(super) high: Option<(Size, String)>,
    }

    fn is_off(text: &str) -> bool {
        matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "off" | "none" | "0" | "false" | "no"
        )
    }

    /// The settings from `GOAT2_AGENT_MEMORY_MAX` and `GOAT2_AGENT_MEMORY_HIGH`. `Ok(None)`: turned off.
    /// `Err`: a value that is not a usable size (agents get no limit; the reason says which).
    pub(super) fn config(max: Option<&str>, high: Option<&str>) -> Result<Option<Config>, String> {
        let max_set = max.is_some_and(|m| !m.trim().is_empty());
        let max_text = if max_set {
            max.unwrap_or_default().trim()
        } else {
            DEFAULT_MAX
        };
        if is_off(max_text) {
            return Ok(None);
        }
        let max =
            Size::parse_budget(max_text).map_err(|e| format!("GOAT2_AGENT_MEMORY_MAX: {e}"))?;
        let high_text = match high.map(str::trim).filter(|h| !h.is_empty()) {
            Some(text) if is_off(text) => None,
            Some(text) => Some(text),
            None if max_set => None,
            None => Some(DEFAULT_HIGH),
        };
        let high = match high_text {
            Some(text) => Some((
                Size::parse_budget(text).map_err(|e| format!("GOAT2_AGENT_MEMORY_HIGH: {e}"))?,
                text.to_owned(),
            )),
            None => None,
        };
        Ok(Some(Config {
            max,
            max_text: max_text.to_owned(),
            high,
        }))
    }

    /// The cgroup v2 path in `/proc/<pid>/cgroup` (its `0::` line).
    pub(super) fn cgroup_path(proc_cgroup: &str) -> Option<&str> {
        proc_cgroup
            .lines()
            .find_map(|line| line.strip_prefix("0::"))
            .map(str::trim)
            .filter(|path| path.starts_with('/'))
    }

    /// True when a component of `path` is an agent scope: this process runs inside an agent.
    pub(super) fn inside_agent_scope(path: &str) -> bool {
        path.split('/')
            .any(|part| part.starts_with(UNIT_PREFIX) && part.ends_with(".scope"))
    }

    /// The service unit of the user's own manager that this cgroup `path` belongs to
    /// (`/user.slice/user-<uid>.slice/user@<uid>.service/<slices>/<unit>.service`). None for anything
    /// else: a session, a scope, the system manager or another user's manager.
    pub(super) fn own_user_service(path: &str, uid: u32) -> Option<String> {
        let manager = format!("/user.slice/user-{uid}.slice/user@{uid}.service/");
        let rest = path.strip_prefix(&manager)?;
        let mut parts = rest.split('/');
        let unit = parts.next_back()?;
        if !parts.all(|slice| slice.ends_with(".slice")) {
            return None;
        }
        let name = unit.strip_suffix(".service")?;
        let valid = !name.is_empty()
            && unit
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:@\\".contains(&b));
        valid.then(|| unit.to_owned())
    }

    pub(super) fn unit_name(host_pid: u32, pid: u32, n: u64) -> String {
        format!("{UNIT_PREFIX}{host_pid}-{pid}-{n}.scope")
    }

    /// `busctl call` arguments after the object for `StartTransientUnit`: `pid` in a new scope
    /// `unit` with the limits, delegated (so later processes can join), collected when empty, and,
    /// when the host is a user service, bound to it and stopped after it.
    pub(super) fn start_args(
        unit: &str,
        pid: u32,
        config: &Config,
        bound: Option<&str>,
    ) -> Vec<String> {
        let mut props: Vec<Vec<String>> = vec![
            vec!["PIDs".into(), "au".into(), "1".into(), pid.to_string()],
            config.max.property("MemoryMax").to_vec(),
        ];
        if let Some((high, _)) = &config.high {
            props.push(high.property("MemoryHigh").to_vec());
        }
        props.push(vec!["Delegate".into(), "b".into(), "true".into()]);
        props.push(vec![
            "CollectMode".into(),
            "s".into(),
            "inactive-or-failed".into(),
        ]);
        props.push(vec![
            "Description".into(),
            "s".into(),
            "GOAT agent memory limit".into(),
        ]);
        // A stop (session end, host gone) sends SIGTERM, then SIGKILL after 5 s.
        props.push(vec!["TimeoutStopUSec".into(), "t".into(), "5000000".into()]);
        if let Some(service) = bound {
            props.push(vec![
                "BindsTo".into(),
                "as".into(),
                "1".into(),
                service.into(),
            ]);
            props.push(vec![
                "Before".into(),
                "as".into(),
                "1".into(),
                service.into(),
            ]);
        }
        let mut args = vec![
            "StartTransientUnit".to_owned(),
            "ssa(sv)a(sa(sv))".to_owned(),
            unit.to_owned(),
            "fail".to_owned(),
            props.len().to_string(),
        ];
        args.extend(props.into_iter().flatten());
        args.push("0".to_owned());
        args
    }

    /// `busctl call` arguments for `AttachProcessesToUnit` (`pids` into `unit`).
    pub(super) fn attach_args(unit: &str, pids: &[u32]) -> Vec<String> {
        let mut args = vec![
            "AttachProcessesToUnit".to_owned(),
            "ssau".to_owned(),
            unit.to_owned(),
            String::new(),
            pids.len().to_string(),
        ];
        args.extend(pids.iter().map(u32::to_string));
        args
    }

    /// `busctl call` arguments that stop `unit` (its processes end with it).
    pub(super) fn stop_args(unit: &str) -> Vec<String> {
        ["StopUnit", "ss", unit, "replace"]
            .map(str::to_owned)
            .to_vec()
    }

    /// `busctl call` arguments that list every agent scope.
    pub(super) fn list_args() -> Vec<String> {
        let pattern = format!("{UNIT_PREFIX}*.scope");
        ["ListUnitsByPatterns", "asas", "0", "1", &pattern]
            .map(str::to_owned)
            .to_vec()
    }

    /// Unit names in `busctl --json=short` output of `ListUnitsByPatterns`.
    pub(super) fn listed_units(json: &str) -> Vec<String> {
        let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        value["data"][0]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|unit| unit[0].as_str())
            .filter(|name| name.starts_with(UNIT_PREFIX))
            .map(str::to_owned)
            .collect()
    }

    /// The host pid in an agent scope's name (`goat2-agent-<host pid>-<pid>-<n>.scope`).
    pub(super) fn unit_host_pid(unit: &str) -> Option<u32> {
        let rest = unit.strip_prefix(UNIT_PREFIX)?.strip_suffix(".scope")?;
        rest.split('-').next()?.parse().ok()
    }

    /// The parent and process group in `/proc/<pid>/stat` (after the parenthesised name: state,
    /// ppid, pgrp).
    /// The start time in `/proc/<pid>/stat` (field 22 of proc(5), the 20th after the name).
    pub(super) fn stat_start_time(stat: &str) -> Option<u64> {
        let rest = &stat[stat.rfind(')')? + 1..];
        rest.split_whitespace().nth(19)?.parse().ok()
    }

    pub(super) fn stat_parent_group(stat: &str) -> Option<(u32, i32)> {
        let rest = &stat[stat.rfind(')')? + 1..];
        let mut fields = rest.split_whitespace().skip(1);
        let parent = fields.next()?.parse().ok()?;
        let group = fields.next()?.parse().ok()?;
        Some((parent, group))
    }

    /// The processes `root` started (its descendants) and the rest of its process group, without
    /// `root`, from (pid, parent, process group) rows.
    pub(super) fn descendants(root: u32, processes: &[(u32, u32, i32)]) -> Vec<u32> {
        let mut found: Vec<u32> = Vec::new();
        let mut frontier = vec![root];
        while let Some(parent) = frontier.pop() {
            for &(pid, ppid, _) in processes {
                if ppid == parent && pid != root && !found.contains(&pid) {
                    found.push(pid);
                    frontier.push(pid);
                }
            }
        }
        for &(pid, _, group) in processes {
            if i64::from(group) == i64::from(root) && pid != root && !found.contains(&pid) {
                found.push(pid);
            }
        }
        found.sort_unstable();
        found
    }

    /// The wait before checking again after the `failures`-th answer that may change: 30 s,
    /// doubling, at most 30 min.
    pub(super) fn backoff(failures: u32) -> std::time::Duration {
        std::time::Duration::from_secs((30u64 << failures.min(6)).min(1800))
    }

    /// A short, single-line reason from a tool's stderr.
    pub(super) fn short_reason(text: &str) -> String {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("no output");
        line.chars().take(200).collect()
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::policy::{self, Config};
    use super::{AgentScope, LimitState, LimitStatus, MemoryLimit, Shared};
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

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
                        "the memory controller is not delegated to the systemd user manager"
                            .to_owned()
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
                let gone = policy::unit_host_pid(&unit).is_some_and(|host| {
                    host != own && !Path::new(&format!("/proc/{host}")).exists()
                });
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

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn machine(busctl: Option<&str>) -> Machine {
            Machine {
                max: None,
                high: None,
                runtime_dir: std::env::var("XDG_RUNTIME_DIR")
                    .ok()
                    .or(Some("/run/user/0".into())),
                bus_address: None,
                busctl: busctl.map(PathBuf::from),
                sleep: ["/usr/bin/sleep", "/bin/sleep"]
                    .iter()
                    .map(PathBuf::from)
                    .find(|p| p.is_file()),
            }
        }

        fn inside_agent_scope() -> bool {
            let own = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
            policy::cgroup_path(&own).is_some_and(policy::inside_agent_scope)
        }

        /// Tests that change the kept answer run one at a time.
        static GLOBAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

        /// An owning placement for `pid` and the state its background work gets.
        fn placement_for(pid: u32) -> (super::super::Placement, Arc<Shared>) {
            let (result, _) = tokio::sync::watch::channel(None);
            let shared = Arc::new(Shared {
                pid,
                start_time: start_time(pid),
                result,
                released: std::sync::atomic::AtomicBool::new(false),
                owned: Mutex::new(None),
            });
            let placement = super::super::Placement {
                shared: Some(Arc::clone(&shared)),
                owner: true,
            };
            (placement, shared)
        }

        fn sleeper() -> std::process::Child {
            let mut command = Command::new("sleep");
            command
                .arg("60")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
            crate::spawn_guard::spawn_locked(|| command.spawn()).expect("sleep starts")
        }

        /// Machines that cannot adopt a child give a reason and no limit, never an error.
        #[test]
        fn falls_back_with_a_reason() {
            let off = Probe::run(&Machine {
                max: Some("off".into()),
                ..machine(None)
            });
            assert_eq!(off.state, LimitState::Disabled);
            assert!(off.reason.is_some() && !off.transient);

            // A value that is not a usable budget asked for a limit the host cannot give: that is
            // unavailable (a warning, and every agent counted as running without one), never "off".
            for (max, high, var) in [
                ("lots", None, "GOAT2_AGENT_MEMORY_MAX"),
                ("16GB", None, "GOAT2_AGENT_MEMORY_MAX"),
                ("512", None, "GOAT2_AGENT_MEMORY_MAX"),
                ("16G", Some("4K"), "GOAT2_AGENT_MEMORY_HIGH"),
            ] {
                let invalid = Probe::run(&Machine {
                    max: Some(max.into()),
                    high: high.map(Into::into),
                    ..machine(None)
                });
                assert_eq!(invalid.state, LimitState::Unavailable, "{max}: {invalid:?}");
                assert!(!invalid.transient, "{max}: a setting does not fix itself");
                assert!(
                    invalid.reason.as_deref().unwrap_or_default().contains(var),
                    "{max}: {invalid:?}"
                );
            }

            if !Path::new(CGROUP_ROOT).join("cgroup.controllers").is_file() {
                // No cgroup v2 here: that is itself the fallback under test.
                let probe = Probe::run(&machine(Some("/bin/false")));
                assert_eq!(probe.state, LimitState::Unavailable);
                return;
            }
            if inside_agent_scope() {
                // This test runs inside an agent's scope: the host keeps its agents there.
                let probe = Probe::run(&machine(Some("/bin/false")));
                assert_eq!(probe.state, LimitState::Disabled, "{probe:?}");
                return;
            }
            let no_busctl = Probe::run(&machine(None));
            assert_eq!(no_busctl.state, LimitState::Unavailable, "{no_busctl:?}");
            assert!(
                no_busctl
                    .reason
                    .as_deref()
                    .unwrap_or_default()
                    .contains("busctl")
            );
            assert!(!no_busctl.transient);

            let no_session = Probe::run(&Machine {
                runtime_dir: None,
                ..machine(Some("/bin/true"))
            });
            assert_eq!(no_session.state, LimitState::Unavailable, "{no_session:?}");

            // A manager that refuses (here: a busctl that always fails) may recover: check again later.
            let refused = Probe::run(&machine(Some("/bin/false")));
            assert_eq!(refused.state, LimitState::Unavailable, "{refused:?}");
            assert!(
                refused
                    .reason
                    .as_deref()
                    .unwrap_or_default()
                    .starts_with("systemd refused")
            );
            assert!(refused.transient);
        }

        /// A headless machine (a VM or container login without a systemd user session) often has
        /// a runtime folder but no user bus in it: the real busctl cannot reach a manager, so the
        /// host says why and checks again later.
        #[test]
        fn a_runtime_dir_without_a_user_bus_is_unavailable_and_retried() {
            let Some(busctl) = ["/usr/bin/busctl", "/bin/busctl"]
                .iter()
                .find(|p| Path::new(p).is_file())
            else {
                let probe = Probe::run(&machine(None));
                assert_eq!(probe.state, LimitState::Unavailable, "{probe:?}");
                return;
            };
            if !Path::new(CGROUP_ROOT).join("cgroup.controllers").is_file() || inside_agent_scope()
            {
                return; // Covered by falls_back_with_a_reason: no check runs here.
            }
            let runtime = tempfile::tempdir().unwrap();
            let probe = Probe::run(&Machine {
                runtime_dir: Some(runtime.path().to_str().unwrap().to_owned()),
                bus_address: None,
                ..machine(Some(busctl))
            });
            assert_eq!(probe.state, LimitState::Unavailable, "{probe:?}");
            assert!(probe.transient, "{probe:?}");
            // Refused at once, or (on a loaded machine) not answered within the call deadline.
            let reason = probe.reason.as_deref().unwrap_or_default();
            assert!(
                reason.starts_with("systemd refused") || reason.contains("did not answer"),
                "{probe:?}"
            );
        }

        /// An unresponsive manager never holds up a start: every placement returns unsettled at
        /// once, each ends without a limit after the call deadline, and placing is suspended so
        /// later children do not wait again.
        #[tokio::test(flavor = "multi_thread")]
        async fn an_unresponsive_manager_never_holds_up_a_start() {
            let dir = tempfile::tempdir().unwrap();
            let busctl = dir.path().join("busctl");
            std::fs::write(&busctl, "#!/bin/sh\nexec sleep 60\n").unwrap();
            std::fs::set_permissions(&busctl, std::fs::Permissions::from_mode(0o755)).unwrap();
            let hanging = Arc::new(Probe {
                state: LimitState::Available,
                reason: None,
                transient: false,
                config: policy::config(None, None).unwrap(),
                busctl: Some(busctl),
                bound: None,
                bus_env: Vec::new(),
            });
            let _global = GLOBAL.lock().await;
            let mut children: Vec<_> = (0..4).map(|_| sleeper()).collect();
            let placements: Vec<_> = children
                .iter()
                .map(|child| {
                    let (placement, shared) = placement_for(child.id());
                    let hanging = Arc::clone(&hanging);
                    start_with(MemoryLimit::Own, shared, move || hanging);
                    placement
                })
                .collect();
            // The hanging busctl cannot have answered: the caller got its placement back first.
            assert!(placements.iter().all(|p| !p.is_settled()));
            for placement in &placements {
                assert_eq!(placement.wait().await, None);
            }
            let suspended = fresh().expect("suspended answer kept");
            assert_eq!(suspended.state, LimitState::Unavailable);
            assert!(suspended.transient);
            assert!(
                suspended
                    .reason
                    .as_deref()
                    .unwrap_or_default()
                    .contains("did not answer")
            );
            *kept() = None;
            for child in &mut children {
                let _ = (child.kill(), child.wait());
            }
        }

        /// A placement whose owner was dropped (the child stopped) before the answer came does
        /// nothing, and so does one whose child exited (its pid may be another process's by then):
        /// systemd is never called.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_released_or_exited_child_is_never_moved() {
            let dir = tempfile::tempdir().unwrap();
            let calls = dir.path().join("calls");
            let busctl = dir.path().join("busctl");
            std::fs::write(
                &busctl,
                format!(
                    "#!/bin/sh
echo called >> '{}'
",
                    calls.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&busctl, std::fs::Permissions::from_mode(0o755)).unwrap();
            let logging = Arc::new(Probe {
                state: LimitState::Available,
                reason: None,
                transient: false,
                config: policy::config(None, None).unwrap(),
                busctl: Some(busctl),
                bound: None,
                bus_env: Vec::new(),
            });

            // Owner dropped while the answer is held back; the child is still alive.
            let mut alive = sleeper();
            let (owner, shared) = placement_for(alive.id());
            let watcher = owner.watcher();
            let (go, gate) = std::sync::mpsc::channel::<()>();
            let held = Arc::clone(&logging);
            start_with(MemoryLimit::Own, shared, move || {
                let _ = gate.recv();
                held
            });
            drop(owner);
            go.send(()).unwrap();
            assert_eq!(watcher.wait().await, None);

            // The child exited and was reaped before placing.
            let mut gone = sleeper();
            let (placement, shared) = placement_for(gone.id());
            let _ = (gone.kill(), gone.wait());
            let held = Arc::clone(&logging);
            start_with(MemoryLimit::Own, shared, move || held);
            assert_eq!(placement.wait().await, None);

            let _ = (alive.kill(), alive.wait());
            assert!(!calls.exists(), "systemd was called");
        }

        /// While placing is suspended (a call timed out), a scope made earlier still stops when its
        /// owner is dropped: the kept answer keeps the bus details.
        #[tokio::test(flavor = "multi_thread")]
        async fn an_owned_scope_stops_while_placing_is_suspended() {
            let _global = GLOBAL.lock().await;
            *kept() = None;
            let mut child = sleeper();
            let owner = super::super::place(child.id(), &MemoryLimit::Own);
            let scope = owner.wait().await;
            let probe = probe();
            if probe.state != LimitState::Available {
                assert_eq!(scope, None);
                let _ = (child.kill(), child.wait());
                *kept() = None;
                return;
            }
            assert!(scope.is_some());
            suspend(&probe, "the systemd user manager did not answer in time");
            assert_eq!(fresh().map(|p| p.state), Some(LimitState::Unavailable));
            drop(owner);
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut ended = None;
            while ended.is_none() && Instant::now() < deadline {
                ended = child.try_wait().unwrap();
                tokio::task::yield_now().await;
            }
            let _ = child.kill();
            let _ = child.wait();
            *kept() = None;
            assert!(
                ended.is_some(),
                "the scope was not stopped while placing was suspended"
            );
        }

        /// A scope whose host is gone is stopped at the next check, ending what still runs in it.
        #[test]
        fn scopes_of_gone_hosts_are_stopped() {
            let probe = Probe::run(&Machine::this());
            if probe.state != LimitState::Available {
                assert!(probe.reason.is_some(), "{probe:?}");
                return;
            }
            let mut gone = Command::new("true");
            let mut gone = crate::spawn_guard::spawn_locked(|| gone.spawn()).unwrap();
            let gone_pid = gone.id();
            gone.wait().unwrap();
            let mut orphan = sleeper();
            let unit = format!("{}{gone_pid}-{}-0.scope", policy::UNIT_PREFIX, orphan.id());
            let config = probe.config.clone().unwrap();
            assert!(
                probe
                    .call(&policy::start_args(&unit, orphan.id(), &config, None))
                    .is_ok()
            );
            let joined = Instant::now() + Duration::from_secs(10);
            while !cgroup_of(orphan.id()).is_some_and(|p| p.ends_with(&unit))
                && Instant::now() < joined
            {
                std::thread::yield_now();
            }
            assert!(cgroup_of(orphan.id()).is_some_and(|p| p.ends_with(&unit)));
            probe.sweep_stale();
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut ended = None;
            while ended.is_none() && Instant::now() < deadline {
                ended = orphan.try_wait().unwrap();
                std::thread::yield_now();
            }
            // Reap it either way (a no-op once it ended).
            let _ = orphan.kill();
            let _ = orphan.wait();
            assert!(ended.is_some(), "the gone host's scope was not stopped");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::policy::{self, Size};

    #[test]
    fn sizes() {
        assert_eq!(Size::parse("80%"), Ok(Size::Permyriad(8000)));
        assert_eq!(Size::parse("100%"), Ok(Size::Permyriad(10_000)));
        assert_eq!(Size::parse("16G"), Ok(Size::Bytes(16 << 30)));
        assert_eq!(Size::parse("512m"), Ok(Size::Bytes(512 << 20)));
        assert_eq!(Size::parse("4096"), Ok(Size::Bytes(4096)));
        for bad in [
            "0",
            "0%",
            "101%",
            "-1G",
            "1.5G",
            "G",
            "",
            "%",
            "99999999999999999999T",
            "8 G",
        ] {
            assert!(Size::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            Size::Permyriad(10_000).property("MemoryMax"),
            [
                "MemoryMaxScale".to_owned(),
                "u".to_owned(),
                u32::MAX.to_string()
            ]
        );
        assert_eq!(
            Size::Bytes(1024).property("MemoryHigh"),
            ["MemoryHigh".to_owned(), "t".to_owned(), "1024".to_owned()]
        );
    }

    #[test]
    fn settings() {
        let default = policy::config(None, None).unwrap().unwrap();
        assert_eq!(default.max_text, "80%");
        assert_eq!(default.high.as_ref().map(|(_, t)| t.as_str()), Some("70%"));
        // An explicit maximum brings no default throttle.
        let explicit = policy::config(Some("16G"), None).unwrap().unwrap();
        assert_eq!(explicit.max, Size::Bytes(16 << 30));
        assert_eq!(explicit.high, None);
        let both = policy::config(Some("16G"), Some("12G")).unwrap().unwrap();
        assert_eq!(both.high.map(|(s, _)| s), Some(Size::Bytes(12 << 30)));
        assert_eq!(
            policy::config(None, Some("off")).unwrap().unwrap().high,
            None
        );
        assert_eq!(policy::config(Some("off"), None), Ok(None));
        assert_eq!(policy::config(Some(" OFF "), Some("9G")), Ok(None));
        assert_eq!(
            policy::config(Some(""), None).unwrap().unwrap().max_text,
            "80%"
        );
        assert!(
            policy::config(Some("lots"), None)
                .unwrap_err()
                .contains("GOAT2_AGENT_MEMORY_MAX")
        );
        assert!(
            policy::config(None, Some("x"))
                .unwrap_err()
                .contains("GOAT2_AGENT_MEMORY_HIGH")
        );
        // A budget no agent can start in (a byte count meant as megabytes, a throttle of a few
        // kilobytes) is refused with the floor named, never applied.
        for (max, high, var) in [
            (Some("512"), None, "GOAT2_AGENT_MEMORY_MAX"),
            (Some("63M"), None, "GOAT2_AGENT_MEMORY_MAX"),
            (Some("16G"), Some("4K"), "GOAT2_AGENT_MEMORY_HIGH"),
        ] {
            let err = policy::config(max, high).unwrap_err();
            assert!(
                err.contains(var) && err.contains("64M"),
                "{max:?}/{high:?}: {err}"
            );
        }
        let floor = policy::config(Some("64M"), Some("64m")).unwrap().unwrap();
        assert_eq!(floor.max, Size::Bytes(64 << 20));
        assert_eq!(floor.high.map(|(s, _)| s), Some(Size::Bytes(64 << 20)));
        assert_eq!(
            policy::config(Some("1%"), None).unwrap().unwrap().max,
            Size::Permyriad(100)
        );
    }

    #[test]
    fn cgroup_paths() {
        let text =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/goat2-host.service\n";
        let path = policy::cgroup_path(text).unwrap();
        assert_eq!(
            policy::own_user_service(path, 1000).as_deref(),
            Some("goat2-host.service")
        );
        // Another user's manager, the system manager, a session and a scope are never bound.
        assert_eq!(policy::own_user_service(path, 1001), None);
        assert_eq!(
            policy::own_user_service("/system.slice/goat2.service", 1000),
            None
        );
        assert_eq!(
            policy::own_user_service("/user.slice/user-1000.slice/session-3.scope", 1000),
            None
        );
        assert_eq!(
            policy::own_user_service(
                "/user.slice/user-1000.slice/user@1000.service/app.slice/run-r1.scope",
                1000
            ),
            None
        );
        assert_eq!(
            policy::own_user_service(
                "/user.slice/user-1000.slice/user@1000.service/app.slice/x.service/sub",
                1000
            ),
            None
        );
        assert_eq!(policy::cgroup_path("1:name=systemd:/x\n"), None);
        assert!(policy::inside_agent_scope(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/goat2-agent-1-2-0.scope"
        ));
        assert!(!policy::inside_agent_scope(path));
    }

    #[test]
    fn systemd_call_arguments() {
        let config = policy::config(None, None).unwrap().unwrap();
        let unit = policy::unit_name(10, 20, 3);
        assert_eq!(unit, "goat2-agent-10-20-3.scope");
        let args = policy::start_args(&unit, 20, &config, Some("goat2-host.service"));
        let scale = |permyriad: u64| (permyriad * u64::from(u32::MAX) / 10_000).to_string();
        let expected: Vec<String> = [
            "StartTransientUnit",
            "ssa(sv)a(sa(sv))",
            "goat2-agent-10-20-3.scope",
            "fail",
            "9",
            "PIDs",
            "au",
            "1",
            "20",
            "MemoryMaxScale",
            "u",
            &scale(8000),
            "MemoryHighScale",
            "u",
            &scale(7000),
            "Delegate",
            "b",
            "true",
            "CollectMode",
            "s",
            "inactive-or-failed",
            "Description",
            "s",
            "GOAT agent memory limit",
            "TimeoutStopUSec",
            "t",
            "5000000",
            "BindsTo",
            "as",
            "1",
            "goat2-host.service",
            "Before",
            "as",
            "1",
            "goat2-host.service",
            "0",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(args, expected);
        let unbound = policy::start_args(
            &unit,
            20,
            &policy::config(Some("1G"), None).unwrap().unwrap(),
            None,
        );
        assert_eq!(unbound[4], "6");
        assert!(
            unbound
                .windows(3)
                .any(|w| w == ["MemoryMax", "t", "1073741824"])
        );
        assert!(
            !unbound
                .iter()
                .any(|a| a == "BindsTo" || a == "MemoryHighScale")
        );
        assert_eq!(
            policy::attach_args(&unit, &[5, 6]),
            [
                "AttachProcessesToUnit",
                "ssau",
                "goat2-agent-10-20-3.scope",
                "",
                "2",
                "5",
                "6"
            ]
        );
        assert_eq!(
            policy::stop_args(&unit),
            ["StopUnit", "ss", "goat2-agent-10-20-3.scope", "replace"]
        );
        assert_eq!(
            policy::list_args(),
            [
                "ListUnitsByPatterns",
                "asas",
                "0",
                "1",
                "goat2-agent-*.scope"
            ]
        );
    }

    #[test]
    fn listed_units_and_their_hosts() {
        let json = r#"{"type":"a(ssssssouso)","data":[[["goat2-agent-77-80-0.scope","GOAT agent memory limit","loaded","active","running","","/o",0,"","/"],["other.scope","x","loaded","active","running","","/o",0,"","/"]]]}"#;
        assert_eq!(policy::listed_units(json), ["goat2-agent-77-80-0.scope"]);
        assert!(policy::listed_units("not json").is_empty());
        assert_eq!(policy::unit_host_pid("goat2-agent-77-80-0.scope"), Some(77));
        assert_eq!(policy::unit_host_pid("goat2-agent-x-80-0.scope"), None);
        assert_eq!(policy::unit_host_pid("run-r1.scope"), None);
    }

    #[test]
    fn process_tree() {
        // root 10: child 11 (its own session after setsid), grandchild 12, group member 13
        // (parent gone, reparented to 1), unrelated 20.
        let rows = [
            (10, 5, 10),
            (11, 10, 11),
            (12, 11, 11),
            (13, 1, 10),
            (20, 1, 20),
        ];
        assert_eq!(policy::descendants(10, &rows), [11, 12, 13]);
        assert!(policy::descendants(20, &rows).is_empty());
        assert_eq!(
            policy::stat_parent_group("42 (a) b) c) S 7 40 40 0"),
            Some((7, 40))
        );
        assert_eq!(policy::stat_parent_group("42 (sleep) S 1"), None);
        let stat = "42 (a b) S 1 42 42 0 -1 4194304 1 2 3 4 5 6 7 8 20 0 1 0 987654 10 20";
        assert_eq!(policy::stat_start_time(stat), Some(987654));
        assert_eq!(policy::stat_start_time("42 (a) S 1 2"), None);
        assert_eq!(policy::backoff(0).as_secs(), 30);
        assert_eq!(policy::backoff(1).as_secs(), 60);
        assert_eq!(policy::backoff(6).as_secs(), 1800);
        assert_eq!(policy::backoff(40).as_secs(), 1800);
        assert_eq!(
            policy::short_reason("\n  Call failed: Access denied\nmore"),
            "Call failed: Access denied"
        );
    }
}
