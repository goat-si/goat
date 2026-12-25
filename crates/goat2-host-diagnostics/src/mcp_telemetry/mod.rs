//! Per-server MCP telemetry (PERF-P0-09 slice 1, read-only).
//!
//! For each MCP server a session was given (the built-in `goat` server and every GOAT-configured
//! external server) it reports live sessions, processes (count, RSS, start), calls in total and per
//! thread, and the last call; for each live engine it reports the engine's other direct children by
//! fixed category. It observes only: nothing here starts, stops or shares a server.
//!
//! Inputs: the host publishes a session's servers once its engine registered
//! ([McpTelemetry::session_registered]), records each accepted completed tool item
//! ([McpTelemetry::record_tool_call]), and asks for a [McpTelemetrySnapshot] with the live engines
//! and one process-table read. Calls come from the host's own items. Processes are attributed by a
//! launch match: a direct child of the verified engine root, in the root's session, whose executable
//! (or an interpreter's script) and argument text both match the launch the host configured. A
//! process started with the same executable and arguments under the same engine cannot be told
//! apart from the server; two such children leave the server unattributed for that thread
//! (`ambiguous`). An opted-in server's direct child is the bridge's on-demand proxy; it is matched
//! by the launch after its `--` and counted with its subtree (reaper and server) for that server.
//!
//! Privacy: launches are kept as keyed digests only ([procs::LaunchDigest]); the snapshot carries
//! server names from settings, thread ids, pids, times, sizes, counts and fixed categories, never a
//! command line, argument, environment value or executable name.

pub mod procs;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat};
use serde::{Deserialize, Serialize};

use procs::LaunchDigest;
pub use procs::{
    ChildCategory, ExeKind, MAX_PROCESS_ROWS, MCP_PS_FORMAT, ProcessSample, ProcessTable,
    ProcessTableStatus, exe_kind_for_basename, parse_ps_samples, read_process_table,
    system_exe_kind,
};

/// The built-in GOAT server's name in telemetry.
pub const BUILTIN_SERVER: &str = "goat";
/// Names the built-in server goes by in tool names (Codex `goat` and `goat-direct`; Claude
/// normalizes `-` to `_`).
const BUILTIN_ALIASES: &[&str] = &["goat", "goat-direct", "goat_direct"];

/// Registered sessions kept (one per thread; the oldest registration goes first).
pub const MAX_SESSIONS: usize = 1024;
/// Servers tracked; new names past this are dropped and flagged.
pub const MAX_SERVERS: usize = 256;
/// Threads tracked per server; the one with the oldest last call goes first.
pub const MAX_THREADS_PER_SERVER: usize = 256;
/// External servers kept per session config.
pub const MAX_SERVERS_PER_SESSION: usize = 64;
/// Completed items remembered to count each once.
const MAX_SEEN_ITEMS: usize = 4096;
/// Rows listed per server, per thread entry and per engine (counts and RSS still cover all).
pub const MAX_LISTED: usize = 64;
/// A process-table read is reused this long, so concurrent diagnostics calls coalesce.
const TABLE_REUSE: Duration = Duration::from_secs(2);
/// `lstart` has one-second resolution: a root may appear to start up to this long after it
/// registered.
const ROOT_START_SLACK_MS: i64 = 1000;

/// A server launch as the host configured it for a session. Used only to build a
/// [McpSessionConfig]; `Debug` shows no command or argument.
pub enum McpLaunch {
    Stdio { command: String, args: Vec<String> },
    Http,
}

/// One external server given to a session.
pub struct McpServerLaunch {
    /// The configured name (settings).
    pub name: String,
    /// The name the provider knows it by (`<name>_goat`).
    pub provider_name: String,
    pub launch: McpLaunch,
}

impl fmt::Debug for McpServerLaunch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let transport = match self.launch {
            McpLaunch::Stdio { .. } => "stdio",
            McpLaunch::Http => "http",
        };
        f.debug_struct("McpServerLaunch")
            .field("name", &self.name)
            .field("provider_name", &self.provider_name)
            .field("transport", &transport)
            .finish()
    }
}

