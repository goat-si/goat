//! Host core: shared state, the write path (append + broadcast), and startup settlement.
//!
//! Every thread has an actor (`actor.rs`) that owns its mailbox and lane: one run at a time,
//! follow-up modes, engine process, timers. Shared state here is what crosses threads: the
//! store, the scheduler, MCP tokens, the per-thread runtime snapshot MCP callers read, child
//! waiters, live broadcast channels and bots.

pub mod actor;
pub mod commands;
pub mod mcp_ops;
pub mod sched;
pub mod settle;
mod side_chat;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long the host waits for all engine sessions together at shutdown before it kills the
/// process groups of those that did not stop (the desktop's and `goat2-host stop`'s waits cover it).
pub const ENGINE_SHUTDOWN_BUDGET: Duration = Duration::from_secs(3);

/// An engine start admitted before shutdown (see `Inner::starting`).
struct StartInFlight {
    /// The engine's process group once the factory produced it.
    group: Option<i32>,
    task: Option<tokio::task::AbortHandle>,
}

use goat2_contracts::limits::{
    CHILD_WAKE_COALESCE_MS, COLLECT_WINDOW_MS, ENGINE_GROUP_MEMORY_LIMIT_BYTES,
    ENGINE_IDLE_STOP_SECS, ENGINE_MEMORY_SAMPLE_SECS, ENGINE_MEMORY_WARN_PERCENT,
    MAX_CHILDREN_PER_BOT, MAX_CONCURRENT_RUNS, MAX_CONCURRENT_STARTS,
};
use goat2_contracts::{
    BotId, BotProfile, ChildResultStatus, ContentStreamKind, ItemId, LogEvent, NotifyKind,
    RequestId, RunId, ThreadCursor, ThreadId, ThreadKind, text::utf16_len,
};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::api::{CardUpdate, McpGrant, ReportOutcome, StreamingItem, ThreadLive};
use crate::engine::{EngineFactory, EngineSession};
use crate::stall::StallRecorder;
use crate::store::{Appended, StoreResult, ThreadStore};
use actor::Msg;
use sched::Scheduler;

/// Tunables; [HostOptions::new] uses the Part 1 values, tests shrink the timers.
#[derive(Debug, Clone)]
pub struct HostOptions {
    pub data_dir: PathBuf,
    pub host_generation: u64,
    pub ui_token: String,
    /// Working folder for bots and threads started without one.
    pub default_cwd: String,
    pub max_runs: usize,
    pub max_starts: usize,
    pub max_children: usize,
    pub idle_stop: Duration,
    pub collect_window: Duration,
    pub child_coalesce: Duration,
    pub memory_limit_bytes: u64,
    pub memory_sample: Duration,
    /// Longest `thread.wait` / `thread.start {mode: wait}` block.
    pub max_wait: Duration,
    /// How long a background subagent that reported its end keeps its origin turn and the
    /// engine's idle protection while its finished item is still on the way.
    pub subagent_item_grace: Duration,
    /// How long an agent's GOAT call waits for a starting run's TurnStarted before it is
    /// refused (engines that report TurnStarted). Calls racing just ahead of the event fit in
    /// it; a call from an older turn early in a long start guard does not.
    pub turn_started_hold: Duration,
}

impl HostOptions {
    pub fn new(
        data_dir: PathBuf,
        host_generation: u64,
        ui_token: String,
        default_cwd: String,
    ) -> Self {
        Self {
            data_dir,
            host_generation,
            ui_token,
            default_cwd,
            max_runs: MAX_CONCURRENT_RUNS,
            max_starts: MAX_CONCURRENT_STARTS,
            max_children: MAX_CHILDREN_PER_BOT,
            idle_stop: Duration::from_secs(ENGINE_IDLE_STOP_SECS),
            collect_window: Duration::from_millis(COLLECT_WINDOW_MS),
            child_coalesce: Duration::from_millis(CHILD_WAKE_COALESCE_MS),
            memory_limit_bytes: ENGINE_GROUP_MEMORY_LIMIT_BYTES,
            memory_sample: Duration::from_secs(ENGINE_MEMORY_SAMPLE_SECS),
            max_wait: Duration::from_secs(60),
            subagent_item_grace: Duration::from_secs(60),
            turn_started_hold: Duration::from_secs(2),
        }
    }
}

/// What MCP callers and other threads may read about a thread without asking its actor.
#[derive(Debug, Clone, Default)]
pub struct Runtime {
    pub kind: Option<ThreadKind>,
    pub parent: Option<ThreadId>,
    /// Bumped on every engine start or resume.
    pub process_generation: u64,
    pub session_alive: bool,
    pub active_run: Option<RunId>,
    /// Engine-native subagents of this session still working (they outlive their turn and keep
    /// the engine; stopping the host ends them too).
    pub live_subagents: usize,
    /// A run is active or inputs are queued.
    pub busy: bool,
    /// `thread.report_result` for the active run.
    pub report: Option<(ReportOutcome, String)>,
    /// `user.send` kinds already sent in the active run.
    pub notified: HashSet<NotifyKind>,
    /// Final answer text of the active run so far.
    pub last_answer: String,
    /// The active run's scheduler slot, parked while the run waits on a child.
    pub run_slot: Option<Arc<sched::RunSlot>>,
    /// A write to the thread's log failed: no further write or run until the host restarts.
    pub fenced: bool,
    /// A start in flight on an engine that reports TurnStarted: its run is published for the
    /// agent's GOAT calls only once the engine says the turn GOAT started is running.
    pub start_gate: Option<StartGate>,
}

