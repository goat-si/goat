//! Per-agent memory limits on Linux (PERF-P1-07).
//!
//! A runaway agent, or a build its tools start, can take the whole machine's memory and push the
//! host into OOM. On Linux, when the user's systemd manager owns a cgroup v2 tree with the memory
//! controller, an agent child that opts in ([MemoryLimit::Own]) is moved, right after it is spawned,
//! into a transient scope of its own (`goat2-agent-<host pid>-<pid>-<n>.scope`) with `MemoryMax` and
//! `MemoryHigh`. The kernel then OOM-kills inside that scope instead of anywhere on the host, and
//! `OOMPolicy=continue` keeps the scope's other processes running. A command that an agent session
//! runs through the host ([MemoryLimit::ToolOf], ACP client terminals) gets a scope of its own
//! (`goat2-tool-<host pid>-<pid>-<n>.scope`) with its own budget, so a runaway command is killed
//! without its agent or the session's other commands. That scope is bound to the agent's and stops
//! with it. The command also gets `oom_score_adj` 500, so the kernel picks it before the agent when
//! the whole machine runs out of memory. A process can also share the session's scope and budget
//! ([MemoryLimit::Join]).
//!
//! The child is spawned exactly as before; [place] returns at once and a background thread adopts
//! it (systemd `StartTransientUnit` with `PIDs`, sent with `busctl --user`), then attaches every process
//! the child started meanwhile (its descendants and its process group). Nothing runs between the
//! spawn and the agent's own exec and nothing on the start path waits for systemd, so pid, process
//! group, stdio, spawn errors, start time and stop handling stay what they were; a failure only
//! leaves that agent without a limit. Dropping the owning [Placement] (the child's
//! `ChildProcess`) stops the scope, which ends detached descendants too. Before a stop that only saves
//! memory, [keep_detached] gives those a scope of their own. When the host is its own user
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
//! 64M is refused (no agent starts in it). Each command's scope gets `GOAT2_TOOL_MEMORY_MAX` (unset: the
//! smaller of the agent maximum and `60%`; `off`: commands share their agent's scope) and
//! `GOAT2_TOOL_MEMORY_HIGH` (unset or `off`: none); `GOAT2_AGENT_MEMORY_MAX=off` turns both off. A value that is not a usable size leaves agents and
//! commands without a limit and the state [LimitState::Unavailable] with the reason, never "off". The
//! limits apply to each agent and each command on its own; they are a safety net against one runaway,
//! not a budget for all of them together, and not a security boundary (the scope is delegated to the
//! user's own manager). A systemd without `OOMPolicy` on scopes or `ManagedOOMPreference` gets the
//! scopes without them, memory limits included.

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
    /// A command of an agent session started by the host: its own scope with the tool limits, which
    /// stops with that session's scope.
    ToolOf(AgentScope),
}

/// The transient scope an agent, or a command of its session, was moved into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentScope {
    unit: String,
}

impl AgentScope {
    /// The systemd unit name (`goat2-agent-...scope`, `goat2-tool-...scope`).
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
    /// What an out-of-memory kill does to the rest of a scope: `continue` (nothing) or `kill` (the
    /// kernel ends them all). None when scopes are not made or this systemd has no such setting.
    pub oom_policy: Option<String>,
    /// The `MemoryMax` of each command's own scope, as configured. None: commands share their
    /// agent's scope, or there are no limits.
    pub tool_memory_max: Option<String>,
    /// The host's own service unit the scopes are bound to (they stop after it stops).
    pub bound_to: Option<String>,
    /// Why the state is not [LimitState::Available].
    pub reason: Option<String>,
    /// Children moved into (or joined to) a scope.
    pub confined: u64,
    /// Of those, commands that got a scope of their own.
    pub tool_scopes_confined: u64,
    /// Of those moved, children some of whose early processes stayed outside their scope.
    pub partial: u64,
    /// Children that asked for a limit and run without one.
    pub fell_back: u64,
    /// Why the last child ran without a limit, had processes left outside, or shares its agent's
    /// scope although commands get their own.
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

/// Before the idle agent `pid` is stopped to save memory (goat-si/goat#8154): what its commands left running on
/// their own (`nohup`, `setsid`, a daemon) moves out of the agent's scope into one of its own, with
/// the same limits, which goes with the host as the agent's own does. The end of the agent's scope does
/// not reach it from then on, as where there are no scopes. What descends from the agent stays and ends
/// with it. Returns the new scope, when there was something to move. An error, within ten seconds: some
/// of it is still in the agent's scope, so a stop would end it, or the agent ended meanwhile.
pub async fn keep_detached(pid: u32) -> Result<Option<AgentScope>, String> {
    let moved = tokio::task::spawn_blocking(move || imp::keep_detached(pid)).await;
    moved.unwrap_or_else(|error| Err(error.to_string()))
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
            oom_policy: None,
            tool_memory_max: None,
            bound_to: None,
            reason: Some("per-agent memory limits use Linux cgroup v2".to_owned()),
            confined: 0,
            tool_scopes_confined: 0,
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

    pub(super) fn keep_detached(_agent: u32) -> Result<Option<AgentScope>, String> {
        Ok(None)
    }
}

#[cfg(any(target_os = "linux", test))]
mod policy;

#[cfg(target_os = "linux")]
mod imp;

#[cfg(test)]
mod tests;