/// How a server reaches its sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransportKind {
    Builtin,
    Stdio,
    Http,
}

/// Tool calls this process counted, by [McpTransportKind]. Unlike a server's own count, these only rise.
static TOOL_CALLS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// [TOOL_CALLS] with the transports' names.
pub(crate) fn tool_calls_by_transport() -> [(&'static str, u64); 3] {
    [
        ("builtin", McpTransportKind::Builtin),
        ("stdio", McpTransportKind::Stdio),
        ("http", McpTransportKind::Http),
    ]
    .map(|(name, kind)| (name, TOOL_CALLS[kind as usize].load(Ordering::Relaxed)))
}

/// How a server's processes were found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAttribution {
    /// Served inside goat2-host over HTTP; ACP sessions add a bridge process found by executable.
    InHost,
    /// Matched by the configured launch (see the module docs for its limit).
    LaunchMatch,
    /// Remote: no local process.
    None,
}

#[derive(Clone)]
struct ConfiguredServer {
    name: String,
    provider_name: String,
    launch: Option<LaunchDigest>,
}

/// The servers one engine session was given, reduced to names and keyed digests.
#[derive(Clone)]
pub struct McpSessionConfig {
    driver: String,
    builtin: bool,
    servers: Vec<ConfiguredServer>,
    servers_truncated: bool,
}

impl fmt::Debug for McpSessionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.servers.iter().map(|s| s.name.as_str()).collect();
        f.debug_struct("McpSessionConfig")
            .field("driver", &self.driver)
            .field("builtin", &self.builtin)
            .field("servers", &names)
            .finish()
    }
}

/// A live engine session, read from the host's session table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveEngine {
    pub thread_id: String,
    pub pgen: u64,
    /// The engine's process group id (its root process when it is the group leader).
    pub pgid: Option<u32>,
}

struct Registered {
    pgen: u64,
    registered_at_ms: i64,
    seq: u64,
    config: McpSessionConfig,
}

#[derive(Clone, Copy)]
struct ThreadCalls {
    calls: u64,
    last_call_ms: i64,
}

struct ServerStats {
    name: String,
    transport: McpTransportKind,
    calls: u64,
    last_call_ms: Option<i64>,
    threads: HashMap<String, ThreadCalls>,
    threads_evicted: bool,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Registered>,
    seq: u64,
    servers: BTreeMap<String, ServerStats>,
    servers_truncated: bool,
    seen: VecDeque<(String, String)>,
    seen_set: HashSet<(String, String)>,
}

impl State {
    /// The stats row for a server key, created when there is room.
    fn server(
        &mut self,
        key: &str,
        name: &str,
        transport: McpTransportKind,
    ) -> Option<&mut ServerStats> {
        if !self.servers.contains_key(key) {
            if self.servers.len() >= MAX_SERVERS {
                self.servers_truncated = true;
                return None;
            }
            self.servers.insert(
                key.to_owned(),
                ServerStats {
                    name: name.to_owned(),
                    transport,
                    calls: 0,
                    last_call_ms: None,
                    threads: HashMap::new(),
                    threads_evicted: false,
                },
            );
        }
        let stats = self.servers.get_mut(key)?;
        stats.name = name.to_owned();
        stats.transport = transport;
        Some(stats)
    }

    /// Remembers a completed item; false when it was already counted.
    fn first_sight(&mut self, thread_id: &str, item_id: &str) -> bool {
        let key = (thread_id.to_owned(), item_id.to_owned());
        if !self.seen_set.insert(key.clone()) {
            return false;
        }
        self.seen.push_back(key);
        if self.seen.len() > MAX_SEEN_ITEMS
            && let Some(old) = self.seen.pop_front()
        {
            self.seen_set.remove(&old);
        }
        true
    }
}