/// The binding of a starting run to the agent's GOAT calls, for engines whose
/// EngineSession::reports_turn_started is true (E-RACE, owner waiver 2026-11-29). Until the
/// engine's TurnStarted names this run, a call is held (bounded) instead of being counted for
/// it: during Codex's start guard an older turn GOAT stopped can still call GOAT with the same
/// engine-process token.
#[derive(Debug, Clone)]
pub struct StartGate {
    pub run_id: RunId,
    pub process_generation: u64,
    pub slot: Arc<sched::RunSlot>,
    pub state: Arc<tokio::sync::watch::Sender<GateState>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateState {
    /// The start is in flight and the engine has not said the turn runs.
    Waiting,
    /// TurnStarted named this run: it is the active run.
    Bound,
    /// The start ended without the turn running (declined, refused, unknown, finished first).
    Refused,
}

impl StartGate {
    pub fn current(&self) -> GateState {
        *self.state.borrow()
    }
}

/// Waiting becomes Refused; a bound gate stays bound. True when it changed.
fn refuse(state: &mut GateState) -> bool {
    if *state == GateState::Waiting {
        *state = GateState::Refused;
        true
    } else {
        false
    }
}

/// The link an engine asked the person to open to sign in (`EngineEvent::AuthRequired.url`), kept
/// for as long as its `signin` request is open. Memory only: such links often carry one-time
/// codes in their query, so they never go into the thread log, whose `request.opened` keeps a
/// bounded summary without them. The providers module hands the link to the UI as
/// `ServerProviderAuth.action` (`goat2_contracts::AcpRegistryUrlAuthAction`).
#[derive(Clone, PartialEq, Eq)]
pub struct SigninLink {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub url: String,
    pub message: String,
}

impl std::fmt::Debug for SigninLink {
    // The URL stays out of logs and panic messages.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigninLink")
            .field("thread_id", &self.thread_id)
            .field("request_id", &self.request_id)
            .field("url", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// Last sequence number given out, and each open link with the number it was set with.
type SigninLinks = (u64, HashMap<RequestId, (u64, SigninLink)>);

/// A finished child run, as delivered to waiters and the parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildOutcome {
    pub child_thread_id: ThreadId,
    pub child_run_id: Option<RunId>,
    pub status: ChildResultStatus,
    pub summary: String,
    pub cursor: ThreadCursor,
}

/// A parent run blocked on a child (`thread.start {mode: wait}` or `thread.wait`).
pub struct Waiter {
    pub parent_run: RunId,
    pub tx: oneshot::Sender<ChildOutcome>,
}

/// A running engine process: (process generation, session).
pub type LiveSession = (u64, Arc<dyn EngineSession>);

struct LiveThread {
    tx: broadcast::Sender<ThreadLive>,
    streaming: Vec<(ItemId, ContentStreamKind, String)>,
}

pub(crate) struct Inner {
    pub opts: HostOptions,
    pub store: Arc<dyn ThreadStore>,
    pub sched: Arc<Scheduler>,
    pub stall: StallRecorder,
    pub mcp_url: OnceLock<String>,
    pub cards_tx: broadcast::Sender<CardUpdate>,
    live: Mutex<HashMap<ThreadId, LiveThread>>,
    actors: Mutex<HashMap<ThreadId, mpsc::UnboundedSender<Msg>>>,
    pub runtime: Mutex<HashMap<ThreadId, Runtime>>,
    pub tokens: Mutex<HashMap<String, McpGrant>>,
    pub waiters: Mutex<HashMap<ThreadId, Vec<Waiter>>>,
    /// Children started with `mode: wait` by a run, kept until the run ends: Stop or interrupt
    /// of that run stops them even after the wait call timed out (v1 task mode).
    pub wait_mode: Mutex<HashMap<RunId, HashSet<ThreadId>>>,
    /// Child slots reserved by in-flight starts, per parent (atomic cap check).
    pub child_reservations: Mutex<HashMap<ThreadId, usize>>,
    /// Per-thread run fence: a run ends and MCP writes for that run commit under this lock, so
    /// a write either lands inside its run or is refused.
    fences: Mutex<HashMap<ThreadId, Arc<tokio::sync::Mutex<()>>>>,
    pub sessions: Mutex<HashMap<ThreadId, LiveSession>>,
    /// Set (under the `sessions` lock) when the host shuts down: an engine that finishes starting
    /// after that is shut down instead of registered.
    pub shutting_down: std::sync::atomic::AtomicBool,
    /// Engine starts admitted before shutdown that are not registered or discarded yet (also
    /// those still waiting for a start slot), by start id. Changed under the `sessions` lock
    /// together with `shutting_down`: shutdown waits for them within its budget and kills the
    /// process group of any that did not end.
    starting: Mutex<HashMap<u64, StartInFlight>>,
    start_seq: std::sync::atomic::AtomicU64,
    starts_settled: tokio::sync::Notify,
    pub bots: Mutex<Vec<BotProfile>>,
    pub dedupe: Mutex<HashMap<String, commands::DedupeEntry>>,
    /// Commands that run without the command lock and have not answered yet, by
    /// clientRequestId: a repeat waits for the running one's reply.
    pub(crate) in_flight: Mutex<HashMap<String, commands::InFlight>>,
    pub command_lock: tokio::sync::Mutex<()>,
    pub memory_warned: Mutex<HashSet<(ThreadId, u64)>>,
    /// Terminals in herdr-core (lane P3-T); connects on first use.
    pub terminals: Arc<crate::terminal::TerminalService>,
    /// Sign-in links of open `signin` requests, by request. Memory only (see [SigninLink]).
    /// With the order each link was set in (a refreshed link counts as new).
    signin_links: Mutex<SigninLinks>,
    /// Provider instances, probes and the `providers` list (docs/part2/provider-wire.md).
    pub providers: crate::providers::Providers,
    /// ACP registry agents: catalog, URL sign-ins waiting for consent, per-agent factories.
    pub acp_registry: OnceLock<crate::engine::acp::RegistrySource>,
    engine_groups_hook: Mutex<EngineGroupsNotifier>,
    /// Actor and background tasks, aborted on shutdown so the host (and the store lock) drops.
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

/// Called with (snapshot seq, live engine process groups). The seq is assigned under the same
/// lock the groups are read under, so a higher seq is always a later snapshot.
type EngineGroupsHook = Box<dyn Fn(u64, Vec<i32>) + Send + Sync>;

struct EngineGroupsNotifier {
    hook: Option<EngineGroupsHook>,
    seq: u64,
}

/// The host. Cheap to clone.
#[derive(Clone)]
pub struct Host {
    pub(crate) inner: Arc<Inner>,
}

/// The providers' secrets file as the ACP registry's sign-in values store.
struct SignInValues(std::sync::Weak<Inner>);

impl SignInValues {
    fn host(&self) -> Result<Host, String> {
        let inner = self
            .0
            .upgrade()
            .ok_or_else(|| "GOAT 2 is stopping.".to_owned())?;
        Ok(Host { inner })
    }
}

impl crate::engine::acp::SignInEnvironment for SignInValues {
    fn store(
        &self,
        instance_id: &str,
        values: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        let host = self.host()?;
        host.inner
            .providers
            .store_sign_in_environment(&host, instance_id, values)
    }
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String> {
        let host = self.host()?;
        host.inner
            .providers
            .forget_sign_in_environment(&host, instance_id)
    }
}

impl Host {
    /// Build the host with one engine factory, registered as the `codex` driver (tests, and the
    /// host until more drivers are built in). See [Host::open_with_factories].
    pub fn open(
        opts: HostOptions,
        store: Arc<dyn ThreadStore>,
        engine: Arc<dyn EngineFactory>,
        stall: StallRecorder,
    ) -> StoreResult<Self> {
        Self::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::from([("codex".to_owned(), engine)]),
            stall,
        )
    }