/// The host's MCP telemetry. Cheap to share behind an `Arc`.
pub struct McpTelemetry {
    key: [u8; 32],
    state: Mutex<State>,
    table: Mutex<Option<(Instant, Arc<ProcessTable>)>>,
}

impl Default for McpTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for McpTelemetry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpTelemetry").finish_non_exhaustive()
    }
}

impl McpTelemetry {
    pub fn new() -> Self {
        let mut key = [0u8; 32];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        Self {
            key,
            state: Mutex::new(State::default()),
            table: Mutex::new(None),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Reduces a session's servers to a config (names and keyed digests only). `builtin`: the
    /// session was given GOAT's own MCP server.
    pub fn session_config(
        &self,
        driver: &str,
        builtin: bool,
        servers: &[McpServerLaunch],
    ) -> McpSessionConfig {
        let servers_truncated = servers.len() > MAX_SERVERS_PER_SESSION;
        let servers = servers
            .iter()
            .take(MAX_SERVERS_PER_SESSION)
            .map(|s| ConfiguredServer {
                name: s.name.clone(),
                provider_name: s.provider_name.clone(),
                launch: match &s.launch {
                    McpLaunch::Stdio { command, args } => {
                        Some(LaunchDigest::new(&self.key, command, args))
                    }
                    McpLaunch::Http => None,
                },
            })
            .collect();
        McpSessionConfig {
            driver: driver.to_owned(),
            builtin,
            servers,
            servers_truncated,
        }
    }

    /// Publishes a session's config once its engine is registered (a newer generation of the
    /// thread replaces the older one).
    pub fn session_registered(
        &self,
        thread_id: &str,
        pgen: u64,
        config: McpSessionConfig,
        registered_at_ms: i64,
    ) {
        let mut st = self.lock();
        if config.builtin {
            st.server(BUILTIN_SERVER, BUILTIN_SERVER, McpTransportKind::Builtin);
        }
        for s in &config.servers {
            let transport = if s.launch.is_some() {
                McpTransportKind::Stdio
            } else {
                McpTransportKind::Http
            };
            st.server(&s.provider_name, &s.name, transport);
        }
        st.seq += 1;
        let seq = st.seq;
        st.sessions.insert(
            thread_id.to_owned(),
            Registered {
                pgen,
                registered_at_ms,
                seq,
                config,
            },
        );
        if st.sessions.len() > MAX_SESSIONS
            && let Some(oldest) = st
                .sessions
                .iter()
                .min_by_key(|(_, r)| r.seq)
                .map(|(t, _)| t.clone())
        {
            st.sessions.remove(&oldest);
        }
    }

    /// Counts a completed tool item of `thread_id` for the server its name names, once per item.
    /// `pgen`: the generation of the session that produced it (None: no live session). Returns
    /// whether it was counted.
    pub fn record_tool_call(
        &self,
        thread_id: &str,
        pgen: Option<u64>,
        item_id: &str,
        tool_name: &str,
    ) -> bool {
        self.record_tool_call_at(thread_id, pgen, item_id, tool_name, now_ms())
    }

    /// [Self::record_tool_call] at a given time (milliseconds since the epoch).
    pub fn record_tool_call_at(
        &self,
        thread_id: &str,
        pgen: Option<u64>,
        item_id: &str,
        tool_name: &str,
        at_ms: i64,
    ) -> bool {
        let mut st = self.lock();
        // Candidates: the built-in names always, the thread's external servers when the item comes
        // from the generation that was given them.
        let mut candidates: Vec<(String, String, McpTransportKind, String)> = BUILTIN_ALIASES
            .iter()
            .map(|a| {
                (
                    (*a).to_owned(),
                    BUILTIN_SERVER.to_owned(),
                    McpTransportKind::Builtin,
                    BUILTIN_SERVER.to_owned(),
                )
            })
            .collect();
        if let Some(reg) = st.sessions.get(thread_id)
            && Some(reg.pgen) == pgen
        {
            for s in &reg.config.servers {
                let transport = if s.launch.is_some() {
                    McpTransportKind::Stdio
                } else {
                    McpTransportKind::Http
                };
                candidates.push((
                    s.provider_name.clone(),
                    s.provider_name.clone(),
                    transport,
                    s.name.clone(),
                ));
            }
        }
        candidates.sort_by_key(|c| std::cmp::Reverse(c.0.len()));
        let Some((_, key, transport, name)) = candidates
            .into_iter()
            .find(|(alias, ..)| names_server(tool_name, alias))
        else {
            return false;
        };
        if !st.first_sight(thread_id, item_id) {
            return false;
        }
        let Some(stats) = st.server(&key, &name, transport) else {
            return false;
        };
        stats.calls += 1;
        TOOL_CALLS[transport as usize].fetch_add(1, Ordering::Relaxed);
        stats.last_call_ms = Some(stats.last_call_ms.map_or(at_ms, |t| t.max(at_ms)));
        if !stats.threads.contains_key(thread_id)
            && stats.threads.len() >= MAX_THREADS_PER_SERVER
            && let Some(oldest) = stats
                .threads
                .iter()
                .min_by_key(|(_, c)| c.last_call_ms)
                .map(|(t, _)| t.clone())
        {
            stats.threads.remove(&oldest);
            stats.threads_evicted = true;
        }
        let entry = stats
            .threads
            .entry(thread_id.to_owned())
            .or_insert(ThreadCalls {
                calls: 0,
                last_call_ms: at_ms,
            });
        entry.calls += 1;
        entry.last_call_ms = entry.last_call_ms.max(at_ms);
        true
    }

    /// One process-table read, reused for [TABLE_REUSE] and taken by one caller at a time, so
    /// concurrent diagnostics calls run one `ps`. Blocking: call it off the async runtime.
    pub fn process_table(&self) -> Arc<ProcessTable> {
        self.process_table_with(read_process_table)
    }

    /// [Self::process_table] with a caller-supplied reader.
    pub fn process_table_with(&self, read: impl FnOnce() -> ProcessTable) -> Arc<ProcessTable> {
        let mut cached = self.table.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, table)) = cached.as_ref()
            && at.elapsed() < TABLE_REUSE
        {
            return table.clone();
        }
        let table = Arc::new(read());
        *cached = Some((Instant::now(), table.clone()));
        table
    }

    /// The telemetry for the engines in `live` (copied from the host's session table, its lock
    /// released) and one process-table read. Configs of threads not in `live` at their
    /// generation are dropped; call counts stay.
    pub fn snapshot(
        &self,
        live: &[LiveEngine],
        table: &ProcessTable,
        exe_kind: &dyn Fn(u32) -> ExeKind,
        now_ms: i64,
    ) -> McpTelemetrySnapshot {
        let mut st = self.lock();
        let live_by_thread: HashMap<&str, &LiveEngine> =
            live.iter().map(|l| (l.thread_id.as_str(), l)).collect();
        st.sessions.retain(|thread, reg| {
            live_by_thread
                .get(thread.as_str())
                .is_some_and(|l| l.pgen == reg.pgen)
        });
        let tree = Tree::new(&table.rows);

        let mut live_sessions: HashMap<String, u32> = HashMap::new();
        let mut thread_processes: HashMap<(String, String), ThreadProcesses> = HashMap::new();
        let mut engines = Vec::new();
        let mut threads: Vec<&String> = st.sessions.keys().collect();
        threads.sort();
        for thread in threads {
            let reg = &st.sessions[thread];
            let live = live_by_thread[thread.as_str()];
            if reg.config.builtin {
                *live_sessions.entry(BUILTIN_SERVER.to_owned()).or_default() += 1;
            }
            for s in &reg.config.servers {
                *live_sessions.entry(s.provider_name.clone()).or_default() += 1;
            }
            engines.push(self.engine_children(
                thread,
                live,
                reg,
                &tree,
                exe_kind,
                &mut thread_processes,
            ));
        }

        let mut servers = Vec::new();
        for (key, stats) in &st.servers {
            let mut thread_ids: HashSet<&str> = stats.threads.keys().map(String::as_str).collect();
            for (srv, thread) in thread_processes.keys() {
                if srv == key {
                    thread_ids.insert(thread.as_str());
                }
            }
            for (thread, reg) in &st.sessions {
                let given = if key == BUILTIN_SERVER {
                    reg.config.builtin
                } else {
                    reg.config.servers.iter().any(|s| &s.provider_name == key)
                };
                if given {
                    thread_ids.insert(thread.as_str());
                }
            }
            let mut rows: Vec<McpThreadTelemetry> = thread_ids
                .into_iter()
                .map(|thread| {
                    let calls = stats.threads.get(thread);
                    let procs = thread_processes.get(&(key.clone(), thread.to_owned()));
                    McpThreadTelemetry {
                        thread_id: thread.to_owned(),
                        live: st.sessions.contains_key(thread),
                        calls: calls.map_or(0, |c| c.calls),
                        last_call_at: calls.map(|c| rfc3339(c.last_call_ms)),
                        processes: procs.map(|p| p.listed.clone()).unwrap_or_default(),
                        process_count: procs.map_or(0, |p| p.count),
                        rss_bytes: procs.map_or(0, |p| p.rss_bytes),
                        ambiguous: procs.is_some_and(|p| p.ambiguous),
                        sort_ms: calls.map_or(i64::MIN, |c| c.last_call_ms),
                    }
                })
                .collect();
            rows.sort_by(|a, b| {
                b.live
                    .cmp(&a.live)
                    .then(b.sort_ms.cmp(&a.sort_ms))
                    .then(a.thread_id.cmp(&b.thread_id))
            });
            let process_count = rows.iter().map(|r| r.process_count).sum();
            let rss_bytes = rows.iter().map(|r| r.rss_bytes).sum();
            let oldest = thread_processes
                .iter()
                .filter(|((srv, _), _)| srv == key)
                .filter_map(|(_, p)| p.oldest_ms)
                .min();
            let threads_truncated = rows.len() > MAX_LISTED;
            rows.truncate(MAX_LISTED);
            servers.push(McpServerTelemetry {
                name: stats.name.clone(),
                provider_name: key.clone(),
                transport: stats.transport,
                attribution: match stats.transport {
                    McpTransportKind::Builtin => McpAttribution::InHost,
                    McpTransportKind::Stdio => McpAttribution::LaunchMatch,
                    McpTransportKind::Http => McpAttribution::None,
                },
                live_sessions: live_sessions.get(key).copied().unwrap_or(0),
                process_count,
                rss_bytes,
                oldest_started_at: oldest.map(rfc3339),
                calls: stats.calls,
                last_call_at: stats.last_call_ms.map(rfc3339),
                threads: rows,
                threads_truncated,
                threads_evicted: stats.threads_evicted,
            });
        }

        McpTelemetrySnapshot {
            collected_at: rfc3339(now_ms),
            process_table: table.status,
            process_table_error: table.error.clone(),
            servers,
            servers_truncated: st.servers_truncated,
            engines,
        }
    }