    /// Build the host and settle the previous generation's runs (PRD runtime.md "재시작").
    /// `factories`: driver kind (v1 `ProviderDriverKind` slug) -> its factory; a thread's
    /// engine starts through the factory of its provider instance's driver.
    /// Call [Host::set_mcp_url] before any engine starts, then [Host::start_background].
    pub fn open_with_factories(
        opts: HostOptions,
        store: Arc<dyn ThreadStore>,
        factories: std::collections::BTreeMap<String, Arc<dyn EngineFactory>>,
        stall: StallRecorder,
    ) -> StoreResult<Self> {
        let (cards_tx, _) = broadcast::channel(1024);
        let providers = crate::providers::Providers::open(&opts.data_dir, factories);
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            crate::terminal::TerminalConfig::from_env(opts.data_dir.clone()),
        ));
        let host = Self {
            inner: Arc::new(Inner {
                sched: Scheduler::new(opts.max_runs, opts.max_starts),
                opts,
                store,
                stall,
                mcp_url: OnceLock::new(),
                cards_tx,
                live: Mutex::new(HashMap::new()),
                actors: Mutex::new(HashMap::new()),
                runtime: Mutex::new(HashMap::new()),
                tokens: Mutex::new(HashMap::new()),
                waiters: Mutex::new(HashMap::new()),
                wait_mode: Mutex::new(HashMap::new()),
                child_reservations: Mutex::new(HashMap::new()),
                fences: Mutex::new(HashMap::new()),
                sessions: Mutex::new(HashMap::new()),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                starting: Mutex::new(HashMap::new()),
                start_seq: std::sync::atomic::AtomicU64::new(0),
                starts_settled: tokio::sync::Notify::new(),
                bots: Mutex::new(Vec::new()),
                dedupe: Mutex::new(HashMap::new()),
                in_flight: Mutex::new(HashMap::new()),
                command_lock: tokio::sync::Mutex::new(()),
                memory_warned: Mutex::new(HashSet::new()),
                terminals,
                signin_links: Mutex::new((0, HashMap::new())),
                providers,
                acp_registry: OnceLock::new(),
                engine_groups_hook: Mutex::new(EngineGroupsNotifier { hook: None, seq: 0 }),
                tasks: Mutex::new(Vec::new()),
            }),
        };
        Ok(host)
    }