    fn engine_children(
        &self,
        thread: &str,
        live: &LiveEngine,
        reg: &Registered,
        tree: &Tree<'_>,
        exe_kind: &dyn Fn(u32) -> ExeKind,
        out: &mut HashMap<(String, String), ThreadProcesses>,
    ) -> EngineChildren {
        let mut engine = EngineChildren {
            thread_id: thread.to_owned(),
            driver: reg.config.driver.clone(),
            root: RootStatus::Unknown,
            root_pid: None,
            unattributed: Vec::new(),
            unattributed_truncated: false,
            servers_truncated: reg.config.servers_truncated,
        };
        let Some(pgid) = live.pgid else {
            return engine;
        };
        let Some(root) = tree.row(pgid).filter(|r| {
            r.pgid == pgid && r.started_at_ms <= reg.registered_at_ms + ROOT_START_SLACK_MS
        }) else {
            engine.root = RootStatus::Unverified;
            return engine;
        };
        engine.root = RootStatus::Verified;
        engine.root_pid = Some(root.pid);

        // Which configured servers each direct child matches.
        let children = tree.children(root.pid);
        let mut kinds = HashMap::new();
        let mut matches: Vec<(&ProcessSample, Vec<&str>)> = Vec::new();
        for child in &children {
            let kind = exe_kind(child.pid);
            kinds.insert(child.pid, kind);
            let mut hit: Vec<&str> = Vec::new();
            if child.session == root.session {
                // An on-demand proxy is a bridge too, but runs an external server's launch.
                let lazy = kind
                    .acp_bridge
                    .then(|| procs::lazy_stdio_launches(child.command()))
                    .flatten();
                if kind.acp_bridge && lazy.is_none() && reg.config.builtin {
                    hit.push(BUILTIN_SERVER);
                }
                let direct = [child.command()];
                let launches: &[&str] = lazy.as_deref().unwrap_or(&direct);
                for s in &reg.config.servers {
                    if s.launch
                        .as_ref()
                        .is_some_and(|l| launches.iter().any(|text| l.matches(&self.key, text)))
                    {
                        hit.push(s.provider_name.as_str());
                    }
                }
            }
            matches.push((child, hit));
        }
        let mut per_server: HashMap<&str, Vec<&ProcessSample>> = HashMap::new();
        for (child, hit) in &matches {
            if let [only] = hit.as_slice() {
                per_server.entry(*only).or_default().push(*child);
            }
        }
        let mut attributed: HashSet<u32> = HashSet::new();
        for (server, procs) in per_server {
            let entry = out
                .entry((server.to_owned(), thread.to_owned()))
                .or_default();
            // The built-in bridge is identified by its executable, so each is its own process; a
            // launch match must be unique to count.
            if server != BUILTIN_SERVER && procs.len() > 1 {
                entry.ambiguous = true;
                continue;
            }
            for p in procs {
                attributed.insert(p.pid);
                let (count, rss) = tree.subtree(p.pid);
                entry.count += count;
                entry.rss_bytes += rss;
                entry.oldest_ms = Some(
                    entry
                        .oldest_ms
                        .map_or(p.started_at_ms, |t| t.min(p.started_at_ms)),
                );
                if entry.listed.len() < MAX_LISTED {
                    entry.listed.push(McpProcessTelemetry {
                        pid: p.pid,
                        started_at: rfc3339(p.started_at_ms),
                        process_count: count,
                        rss_bytes: rss,
                    });
                }
            }
        }
        for child in children {
            if attributed.contains(&child.pid) {
                continue;
            }
            if engine.unattributed.len() == MAX_LISTED {
                engine.unattributed_truncated = true;
                break;
            }
            let (count, rss) = tree.subtree(child.pid);
            engine.unattributed.push(UnattributedChild {
                category: kinds
                    .get(&child.pid)
                    .copied()
                    .unwrap_or(ExeKind::OTHER)
                    .category,
                pid: child.pid,
                started_at: rfc3339(child.started_at_ms),
                process_count: count,
                rss_bytes: rss,
            });
        }
        engine
    }
}

#[derive(Default)]
struct ThreadProcesses {
    count: u32,
    rss_bytes: u64,
    oldest_ms: Option<i64>,
    listed: Vec<McpProcessTelemetry>,
    ambiguous: bool,
}

/// The process table indexed by pid and by parent.
struct Tree<'a> {
    by_pid: HashMap<u32, &'a ProcessSample>,
    children: HashMap<u32, Vec<&'a ProcessSample>>,
}

impl<'a> Tree<'a> {
    fn new(rows: &'a [ProcessSample]) -> Self {
        let mut by_pid = HashMap::with_capacity(rows.len());
        let mut children: HashMap<u32, Vec<&ProcessSample>> = HashMap::new();
        for row in rows {
            by_pid.insert(row.pid, row);
            if row.ppid != row.pid {
                children.entry(row.ppid).or_default().push(row);
            }
        }
        for list in children.values_mut() {
            list.sort_by_key(|r| r.pid);
        }
        Self { by_pid, children }
    }

    fn row(&self, pid: u32) -> Option<&'a ProcessSample> {
        self.by_pid.get(&pid).copied()
    }

    fn children(&self, pid: u32) -> Vec<&'a ProcessSample> {
        self.children.get(&pid).cloned().unwrap_or_default()
    }

    /// Process count and summed RSS of `pid` and every descendant.
    fn subtree(&self, pid: u32) -> (u32, u64) {
        let mut seen = HashSet::new();
        let mut stack = vec![pid];
        let (mut count, mut rss) = (0u32, 0u64);
        while let Some(p) = stack.pop() {
            if !seen.insert(p) {
                continue;
            }
            if let Some(row) = self.by_pid.get(&p) {
                count += 1;
                rss = rss.saturating_add(row.rss_bytes);
            }
            if let Some(kids) = self.children.get(&p) {
                stack.extend(kids.iter().map(|k| k.pid));
            }
        }
        (count, rss)
    }
}