    /// Called with the live engine process groups whenever they change (`host.json`).
    pub fn on_engine_groups(&self, hook: impl Fn(u64, Vec<i32>) + Send + Sync + 'static) {
        self.inner.engine_groups_hook.lock().expect("hook").hook = Some(Box::new(hook));
    }

    pub(crate) fn engine_groups_changed(&self) {
        // Capture and number the snapshot under one lock (hook lock, then sessions lock).
        let mut notifier = self.inner.engine_groups_hook.lock().expect("hook");
        let groups: Vec<i32> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .values()
            .filter_map(|(_, s)| s.process_group_id())
            .collect();
        notifier.seq += 1;
        let seq = notifier.seq;
        if let Some(hook) = notifier.hook.as_ref() {
            hook(seq, groups);
        }
    }

    pub fn set_mcp_url(&self, url: String) {
        let _ = self.inner.mcp_url.set(url);
    }

    /// Serve ACP registry agents from `registry`: the registry commands, `acpRegistry`
    /// instances, and their sign-ins on the providers list (republished when one changes). Set
    /// once, before [Host::start].
    pub fn set_acp_registry(&self, registry: crate::engine::acp::RegistrySource) {
        if self.inner.acp_registry.set(registry.clone()).is_err() {
            return;
        }
        self.inner
            .providers
            .set_registry(Arc::new(registry.clone()));
        // An env_var sign-in keeps its values as the instance's environment variables; a
        // sign-out removes them.
        registry.set_environment_store(Arc::new(SignInValues(Arc::downgrade(&self.inner))));
        let host = Arc::downgrade(&self.inner);
        // A probe that waited for consent ended: show its result.
        let finished = registry.probe_changes();
        let refreshing = host.clone();
        let task = tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut finished = std::pin::pin!(finished);
            while let Some(id) = finished.next().await {
                let Some(inner) = refreshing.upgrade() else {
                    return;
                };
                let host = Host { inner };
                let _ = host.inner.providers.refresh(&host, Some(&id)).await;
            }
        });
        self.track(&task);
        let task = tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut changes = std::pin::pin!(registry.url_auth_changes());
            while changes.next().await.is_some() {
                let Some(inner) = host.upgrade() else { return };
                let host = Host { inner };
                host.inner.providers.publish(&host);
            }
        });
        self.track(&task);
    }

    pub fn store(&self) -> &Arc<dyn ThreadStore> {
        &self.inner.store
    }

    /// Threads with a run active or inputs queued: the work that stops when this host stops.
    pub fn busy_threads(&self) -> usize {
        self.inner
            .runtime
            .lock()
            .expect("runtime")
            .values()
            .filter(|rt| rt.busy || rt.active_run.is_some() || rt.live_subagents > 0)
            .count()
    }

    pub fn options(&self) -> &HostOptions {
        &self.inner.opts
    }

    /// Settle runs, wake parents, load bots (creating GOAT on first start), resume queues, start
    /// the memory sampler. Must run inside a tokio runtime.
    /// `settled`: threads whose runs the store settled when it opened (`StartupReport.settled`).
    pub async fn start(&self, settled: &[ThreadId]) -> StoreResult<()> {
        let started = Instant::now();
        settle::settle_and_resume(self, settled).await?;
        self.spawn_flusher();
        commands::load_bots(self)?;
        commands::rebuild_dedupe(self).await;
        self.spawn_memory_sampler();
        // Providers are probed on demand (first subscription or an explicit refresh), never at
        // startup: a probe runs the provider's CLI, which a host that nobody shows providers to
        // (tests, parity replays) must not do.
        self.inner.stall.note(
            "startup",
            serde_json::json!({ "ms": started.elapsed().as_millis() as u64, "threads": self.inner.store.cards().len() }),
        );
        Ok(())
    }

    /// Admits an engine start, or None once shutdown began (nothing new starts after that).
    pub(crate) fn admit_start(&self) -> Option<u64> {
        let _sessions = self.inner.sessions.lock().expect("sessions");
        if self.is_shutting_down() {
            return None;
        }
        let id = self
            .inner
            .start_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.starting.lock().expect("starting").insert(
            id,
            StartInFlight {
                group: None,
                task: None,
            },
        );
        Some(id)
    }

    /// The task running an admitted start (aborted if it outlives the shutdown budget).
    pub(crate) fn start_task(&self, id: u64, task: tokio::task::AbortHandle) {
        if let Some(start) = self.inner.starting.lock().expect("starting").get_mut(&id) {
            start.task = Some(task);
        }
    }

    /// An admitted start produced an engine in this process group. True when the host is
    /// shutting down: the caller shuts the engine down instead of handing it on.
    pub(crate) fn start_produced(&self, id: u64, group: Option<i32>) -> bool {
        let _sessions = self.inner.sessions.lock().expect("sessions");
        if let Some(start) = self.inner.starting.lock().expect("starting").get_mut(&id) {
            start.group = group;
        }
        self.is_shutting_down()
    }

    /// Registers a started engine and settles its start, unless shutdown began (false: the caller
    /// shuts it down, then settles the start).
    pub(crate) fn register_session(
        &self,
        thread: &ThreadId,
        start: u64,
        pgen: u64,
        session: Arc<dyn EngineSession>,
    ) -> bool {
        let mut sessions = self.inner.sessions.lock().expect("sessions");
        if self.is_shutting_down() {
            return false;
        }
        sessions.insert(thread.clone(), (pgen, session));
        self.settle_start(start);
        true
    }

    /// An admitted start ended (registered, failed, or its engine was shut down).
    pub(crate) fn settle_start(&self, id: u64) {
        if self
            .inner
            .starting
            .lock()
            .expect("starting")
            .remove(&id)
            .is_some()
        {
            self.inner.starts_settled.notify_waiters();
        }
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.inner
            .shutting_down
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Stop every engine process (app quit).
    pub async fn shutdown(&self) {
        let sessions: Vec<_> = {
            let mut sessions = self.inner.sessions.lock().expect("sessions");
            self.inner
                .shutting_down
                .store(true, std::sync::atomic::Ordering::SeqCst);
            sessions.drain().collect()
        };
        // All engines at once, within one budget; a group whose shutdown did not finish in time is
        // killed (only those: a group that ended cleanly is never signalled again).
        let mut set = tokio::task::JoinSet::new();
        let mut pending: HashMap<tokio::task::Id, Option<i32>> = HashMap::new();
        for (_, (_, session)) in sessions {
            let group = session.process_group_id();
            let task = set.spawn(async move { session.shutdown().await });
            pending.insert(task.id(), group);
        }
        let deadline = tokio::time::Instant::now() + ENGINE_SHUTDOWN_BUDGET;
        while !pending.is_empty() {
            match tokio::time::timeout_at(deadline, set.join_next_with_id()).await {
                Ok(Some(Ok((id, ())))) => {
                    pending.remove(&id);
                }
                Ok(Some(Err(err))) => {
                    pending.remove(&err.id());
                }
                Ok(None) | Err(_) => break,
            }
        }
        set.abort_all();
        // Starts admitted before the fence end within the same budget: each one shuts its engine
        // down itself once it sees the fence. Whatever is left is aborted, and its group killed.
        loop {
            let settled = self.inner.starts_settled.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            if self.inner.starting.lock().expect("starting").is_empty() {
                break;
            }
            if tokio::time::timeout_at(deadline, settled).await.is_err() {
                break;
            }
        }
        let stuck: Vec<StartInFlight> = self
            .inner
            .starting
            .lock()
            .expect("starting")
            .drain()
            .map(|(_, start)| start)
            .collect();
        let mut groups: Vec<i32> = pending.into_values().flatten().collect();
        for start in stuck {
            if let Some(task) = start.task {
                task.abort();
            }
            groups.extend(start.group);
        }
        for group in groups {
            tracing::warn!(
                group,
                "engine did not stop in time; killing its process group"
            );
            #[cfg(unix)]
            if group > 1 {
                // SAFETY: a negative pid signals that process group; errors are ignored.
                unsafe {
                    libc::kill(-group, libc::SIGKILL);
                }
            }
        }
        self.engine_groups_changed();
        for task in self.inner.tasks.lock().expect("tasks").drain(..) {
            task.abort();
        }
        self.inner.actors.lock().expect("actors").clear();
        let store = self.inner.store.clone();
        let _ = tokio::task::spawn_blocking(move || store.flush()).await;
    }

    pub(crate) fn fence_lock(&self, id: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        self.inner
            .fences
            .lock()
            .expect("fences")
            .entry(id.clone())
            .or_default()
            .clone()
    }

    pub(crate) fn track(&self, task: &tokio::task::JoinHandle<()>) {
        self.inner
            .tasks
            .lock()
            .expect("tasks")
            .push(task.abort_handle());
    }

    /// The actor mailbox for a thread, spawning the actor if needed. `None` if the thread is
    /// not in the store.
    pub(crate) fn actor(&self, id: &ThreadId) -> Option<mpsc::UnboundedSender<Msg>> {
        let mut actors = self.inner.actors.lock().expect("actors");
        if let Some(tx) = actors.get(id)
            && !tx.is_closed()
        {
            return Some(tx.clone());
        }
        let card = self.inner.store.card(id)?;
        let tx = actor::spawn(self.clone(), card);
        actors.insert(id.clone(), tx.clone());
        Some(tx)
    }

    pub(crate) fn send(&self, id: &ThreadId, msg: Msg) -> bool {
        self.actor(id).is_some_and(|tx| tx.send(msg).is_ok())
    }

    /// Subscribe to the providers list; the first subscription starts the initial probes.
    pub(crate) fn providers_subscribe(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        let rx = self.inner.providers.subscribe();
        if self.inner.providers.claim_initial_probe() {
            let host = self.clone();
            let probes = tokio::spawn(async move {
                let _ = host.inner.providers.refresh(&host, None).await;
            });
            self.track(&probes);
        }
        rx
    }

    /// Append and broadcast. Every log write goes through here.
    pub(crate) fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.append_with(id, events, false)
    }

    /// Append, flush to disk, then broadcast (the send boundary `run.started`).
    pub(crate) fn append_durable(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        self.append_with(id, events, true)
    }

    fn append_with(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
        durable: bool,
    ) -> StoreResult<Appended> {
        // Lane A syncs send-boundary batches (run.started) before append returns.
        let _ = durable;
        let appended = self.inner.store.append(id, events)?;
        self.publish(id, &appended);
        Ok(appended)
    }

    pub(crate) fn publish(&self, id: &ThreadId, appended: &Appended) {
        if let Some(live) = self.inner.live.lock().expect("live").get(id) {
            for line in &appended.lines {
                let _ = live.tx.send(ThreadLive::Line(Arc::new(line.clone())));
            }
        }
        let _ = self
            .inner
            .cards_tx
            .send(CardUpdate::Changed(Arc::new(appended.card.clone())));
    }

    /// Streaming text for an unfinished item (never stored).
    pub(crate) fn stream_text(
        &self,
        id: &ThreadId,
        item_id: &ItemId,
        kind: ContentStreamKind,
        text: &str,
    ) {
        let mut live = self.inner.live.lock().expect("live");
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        let (offset, stream_kind) = match entry.streaming.iter_mut().find(|(i, _, _)| i == item_id)
        {
            Some((_, first_kind, buf)) => {
                if *first_kind != kind {
                    tracing::debug!(
                        ?item_id,
                        ?first_kind,
                        ?kind,
                        "stream kind changed; retaining first kind"
                    );
                }
                let offset = utf16_len(buf);
                buf.push_str(text);
                (offset, *first_kind)
            }
            None => {
                entry
                    .streaming
                    .push((item_id.clone(), kind, text.to_owned()));
                (0, kind)
            }
        };
        let _ = entry.tx.send(ThreadLive::Text {
            item_id: item_id.clone(),
            offset,
            stream_kind,
            text: text.to_owned(),
        });
    }

    pub(crate) fn usage_update(
        &self,
        id: &ThreadId,
        usage: goat2_contracts::ThreadTokenUsageSnapshot,
    ) {
        let mut live = self.inner.live.lock().expect("live");
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        let _ = entry.tx.send(ThreadLive::Usage {
            usage: Box::new(usage),
            updated_at: crate::util::now_rfc3339(),
        });
    }

    pub(crate) fn stream_done(&self, id: &ThreadId, item_id: &ItemId) {
        let mut live = self.inner.live.lock().expect("live");
        if let Some(entry) = live.get_mut(id) {
            entry.streaming.retain(|(i, _, _)| i != item_id);
            let _ = entry.tx.send(ThreadLive::TextDone {
                item_id: item_id.clone(),
            });
        }
    }

    pub(crate) fn stream_clear(&self, id: &ThreadId) {
        let mut live = self.inner.live.lock().expect("live");
        if let Some(entry) = live.get_mut(id) {
            for (item_id, _, _) in std::mem::take(&mut entry.streaming) {
                let _ = entry.tx.send(ThreadLive::TextDone { item_id });
            }
        }
    }

    pub(crate) fn watch(
        &self,
        id: &ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        let mut live = self.inner.live.lock().expect("live");
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        let snapshot = entry
            .streaming
            .iter()
            .map(|(item_id, stream_kind, text)| StreamingItem {
                stream_kind: *stream_kind,
                item_id: item_id.clone(),
                text: text.clone(),
            })
            .collect();
        (entry.tx.subscribe(), snapshot)
    }

    pub(crate) fn runtime_update(&self, id: &ThreadId, f: impl FnOnce(&mut Runtime)) {
        let mut rt = self.inner.runtime.lock().expect("runtime");
        f(rt.entry(id.clone()).or_default());
    }

    pub(crate) fn runtime_of(&self, id: &ThreadId) -> Option<Runtime> {
        self.inner.runtime.lock().expect("runtime").get(id).cloned()
    }

    /// A starting run on an engine that reports TurnStarted: the session is live for this
    /// process generation, but the run is not the active run for GOAT calls yet.
    pub(crate) fn open_start_gate(
        &self,
        id: &ThreadId,
        run_id: &RunId,
        process_generation: u64,
        slot: Arc<sched::RunSlot>,
    ) {
        self.runtime_update(id, |rt| {
            if let Some(old) = rt.start_gate.take() {
                old.state.send_if_modified(refuse);
            }
            rt.busy = true;
            rt.session_alive = true;
            rt.process_generation = process_generation;
            rt.active_run = None;
            rt.run_slot = None;
            rt.start_gate = Some(StartGate {
                run_id: run_id.clone(),
                process_generation,
                slot,
                state: Arc::new(tokio::sync::watch::channel(GateState::Waiting).0),
            });
        });
    }

    /// The engine said the turn GOAT started for run_id runs: it becomes the active run. Only
    /// for the waiting gate of this run and process generation; a duplicate or a stray id
    /// changes nothing.
    pub(crate) fn bind_start_gate(&self, id: &ThreadId, process_generation: u64, run_id: &RunId) {
        self.runtime_update(id, |rt| {
            let Some(gate) = rt.start_gate.clone() else {
                return;
            };
            if gate.run_id != *run_id
                || gate.process_generation != process_generation
                || rt.process_generation != process_generation
                || gate.current() != GateState::Waiting
            {
                return;
            }
            if rt.active_run.as_ref() != Some(run_id) {
                rt.report = None;
                rt.notified.clear();
                rt.last_answer.clear();
            }
            rt.active_run = Some(run_id.clone());
            rt.run_slot = Some(gate.slot.clone());
            gate.state.send_replace(GateState::Bound);
        });
    }

    /// The start of run_id ended without the turn running: held calls are refused.
    pub(crate) fn refuse_start_gate(&self, id: &ThreadId, run_id: &RunId) {
        self.runtime_update(id, |rt| {
            if rt.start_gate.as_ref().is_some_and(|g| g.run_id == *run_id) {
                let gate = rt.start_gate.take().expect("checked");
                gate.state.send_if_modified(refuse);
            }
        });
    }

    /// For a GOAT call that found no active run: when a start is in flight for this process
    /// generation, wait (at most turn_started_hold) for its TurnStarted or its end.
    pub(crate) async fn await_start_gate(&self, id: &ThreadId, process_generation: u64) {
        let gate = self.runtime_of(id).and_then(|rt| rt.start_gate);
        let Some(gate) = gate.filter(|g| g.process_generation == process_generation) else {
            return;
        };
        let mut rx = gate.state.subscribe();
        let _ = tokio::time::timeout(
            self.inner.opts.turn_started_hold,
            rx.wait_for(|s| *s != GateState::Waiting),
        )
        .await;
    }

    /// Sign-in links of the open `signin` requests, oldest first (the order they were set in).
    pub fn signin_links(&self) -> Vec<SigninLink> {
        let links = self.inner.signin_links.lock().expect("signin links");
        let mut out: Vec<&(u64, SigninLink)> = links.1.values().collect();
        out.sort_by_key(|(seq, _)| *seq);
        out.into_iter().map(|(_, link)| link.clone()).collect()
    }

    pub(crate) fn set_signin_link(&self, link: SigninLink) {
        {
            let mut links = self.inner.signin_links.lock().expect("signin links");
            links.0 += 1;
            let seq = links.0;
            links.1.insert(link.request_id.clone(), (seq, link));
        }
        self.inner.providers.publish(self);
    }

    pub(crate) fn forget_signin_link(&self, request_id: &RequestId) {
        let removed = self
            .inner
            .signin_links
            .lock()
            .expect("signin links")
            .1
            .remove(request_id)
            .is_some();
        if removed {
            self.inner.providers.publish(self);
        }
    }

    /// Busy children of a parent (the per-bot child cap counts these).
    pub(crate) fn busy_children(&self, parent: &ThreadId) -> usize {
        self.inner
            .runtime
            .lock()
            .expect("runtime")
            .values()
            .filter(|rt| rt.parent.as_ref() == Some(parent) && rt.busy)
            .count()
    }

    /// Children the given parent run is blocked on (live waits) or started in wait mode.
    pub(crate) fn wait_mode_children(&self, parent_run: &RunId) -> Vec<ThreadId> {
        let mut children: HashSet<ThreadId> = self
            .inner
            .waiters
            .lock()
            .expect("waiters")
            .iter()
            .filter(|(_, ws)| {
                ws.iter()
                    .any(|w| &w.parent_run == parent_run && !w.tx.is_closed())
            })
            .map(|(child, _)| child.clone())
            .collect();
        if let Some(owned) = self
            .inner
            .wait_mode
            .lock()
            .expect("wait_mode")
            .get(parent_run)
        {
            children.extend(owned.iter().cloned());
        }
        children.into_iter().collect()
    }

    pub(crate) fn record_wait_mode(&self, parent_run: &RunId, child: &ThreadId) {
        self.inner
            .wait_mode
            .lock()
            .expect("wait_mode")
            .entry(parent_run.clone())
            .or_default()
            .insert(child.clone());
    }

    pub(crate) fn forget_wait_mode(&self, parent_run: &RunId) {
        self.inner
            .wait_mode
            .lock()
            .expect("wait_mode")
            .remove(parent_run);
    }

    /// Whether a wait call is blocked on this child now (diagnostics and tests).
    pub fn waiting_on(&self, child: &ThreadId) -> bool {
        self.has_live_waiter(child)
    }

    /// A wait call is still blocked on this child.
    pub(crate) fn has_live_waiter(&self, child: &ThreadId) -> bool {
        self.inner
            .waiters
            .lock()
            .expect("waiters")
            .get(child)
            .is_some_and(|ws| ws.iter().any(|w| !w.tx.is_closed()))
    }

    /// Drop waiters whose call already returned (timeout).
    pub(crate) fn prune_waiters(&self, child: &ThreadId) {
        let mut waiters = self.inner.waiters.lock().expect("waiters");
        if let Some(ws) = waiters.get_mut(child) {
            ws.retain(|w| !w.tx.is_closed());
            if ws.is_empty() {
                waiters.remove(child);
            }
        }
    }

    /// Reserve one child slot under the parent's cap, atomically with the busy count. The slot
    /// is released when the guard drops (after the child's first input made it busy).
    pub(crate) fn reserve_child(&self, parent: &ThreadId) -> Option<ChildReservation> {
        let mut reserved = self.inner.child_reservations.lock().expect("reservations");
        let pending = reserved.get(parent).copied().unwrap_or(0);
        if self.busy_children(parent) + pending >= self.inner.opts.max_children {
            return None;
        }
        *reserved.entry(parent.clone()).or_default() += 1;
        Some(ChildReservation {
            host: self.clone(),
            parent: parent.clone(),
        })
    }

    /// Release every waiter of a parent run without a result (Stop / interrupt).
    pub(crate) fn drop_waiters_of(&self, parent_run: &RunId) {
        for ws in self.inner.waiters.lock().expect("waiters").values_mut() {
            ws.retain(|w| &w.parent_run != parent_run);
        }
    }

    pub(crate) fn add_waiter(
        &self,
        child: &ThreadId,
        parent_run: RunId,
    ) -> oneshot::Receiver<ChildOutcome> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .waiters
            .lock()
            .expect("waiters")
            .entry(child.clone())
            .or_default()
            .push(Waiter { parent_run, tx });
        rx
    }

    /// Deliver a child outcome to its waiters. True if a wait received it.
    pub(crate) fn deliver_to_waiters(&self, outcome: &ChildOutcome) -> bool {
        let waiters = self
            .inner
            .waiters
            .lock()
            .expect("waiters")
            .remove(&outcome.child_thread_id)
            .unwrap_or_default();
        let mut delivered = false;
        for w in waiters {
            delivered |= w.tx.send(outcome.clone()).is_ok();
        }
        delivered
    }

    /// Issue a new MCP token for a thread's next engine process and revoke the old ones.
    pub(crate) fn issue_token(&self, id: &ThreadId, process_generation: u64) -> String {
        let token = crate::util::new_token();
        let mut tokens = self.inner.tokens.lock().expect("tokens");
        tokens.retain(|_, g| &g.thread_id != id);
        tokens.insert(
            token.clone(),
            McpGrant {
                thread_id: id.clone(),
                process_generation,
                host_generation: self.inner.opts.host_generation,
            },
        );
        token
    }

    pub(crate) fn revoke_tokens(&self, id: &ThreadId) {
        self.inner
            .tokens
            .lock()
            .expect("tokens")
            .retain(|_, g| &g.thread_id != id);
    }

    pub(crate) fn bot(&self, id: &BotId) -> Option<BotProfile> {
        self.inner
            .bots
            .lock()
            .expect("bots")
            .iter()
            .find(|b| &b.bot_id == id)
            .cloned()
    }

    /// Lane A batches in-run card writes until `flush`.
    fn spawn_flusher(&self) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(500));
            loop {
                tick.tick().await;
                let store = host.inner.store.clone();
                if let Ok(Err(err)) = tokio::task::spawn_blocking(move || store.flush()).await {
                    tracing::warn!(%err, "card flush failed");
                }
            }
        });
        self.track(&task);
    }

    fn spawn_memory_sampler(&self) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(host.inner.opts.memory_sample);
            tick.tick().await;
            loop {
                tick.tick().await;
                host.sample_memory();
            }
        });
        self.track(&task);
    }

    /// Sample every live engine group once (idle-stopped processes have no session).
    pub fn sample_memory(&self) {
        let limit = self.inner.opts.memory_limit_bytes;
        let sessions: Vec<_> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .iter()
            .map(|(id, (pgen, s))| (id.clone(), *pgen, s.clone()))
            .collect();
        for (id, pgen, session) in sessions {
            let Some(bytes) = session.group_rss_bytes() else {
                continue;
            };
            if bytes > limit {
                self.send(&id, Msg::MemoryLimit { pgen, bytes });
            } else if bytes * 100 >= limit * u64::from(ENGINE_MEMORY_WARN_PERCENT)
                && self
                    .inner
                    .memory_warned
                    .lock()
                    .expect("warned")
                    .insert((id.clone(), pgen))
            {
                self.inner.stall.note(
                    "memory_warning",
                    serde_json::json!({ "thread": id, "rssBytes": bytes, "limitBytes": limit }),
                );
            }
        }
    }
}

/// A reserved child slot; see [Host::reserve_child].
pub(crate) struct ChildReservation {
    host: Host,
    parent: ThreadId,
}

impl Drop for ChildReservation {
    fn drop(&mut self) {
        let mut reserved = self
            .host
            .inner
            .child_reservations
            .lock()
            .expect("reservations");
        if let Some(n) = reserved.get_mut(&self.parent) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                reserved.remove(&self.parent);
            }
        }
    }
}

fn new_live() -> LiveThread {
    LiveThread {
        tx: broadcast::channel(1024).0,
        streaming: Vec::new(),
    }
}