/// True when `tool_name` is a tool of the server the provider knows as `server`: Codex
/// `<server>.<tool>`, Claude `mcp__<server>__<tool>`, Gemini/Antigravity `mcp_<server>_<tool>`.
pub fn names_server(tool_name: &str, server: &str) -> bool {
    let rest_after = |prefix: &str| {
        tool_name
            .strip_prefix(prefix)
            .is_some_and(|tool| !tool.is_empty())
    };
    rest_after(&format!("{server}."))
        || rest_after(&format!("mcp__{server}__"))
        || rest_after(&format!("mcp_{server}_"))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn rfc3339(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(SecondsFormat::Millis, true))
        .unwrap_or_default()
}

/// Whether the engine root could be identified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootStatus {
    /// The session's process-group leader, started no later than the session registered.
    Verified,
    /// No such row, or it started later (a reused pid): nothing is attributed.
    Unverified,
    /// The driver reports no process group.
    Unknown,
}

/// The MCP section of the host diagnostics snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTelemetrySnapshot {
    pub collected_at: String,
    pub process_table: ProcessTableStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_table_error: Option<String>,
    pub servers: Vec<McpServerTelemetry>,
    pub servers_truncated: bool,
    pub engines: Vec<EngineChildren>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerTelemetry {
    pub name: String,
    pub provider_name: String,
    pub transport: McpTransportKind,
    pub attribution: McpAttribution,
    pub live_sessions: u32,
    pub process_count: u32,
    pub rss_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_started_at: Option<String>,
    pub calls: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_call_at: Option<String>,
    pub threads: Vec<McpThreadTelemetry>,
    pub threads_truncated: bool,
    /// Threads were dropped from the per-thread counts (their calls stay in `calls`).
    pub threads_evicted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpThreadTelemetry {
    pub thread_id: String,
    pub live: bool,
    pub calls: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_call_at: Option<String>,
    pub process_count: u32,
    pub rss_bytes: u64,
    pub processes: Vec<McpProcessTelemetry>,
    /// More than one child matched this server's launch: none was attributed.
    pub ambiguous: bool,
    #[serde(skip)]
    sort_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpProcessTelemetry {
    pub pid: u32,
    pub started_at: String,
    /// This process and its descendants.
    pub process_count: u32,
    pub rss_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineChildren {
    pub thread_id: String,
    pub driver: String,
    pub root: RootStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_pid: Option<u32>,
    /// Direct children of the engine not attributed to a configured server: servers from the
    /// provider's own config, helpers and running tool commands.
    pub unattributed: Vec<UnattributedChild>,
    pub unattributed_truncated: bool,
    /// The session had more external servers than telemetry keeps per session.
    pub servers_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnattributedChild {
    pub category: ChildCategory,
    pub pid: u32,
    pub started_at: String,
    pub process_count: u32,
    pub rss_bytes: u64,
}
