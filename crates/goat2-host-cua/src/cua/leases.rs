//! Which thread uses an app now, and the host-wide pause when a person uses the screen.
//!
//! App leases port v1 apps/server/src/cua/ComputerUseAppLeases.ts @ 25cd07b7ba5 (ADR-0023 D17):
//! a thread's admitted mutating call on an app's window leases that app to the thread; another
//! thread's mutating call on it, or a desktop call that could reach it, is refused `app_busy`
//! (nothing sent) while the lease lasts; reads need no lease. Leases meet on the pid the call
//! acted on or on the app's key, and lapse APP_LEASE_IDLE_MS after the holder's last mutating
//! use; Stop, turn end and Stop all release them. Not ported yet: v1's per-call tickets (a call
//! of another control still out in the app holds it too, H2/H3 in
//! ComputerUseCallReservations.appTicket): the screen port's calls are serialized per thread by
//! the dispatcher, and the ticket bookkeeping lands with the port wiring.
//!
//! The pause follows GOAT 2's PRD (browser.md: "Paused, you used the screen · Resume"): a
//! person's keyboard or pointer event, told apart from the agents' own input by
//! [AgentInputLog], pauses every app input on this host until a person resumes. v1 at this
//! commit judged such events but did not pause admitted work (ComputerUseLeases.ts humanInput);
//! the difference is deliberate and written in docs/parity/computer-use-approvals.md.

use std::collections::{BTreeSet, HashMap, HashSet};

use goat2_contracts::ThreadId;
use serde_json::Value;

use super::input_log::{AgentInputLog, InputKind};
use super::manifest::app_key;

/// How long an app stays leased after its holder's last mutating call on it.
pub const APP_LEASE_IDLE_MS: i64 = 60_000;
/// Events dated further than this from the host's clock are not judged.
pub const REPORT_SKEW_MS: i64 = 60_000;
/// Canonical reason recorded when emergency stop halts host-wide computer use.
pub const EMERGENCY_STOP_ESC_REASON: &str = "Stopped computer use";

/// Tracks uninterrupted inactivity before reclaiming idle resources.
#[allow(dead_code)] // Wired into engine.rs in Wave 3B.
pub(crate) const DEFAULT_IDLE_RECLAIM_GRACE: std::time::Duration =
    std::time::Duration::from_secs(90);

#[allow(dead_code)] // Wired into engine.rs in Wave 3B.
pub(crate) struct IdleReclaimTracker {
    grace: std::time::Duration,
    idle_since: Option<std::time::Instant>,
}

impl Default for IdleReclaimTracker {
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_RECLAIM_GRACE)
    }
}

#[allow(dead_code)] // Wired into engine.rs in Wave 3B.
impl IdleReclaimTracker {
    pub(crate) fn new(grace: std::time::Duration) -> Self {
        Self {
            grace,
            idle_since: None,
        }
    }

    pub(crate) fn idle_since(&self) -> Option<std::time::Instant> {
        self.idle_since
    }

    pub(crate) fn reset(&mut self) {
        self.idle_since = None;
    }

    pub(crate) fn observe(
        &mut self,
        now: std::time::Instant,
        in_flight: usize,
        live_leases: usize,
    ) -> bool {
        if in_flight != 0 || live_leases != 0 {
            self.reset();
            return false;
        }
        let since = *self.idle_since.get_or_insert(now);
        now.saturating_duration_since(since) >= self.grace
    }
}

/// What a call needs free: nothing (reads), one app window (its process and window, and its
/// key when known), or every app (a desktop or foreground call may reach any of them).
/// [AppNeed::Invalid] is refused before anything is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppNeed {
    None,
    App {
        pid: u32,
        window_id: u64,
        app: Option<String>,
    },
    Every,
    Invalid,
}

/// v1 READS (ComputerUseCallReservations.ts @ 25cd07b7ba5).
const READS: &[&str] = &[
    "check_permissions",
    "health_report",
    "get_guide",
    "list_apps",
    "list_windows",
    "get_accessibility_tree",
    "get_window_state",
    "wait_for_window_settle",
    "get_screen_size",
    "get_cursor_position",
    "verify_state",
    "zoom",
    "get_session",
    "list_sessions",
    "get_agent_cursor_state",
    "get_config",
    "start_session",
    "end_session",
];
/// v1 WINDOW_MUTATIONS: inputs that can be scoped to one exact window.
const WINDOW_MUTATIONS: &[&str] = &[
    "click",
    "double_click",
    "right_click",
    "drag",
    "scroll",
    "type_text",
    "press_key",
    "hotkey",
    "set_value",
    "invoke_menu",
    "set_window_frame",
];
const BATCH_TOOLS: &[&str] = &["run_steps", "run_script"];

/// v1 foreground(): any `delivery_mode`/`dispatch` "foreground", or a `*foreground*` key set to
/// true, at any depth (16 levels; deeper counts as foreground).
fn foreground(value: &Value, depth: usize) -> bool {
    if depth > 16 {
        return true;
    }
    match value {
        Value::Array(items) => items.iter().any(|v| foreground(v, depth + 1)),
        Value::Object(map) => map.iter().any(|(key, child)| {
            ((key == "delivery_mode" || key == "dispatch")
                && child
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("foreground")))
                || (key.contains("foreground") && *child == Value::Bool(true))
                || foreground(child, depth + 1)
        }),
        _ => false,
    }
}

/// Checks that an optional target object inside a `run_steps` step stays strictly within
/// `app_scope` (`{ pid, window_id }`) and optional host-resolved `host_app`.
fn step_object_stays_within_scope(
    obj: &serde_json::Map<String, Value>,
    scope_pid: u32,
    scope_window_id: u64,
    host_app: Option<&str>,
) -> bool {
    if obj.contains_key("scope") {
        return false;
    }
    if let Some(pid_val) = obj.get("pid")
        && positive(Some(pid_val)) != Some(u64::from(scope_pid))
    {
        return false;
    }
    if let Some(wid_val) = obj.get("window_id").or_else(|| obj.get("windowId"))
        && positive(Some(wid_val)) != Some(scope_window_id)
    {
        return false;
    }
    for key in ["app", "bundle_id", "bundleId", "app_id", "appId"] {
        if let Some(val) = obj.get(key) {
            let matches_host = host_app.is_some_and(|h| {
                val.as_str()
                    .is_some_and(|s| !s.is_empty() && app_key(s) == app_key(h))
            });
            if !matches_host {
                return false;
            }
        }
    }
    if let Some(target) = obj.get("target") {
        let Some(target_obj) = target.as_object() else {
            return false;
        };
        if target_obj.get("kind").and_then(Value::as_str) != Some("window") {
            return false;
        }
        if positive(target_obj.get("pid")) != Some(u64::from(scope_pid)) {
            return false;
        }
        if positive(
            target_obj
                .get("window_id")
                .or_else(|| target_obj.get("windowId")),
        ) != Some(scope_window_id)
        {
            return false;
        }
        for key in ["app", "bundle_id", "bundleId", "app_id", "appId"] {
            if let Some(val) = target_obj.get(key) {
                let matches_host = host_app.is_some_and(|h| {
                    val.as_str()
                        .is_some_and(|s| !s.is_empty() && app_key(s) == app_key(h))
                });
                if !matches_host {
                    return false;
                }
            }
        }
    }
    true
}

/// True ONLY when `args["steps"]` is a non-empty array where every step invokes a tool in `READS`
/// or `WINDOW_MUTATIONS` (no nested `run_steps`/`run_script`, no foreground/pointer-move flags)
/// and has no target (`pid`/`window_id`/`target`/`scope`/app identifier) outside `app_scope`.
fn run_steps_within_app_scope(
    args: &Value,
    scope_pid: u32,
    scope_window_id: u64,
    host_app: Option<&str>,
) -> bool {
    let Some(steps) = args.get("steps").and_then(Value::as_array) else {
        return false;
    };
    if steps.is_empty() {
        return false;
    }
    steps.iter().all(|step| {
        let Some(step_obj) = step.as_object() else {
            return false;
        };
        let Some(tool) = step_obj
            .get("tool")
            .or_else(|| step_obj.get("op"))
            .or_else(|| step_obj.get("action"))
            .and_then(Value::as_str)
        else {
            return false;
        };
        if !READS.contains(&tool) && !WINDOW_MUTATIONS.contains(&tool) {
            return false;
        }
        if foreground(step, 0) || super::input_log::moves_pointer(step) {
            return false;
        }
        if !step_object_stays_within_scope(step_obj, scope_pid, scope_window_id, host_app) {
            return false;
        }
        for nested_key in ["args", "arguments"] {
            if let Some(nested) = step_obj.get(nested_key) {
                let Some(nested_obj) = nested.as_object() else {
                    return false;
                };
                if super::input_log::moves_pointer(nested)
                    || !step_object_stays_within_scope(
                        nested_obj,
                        scope_pid,
                        scope_window_id,
                        host_app,
                    )
                {
                    return false;
                }
            }
        }
        true
    })
}

/// v1 requiresForeground(): calls that take the desktop whatever window they name.
/// `"run_script"` always requires desktop scope; `"run_steps"` may stay scoped only when a valid
/// `app_scope` and strictly scoped steps are verified in [need_for].
fn requires_foreground(tool: &str, args: &Value) -> bool {
    if tool == "move_cursor" {
        return super::input_log::moves_pointer(args);
    }
    if tool == "run_script" {
        return true;
    }
    if tool == "run_steps" {
        return args.get("app_scope").is_none() || foreground(args, 0);
    }
    BATCH_TOOLS.contains(&tool)
        || tool == "bring_to_front"
        || tool == "launch_app"
        || foreground(args, 0)
}

fn positive(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64).filter(|v| *v > 0)
}

/// What a cua-driver call needs, from its tool and arguments: a port of v1 callResource
/// (ComputerUseCallReservations.ts:83-101). Reads need nothing; launch, bring-to-front,
/// foreground delivery, real pointer moves, `run_script`, and unscoped or cross-target batches
/// take the desktop; `run_steps` with a valid `app_scope` (`{ pid, window_id }`) and a non-empty
/// list of strictly in-scope `READS`/`WINDOW_MUTATIONS` steps leases only that app; a window
/// input needs its app only when it names an exact positive pid and window_id, otherwise it takes
/// the desktop; a malformed target or `app_scope` is invalid. `app` is the host-resolved app key
/// for the pid (never read from untrusted caller arguments).
pub fn need_for(tool: &str, args: &Value, app: Option<&str>) -> AppNeed {
    if tool == "run_script" {
        return AppNeed::Every;
    }
    let desktop = requires_foreground(tool, args);
    if tool == "run_steps" {
        let Some(scope) = args.get("app_scope") else {
            return AppNeed::Every;
        };
        let Some(scope_obj) = scope.as_object() else {
            return AppNeed::Invalid;
        };
        if scope_obj.contains_key("apps") {
            if scope_obj
                .keys()
                .any(|key| !matches!(key.as_str(), "apps" | "delivery"))
            {
                return AppNeed::Invalid;
            }
            let Some(apps) = scope_obj.get("apps").and_then(Value::as_array) else {
                return AppNeed::Invalid;
            };
            if apps.is_empty() || apps.len() > 32 {
                return AppNeed::Invalid;
            }
            let mut app_entries: Vec<&str> = Vec::with_capacity(apps.len());
            for entry in apps {
                let Some(text) = entry.as_str() else {
                    return AppNeed::Invalid;
                };
                if text.is_empty() || text.trim() != text {
                    return AppNeed::Invalid;
                }
                app_entries.push(text);
            }
            let delivery_foreground = match scope_obj.get("delivery") {
                None | Some(Value::Null) => false,
                Some(Value::String(mode)) if mode == "background" => false,
                Some(Value::String(mode)) if mode == "foreground" => true,
                Some(_) => return AppNeed::Invalid,
            };
            if args.get("pid").is_some() && positive(args.get("pid")).is_none() {
                return AppNeed::Invalid;
            }
            if args.get("window_id").is_some() && positive(args.get("window_id")).is_none() {
                return AppNeed::Invalid;
            }
            if desktop || delivery_foreground {
                return AppNeed::Every;
            }
            let all_match_host = app.is_some_and(|host_app| {
                let host_key = app_key(host_app);
                app_entries.iter().all(|entry| app_key(entry) == host_key)
            });
            if !all_match_host {
                return AppNeed::Every;
            }
            let Some(pid) = positive(args.get("pid")).and_then(|p| u32::try_from(p).ok()) else {
                return AppNeed::Every;
            };
            let Some(window_id) = positive(args.get("window_id")) else {
                return AppNeed::Every;
            };
            if !run_steps_within_app_scope(args, pid, window_id, app) {
                return AppNeed::Every;
            }
            return AppNeed::App {
                pid,
                window_id,
                app: app.map(str::to_owned),
            };
        }
        if scope_obj.get("pid").is_some() && positive(scope_obj.get("pid")).is_none() {
            return AppNeed::Invalid;
        }
        if scope_obj.get("window_id").is_some() && positive(scope_obj.get("window_id")).is_none() {
            return AppNeed::Invalid;
        }
        if desktop {
            return AppNeed::Every;
        }
        let Some(pid) = positive(scope_obj.get("pid")).and_then(|p| u32::try_from(p).ok()) else {
            return AppNeed::Every;
        };
        let Some(window_id) = positive(scope_obj.get("window_id")) else {
            return AppNeed::Every;
        };
        if !run_steps_within_app_scope(args, pid, window_id, app) {
            return AppNeed::Every;
        }
        return AppNeed::App {
            pid,
            window_id,
            app: app.map(str::to_owned),
        };
    }
    if !WINDOW_MUTATIONS.contains(&tool) {
        return if !desktop && READS.contains(&tool) {
            AppNeed::None
        } else {
            AppNeed::Every
        };
    }
    let target = args.get("target").filter(|t| t.is_object());
    if target.is_some() && (args.get("pid").is_some() || args.get("window_id").is_some()) {
        return AppNeed::Invalid;
    }
    let exact = target.unwrap_or(args);
    if exact.get("pid").is_some() && positive(exact.get("pid")).is_none() {
        return AppNeed::Invalid;
    }
    if exact.get("window_id").is_some() && positive(exact.get("window_id")).is_none() {
        return AppNeed::Invalid;
    }
    if desktop || target.is_some_and(|t| t.get("kind").and_then(Value::as_str) != Some("window")) {
        return AppNeed::Every;
    }
    match (
        positive(exact.get("pid")).and_then(|p| u32::try_from(p).ok()),
        positive(exact.get("window_id")),
    ) {
        (Some(pid), Some(window_id)) => AppNeed::App {
            pid,
            window_id,
            app: app.map(str::to_owned),
        },
        // macOS windowless `invoke_menu` (C2, goat-cu #356) omits `window_id` and targets the
        // app's `AXMenuBar` by `pid` without taking a desktop-wide foreground lease.
        (Some(pid), None) if tool == "invoke_menu" && exact.get("window_id").is_none() => {
            AppNeed::App {
                pid,
                window_id: 0,
                app: app.map(str::to_owned),
            }
        }
        _ => AppNeed::Every,
    }
}

/// Another thread's lease in a call's way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppBusy {
    pub holder: ThreadId,
    /// The app's key when known, else its pid.
    pub app: String,
}

/// Why an app call may not start; nothing was sent in any case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// `app_busy`: another thread uses the app.
    Busy(AppBusy),
    /// `screen_paused`: a person used the screen; a person resumes.
    Paused,
    /// `computer_use_emergency_stopped`: physical Esc or Stop all halted automation until explicit human resume.
    EmergencyStopped,
    /// `invalid_target`: the call's target is malformed.
    Invalid,
}

/// Active emergency-stop state held on the host until an explicit human resume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmergencyStopState {
    pub stopped_at: i64,
    pub reason: String,
}

#[derive(Debug, Clone)]
struct Lease {
    thread: ThreadId,
    pids: BTreeSet<u32>,
    app: Option<String>,
    used_at: i64,
}

impl Lease {
    fn live(&self, now: i64) -> bool {
        now - self.used_at < APP_LEASE_IDLE_MS
    }

    /// v1 meets(): the same process, or the same app by key.
    fn meets(&self, pid: u32, app: Option<&str>) -> bool {
        self.pids.contains(&pid)
            || matches!((self.app.as_deref(), app), (Some(a), Some(b)) if app_key(a) == app_key(b))
    }

    fn label(&self) -> String {
        self.app.clone().unwrap_or_else(|| {
            self.pids
                .iter()
                .next()
                .map(|p| format!("pid {p}"))
                .unwrap_or_default()
        })
    }
}

/// The app leases of this host.
#[derive(Debug, Default)]
pub struct AppLeases {
    leases: Vec<Lease>,
}

impl AppLeases {
    /// Ok when `thread` may run a call needing `need` now.
    pub fn check(&self, thread: &ThreadId, need: &AppNeed, now: i64) -> Result<(), AppBusy> {
        let busy = |lease: &Lease| AppBusy {
            holder: lease.thread.clone(),
            app: lease.label(),
        };
        let others = self
            .leases
            .iter()
            .filter(|l| &l.thread != thread && l.live(now));
        match need {
            AppNeed::None => Ok(()),
            // Refused by admit() before it gets here; never leased.
            AppNeed::Invalid => Ok(()),
            AppNeed::App { pid, app, .. } => {
                match others.into_iter().find(|l| l.meets(*pid, app.as_deref())) {
                    Some(lease) => Err(busy(lease)),
                    None => Ok(()),
                }
            }
            AppNeed::Every => match others.into_iter().next() {
                Some(lease) => Err(busy(lease)),
                None => Ok(()),
            },
        }
    }

    /// Records an admitted mutating call: the app is `thread`'s until it idles out or is
    /// released. A desktop call leases nothing (it holds no one app).
    pub fn record_use(&mut self, thread: &ThreadId, need: &AppNeed, now: i64) {
        self.leases.retain(|l| l.live(now));
        let AppNeed::App { pid, app, .. } = need else {
            return;
        };
        match self
            .leases
            .iter_mut()
            .find(|l| &l.thread == thread && l.meets(*pid, app.as_deref()))
        {
            Some(lease) => {
                lease.pids.insert(*pid);
                if lease.app.is_none() {
                    lease.app = app.clone();
                }
                lease.used_at = lease.used_at.max(now);
            }
            None => self.leases.push(Lease {
                thread: thread.clone(),
                pids: BTreeSet::from([*pid]),
                app: app.clone(),
                used_at: now,
            }),
        }
    }

    /// Stop, turn end, thread deleted: the thread holds no app any more.
    pub fn release_thread(&mut self, thread: &ThreadId) {
        self.leases.retain(|l| &l.thread != thread);
    }

    /// A person revoked `app` for `thread`: release any lease `thread` holds on it so other
    /// threads are not blocked by `app_busy`.
    pub fn release_app(&mut self, thread: &ThreadId, app: &str) {
        let key = app_key(app);
        self.leases
            .retain(|l| &l.thread != thread || l.app.as_deref().is_none_or(|a| app_key(a) != key));
    }

    /// Stop all: every lease ends; returns the threads that held one.
    pub fn release_all(&mut self) -> Vec<ThreadId> {
        let mut holders: Vec<ThreadId> = self.leases.drain(..).map(|l| l.thread).collect();
        holders.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        holders.dedup();
        holders
    }

    /// Threads other than `asker` that hold a live lease, with the apps they hold.
    pub fn holders(&self, asker: &ThreadId, now: i64) -> Vec<AppBusy> {
        self.leases
            .iter()
            .filter(|l| &l.thread != asker && l.live(now))
            .map(|l| AppBusy {
                holder: l.thread.clone(),
                app: l.label(),
            })
            .collect()
    }

    /// v1 appHolders: each live lease another thread holds, with its app id when known and its
    /// processes, for marking discover's rows.
    pub fn app_holders(&self, asker: &ThreadId, now: i64) -> Vec<AppHolder> {
        self.leases
            .iter()
            .filter(|l| &l.thread != asker && l.live(now))
            .map(|l| AppHolder {
                holder: l.thread.clone(),
                app: l.app.clone(),
                pids: l.pids.iter().copied().collect(),
            })
            .collect()
    }

    /// Distinct threads holding at least one live lease at `now`.
    pub fn active_thread_count(&self, now: i64) -> usize {
        self.leases
            .iter()
            .filter(|l| l.live(now))
            .map(|l| l.thread.as_str())
            .collect::<HashSet<_>>()
            .len()
    }
}

/// v1 AppHolder: a thread's live lease as discover marks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppHolder {
    pub holder: ThreadId,
    pub app: Option<String>,
    pub pids: Vec<u32>,
}

/// How a batch of observed input events was judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HumanInput {
    /// A person's event. The host is not hard-paused; the engine yields the driven window.
    Paused,
    /// Every judged event was the agents' own.
    Agents,
    /// No event could be judged (too old, too far from now, or none).
    Refused,
}

/// The host-wide pause, fed by the agents' input calls and the observed input events.
///
/// The pause judges only with its own spans (the [AgentInputLog] forgets calls open longer than
/// OPEN_MS and then has no tail for them): a live owner's open call covers its kinds from
/// BEFORE_MS before it began until it ends, however long; a closed call covers BEFORE_MS before
/// it began to AFTER_MS after it ended, whatever happened to its owner, and is kept KEEP_MS past
/// that tail. All time arithmetic saturates, so no timestamp a report carries can overflow.
#[derive(Debug, Default)]
pub struct ScreenPause {
    log: AgentInputLog,
    live_owners: HashSet<String>,
    /// Open calls by (owner, call): start and kinds. A tuple key, so no owner or call name can
    /// be mistaken for another.
    open_calls: HashMap<(String, String), (i64, Vec<InputKind>)>,
    /// Recently closed calls: (start, end, kinds).
    closed_calls: Vec<(i64, i64, Vec<InputKind>)>,
    paused_at: Option<i64>,
    safety_generation: u64,
    /// When a person last resumed: events up to then never pause again.
    resumed_at: Option<i64>,
    /// Host-wide emergency stop (physical Esc / Stop all): requires explicit human resume and
    /// never auto-resumes on timer, new tool call, or next turn.
    emergency_stop: Option<EmergencyStopState>,
}

impl ScreenPause {
    fn prune_input_history(&mut self, now: i64) {
        use super::input_log::{AFTER_MS, KEEP_MS};
        self.log.prune(now);
        self.closed_calls
            .retain(|(_, end, _)| now.saturating_sub(end.saturating_add(AFTER_MS)) < KEEP_MS);
    }

    fn log_key(owner: &str, call: &str) -> String {
        // The log's own key; the pause never parses it.
        format!("{}:{owner}{call}", owner.len())
    }

    /// One of `owner`'s calls that can post `kinds` started. A repeated start for one key ends
    /// the earlier call there, as v1's log does: its span (and tail) stays.
    pub fn agent_input_started(&mut self, owner: &str, call: &str, at: i64, kinds: &[InputKind]) {
        self.prune_input_history(at);
        self.live_owners.insert(owner.to_owned());
        let key = (owner.to_owned(), call.to_owned());
        if let Some((start, earlier)) = self.open_calls.insert(key, (at, kinds.to_vec())) {
            self.closed_calls.push((start, at.max(start), earlier));
        }
        self.log.started(&Self::log_key(owner, call), at, kinds);
    }

    /// That call answered, was cancelled or cut off. An end dated before the open call's start
    /// belongs to an earlier call under the same key and is ignored.
    pub fn agent_input_ended(&mut self, owner: &str, call: &str, at: i64) {
        self.prune_input_history(at);
        let key = (owner.to_owned(), call.to_owned());
        match self.open_calls.get(&key) {
            Some((start, _)) if at >= *start => {
                let (start, kinds) = self.open_calls.remove(&key).expect("present");
                self.closed_calls.push((start, at, kinds));
                self.log.ended(&Self::log_key(owner, call), at);
            }
            _ => {}
        }
    }

    /// `owner` (a thread's control) ended at `now`: its open calls close there (a later control
    /// reusing the name cannot revive them) and only their tails still cover.
    pub fn owner_ended(&mut self, owner: &str, now: i64) {
        self.prune_input_history(now);
        self.live_owners.remove(owner);
        let ended: Vec<(String, String)> = self
            .open_calls
            .keys()
            .filter(|(o, _)| o == owner)
            .cloned()
            .collect();
        for key in ended {
            let (start, kinds) = self.open_calls.remove(&key).expect("listed");
            self.closed_calls.push((start, now.max(start), kinds));
            self.log.ended(&Self::log_key(&key.0, &key.1), now);
        }
    }

    /// Judges observed events in time order (v1 humanInput): an event later
    /// than `now`, more than REPORT_SKEW_MS old, not newer than KEEP_MS (v1 remembers), or not
    /// after the last resume is not judged. An event a covering span of its kind contains is the
    /// agents'; the first event none contains is a person's. That does not hard-pause the host
    /// (the engine yields the driven window). `kind` None = unknown kind (a person's).
    pub fn human_input(&mut self, now: i64, events: &[(i64, Option<InputKind>)]) -> HumanInput {
        let events: Vec<(i64, &[InputKind])> = events
            .iter()
            .map(|(at, kind)| (*at, kind.as_ref().map_or(&[][..], std::slice::from_ref)))
            .collect();
        self.human_input_of_kinds(now, &events)
    }

    /// [Self::human_input] for events whose kind is one of a set: a source that reports only the
    /// newest input of any kind (Linux X11 idle, Windows GetLastInputInfo) passes both, and a
    /// covering span of either kind makes the event the agents'. An empty set is a person's.
    pub fn human_input_of_kinds(&mut self, now: i64, events: &[(i64, &[InputKind])]) -> HumanInput {
        use super::input_log::{AFTER_MS, BEFORE_MS, KEEP_MS};
        self.prune_input_history(now);
        let mut sorted = events.to_vec();
        sorted.sort_by_key(|(at, _)| *at);
        let mut judged = false;
        for (at, event_kinds) in sorted {
            let age = now.saturating_sub(at);
            if at > now
                || age > REPORT_SKEW_MS
                || age >= KEEP_MS
                || self.resumed_at.is_some_and(|r| at <= r)
            {
                continue;
            }
            judged = true;
            let shares = |kinds: &[InputKind]| event_kinds.iter().any(|k| kinds.contains(k));
            let covered = self.open_calls.iter().any(|((owner, _), (start, kinds))| {
                self.live_owners.contains(owner)
                    && shares(kinds)
                    && start.saturating_sub(BEFORE_MS) <= at
            }) || self.closed_calls.iter().any(|(start, end, kinds)| {
                shares(kinds)
                    && start.saturating_sub(BEFORE_MS) <= at
                    && at <= end.saturating_add(AFTER_MS)
            });
            if covered {
                continue;
            }
            // Bumps the capture-restore generation so an in-flight screenshot does not redraw the
            // cursor over a person, without holding the host-wide pause.
            self.safety_generation = self.safety_generation.wrapping_add(1);
            return HumanInput::Paused;
        }
        if judged {
            HumanInput::Agents
        } else {
            HumanInput::Refused
        }
    }

    /// Explicit person hold: every non-read app call waits for Resume. Ordinary human input no
    /// longer sets it (it yields the driven window); tests use it to exercise the Resume path.
    #[cfg(test)]
    pub fn hold_for_person(&mut self, at: i64) {
        if self.paused_at.is_none() {
            self.safety_generation = self.safety_generation.wrapping_add(1);
        }
        self.paused_at.get_or_insert(at);
    }

    /// A person pressed Resume at `now`; input from before then cannot pause again.
    /// Does NOT lift an active emergency stop; use [ScreenPause::resume_from_emergency_stop].
    pub fn resume(&mut self, now: i64) {
        self.paused_at = None;
        self.resumed_at = Some(self.resumed_at.map_or(now, |r| r.max(now)));
    }

    /// Triggers host-wide emergency stop (physical Esc / Stop all), closing all open agent spans
    /// and refusing subsequent calls until an explicit human resume.
    pub fn emergency_stop(&mut self, now: i64, reason: impl Into<String>) {
        self.safety_generation = self.safety_generation.wrapping_add(1);
        let reason = reason.into();
        let reason = if reason.trim().is_empty() {
            EMERGENCY_STOP_ESC_REASON.to_owned()
        } else {
            reason
        };
        let ended: Vec<(String, String)> = self.open_calls.keys().cloned().collect();
        for key in ended {
            if let Some((start, kinds)) = self.open_calls.remove(&key) {
                self.closed_calls.push((start, now.max(start), kinds));
                self.log.ended(&Self::log_key(&key.0, &key.1), now);
            }
        }
        self.live_owners.clear();
        self.emergency_stop = Some(EmergencyStopState {
            stopped_at: now,
            reason,
        });
    }

    /// Explicitly resumes computer use after an emergency stop. Returns true when an active
    /// emergency stop was cleared.
    pub fn resume_from_emergency_stop(&mut self, now: i64) -> bool {
        let was_stopped = self.emergency_stop.take().is_some();
        if was_stopped {
            self.paused_at = None;
            self.resumed_at = Some(self.resumed_at.map_or(now, |r| r.max(now)));
        }
        was_stopped
    }

    pub fn safety_generation(&self) -> u64 {
        self.safety_generation
    }

    pub fn is_emergency_stopped(&self) -> bool {
        self.emergency_stop.is_some()
    }

    pub fn emergency_stop_state(&self) -> Option<&EmergencyStopState> {
        self.emergency_stop.as_ref()
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    /// When the pause began (the person's event, wall ms), while it holds.
    pub fn paused_at(&self) -> Option<i64> {
        self.paused_at
    }
}

/// The gate before any app input: emergency stop first, then human pause, then leases.
pub fn admit(
    pause: &ScreenPause,
    leases: &AppLeases,
    thread: &ThreadId,
    need: &AppNeed,
    now: i64,
) -> Result<(), Refusal> {
    if *need == AppNeed::Invalid {
        return Err(Refusal::Invalid);
    }
    if pause.is_emergency_stopped() {
        return Err(Refusal::EmergencyStopped);
    }
    if *need != AppNeed::None && pause.is_paused() {
        return Err(Refusal::Paused);
    }
    leases.check(thread, need, now).map_err(Refusal::Busy)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn idle_reclaim_requires_an_uninterrupted_grace_period() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut tracker = IdleReclaimTracker::new(Duration::from_secs(60));
        assert!(!tracker.observe(start, 0, 0));
        assert_eq!(tracker.idle_since(), Some(start));
        assert!(!tracker.observe(start + Duration::from_secs(59), 0, 0));
        assert!(tracker.observe(start + Duration::from_secs(60), 0, 0));
        assert!(!tracker.observe(start + Duration::from_secs(61), 1, 0));
        assert_eq!(tracker.idle_since(), None);
        assert!(!tracker.observe(start + Duration::from_secs(62), 0, 1));
        assert!(!tracker.observe(start + Duration::from_secs(63), 0, 0));
        tracker.reset();
        assert_eq!(tracker.idle_since(), None);
        assert!(!tracker.observe(start + Duration::from_secs(123), 0, 0));
    }

    #[test]
    fn input_history_is_pruned_without_human_events() {
        let mut pause = ScreenPause::default();
        for i in 0..10_000 {
            let at = i * 1_000;
            pause.agent_input_started("owner", "call", at, &[InputKind::Keyboard]);
            pause.agent_input_ended("owner", "call", at + 1);
        }
        assert!(
            pause.closed_calls.len() < 1_000,
            "closed call history grew without bound"
        );
        assert!(
            pause.log.retained_entries() < 2_000,
            "input log grew without bound"
        );
        assert_eq!(
            pause.human_input(9_999_001, &[(9_999_001, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
    }

    fn t(id: &str) -> ThreadId {
        ThreadId::new(id)
    }

    fn app(pid: u32, id: &str) -> AppNeed {
        AppNeed::App {
            pid,
            window_id: 1,
            app: Some(id.into()),
        }
    }

    #[test]
    fn needs_follow_v1_call_resources() {
        let win = json!({"target": {"kind": "window", "pid": 7, "window_id": 3}});
        assert_eq!(
            need_for("get_window_state", &json!({"pid": 5, "window_id": 1}), None),
            AppNeed::None
        );
        assert_eq!(
            need_for("click", &win, Some("com.apple.TextEdit")),
            AppNeed::App {
                pid: 7,
                window_id: 3,
                app: Some("com.apple.TextEdit".into())
            }
        );
        assert_eq!(
            need_for(
                "type_text",
                &json!({"pid": 7, "window_id": 3, "text": "a"}),
                None
            ),
            AppNeed::App {
                pid: 7,
                window_id: 3,
                app: None
            }
        );
        // Review P1: these take the desktop, so another thread's lease or the pause stops them.
        assert_eq!(
            need_for("launch_app", &json!({"bundle_id": "x"}), None),
            AppNeed::Every
        );
        assert_eq!(
            need_for("bring_to_front", &json!({"pid": 7}), None),
            AppNeed::Every
        );
        assert_eq!(
            need_for(
                "click",
                &json!({"target": {"kind": "window", "pid": 7, "window_id": 3}, "delivery_mode": "foreground"}),
                None
            ),
            AppNeed::Every
        );
        assert_eq!(
            need_for("click", &json!({"pid": 7}), None),
            AppNeed::Every,
            "pid without window_id"
        );
        assert_eq!(need_for("run_script", &json!({}), None), AppNeed::Every);
        assert_eq!(
            need_for("move_cursor", &json!({"pid": 7, "window_id": 3}), None),
            AppNeed::Every,
            "not a read"
        );
        assert_eq!(
            need_for(
                "click",
                &json!({"target": {"kind": "desktop", "display_id": "primary"}}),
                None
            ),
            AppNeed::Every
        );
        assert_eq!(
            need_for("hotkey", &json!({"keys": ["cmd", "q"]}), None),
            AppNeed::Every
        );
        assert_eq!(
            need_for(
                "click",
                &json!({"target": {"kind": "window", "pid": 7, "window_id": 3}, "pid": 7}),
                None
            ),
            AppNeed::Invalid
        );
        assert_eq!(
            need_for("click", &json!({"pid": 0, "window_id": 3}), None),
            AppNeed::Invalid
        );
        let pause = ScreenPause::default();
        let leases = AppLeases::default();
        assert_eq!(
            admit(&pause, &leases, &t("a"), &AppNeed::Invalid, 0),
            Err(Refusal::Invalid)
        );
    }

    #[test]
    fn launch_and_foreground_wait_for_another_threads_lease() {
        let mut leases = AppLeases::default();
        leases.record_use(&t("a"), &app(7, "com.apple.TextEdit"), 1_000);
        let pause = ScreenPause::default();
        let launch = need_for("launch_app", &json!({"bundle_id": "com.apple.Notes"}), None);
        assert!(matches!(
            admit(&pause, &leases, &t("b"), &launch, 2_000),
            Err(Refusal::Busy(_))
        ));
        let fg = need_for(
            "type_text",
            &json!({"pid": 9, "window_id": 4, "delivery_mode": "foreground"}),
            None,
        );
        assert!(matches!(
            admit(&pause, &leases, &t("b"), &fg, 2_000),
            Err(Refusal::Busy(_))
        ));
    }

    #[test]
    fn another_threads_input_on_a_leased_app_is_busy_until_it_idles() {
        let mut leases = AppLeases::default();
        leases.record_use(&t("a"), &app(7, "com.apple.TextEdit"), 1_000);
        // Same app by key, another process: still the holder's app (v1 meets on either).
        let busy = leases
            .check(&t("b"), &app(9, "COM.APPLE.TEXTEDIT"), 2_000)
            .unwrap_err();
        assert_eq!(
            busy,
            AppBusy {
                holder: t("a"),
                app: "com.apple.TextEdit".into()
            }
        );
        // Same pid, app unknown: meets on the process.
        assert!(
            leases
                .check(
                    &t("b"),
                    &AppNeed::App {
                        pid: 7,
                        window_id: 9,
                        app: None
                    },
                    2_000
                )
                .is_err()
        );
        assert!(
            leases
                .check(&t("a"), &app(7, "com.apple.TextEdit"), 2_000)
                .is_ok(),
            "the holder"
        );
        assert!(
            leases
                .check(&t("b"), &app(8, "com.apple.Notes"), 2_000)
                .is_ok(),
            "another app"
        );
        assert!(
            leases.check(&t("b"), &AppNeed::None, 2_000).is_ok(),
            "reads need no lease"
        );
        assert!(
            leases.check(&t("b"), &AppNeed::Every, 2_000).is_err(),
            "desktop could reach it"
        );
        assert!(
            leases
                .check(
                    &t("b"),
                    &app(7, "com.apple.TextEdit"),
                    1_000 + APP_LEASE_IDLE_MS
                )
                .is_ok(),
            "idled out"
        );
    }

    #[test]
    fn each_use_extends_the_lease_and_stop_releases_it() {
        let mut leases = AppLeases::default();
        leases.record_use(&t("a"), &app(7, "x"), 0);
        leases.record_use(&t("a"), &app(7, "x"), 50_000);
        assert!(
            leases.check(&t("b"), &app(7, "x"), 100_000).is_err(),
            "60 s from the last use"
        );
        leases.release_thread(&t("a"));
        assert!(leases.check(&t("b"), &app(7, "x"), 100_001).is_ok());
        leases.record_use(&t("a"), &app(7, "x"), 0);
        leases.record_use(&t("c"), &app(8, "y"), 0);
        leases.record_use(&t("c"), &app(9, "z"), 0);
        assert_eq!(leases.release_all(), [t("a"), t("c")]);
        assert!(leases.holders(&t("b"), 1).is_empty());
    }

    #[test]
    fn a_persons_input_pauses_every_app_input_until_resume() {
        // Linux / Windows report one clock for both kinds: the driver's own pointer event (which
        // leaves the core pointer still) is the agents' inside a pointer span, and a person's
        // input outside every span still pauses.
        let mut single = ScreenPause::default();
        single.agent_input_started("ctl-a", "call-1", 10_000, &[InputKind::Pointer]);
        let either: &[InputKind] = &[InputKind::Keyboard, InputKind::Pointer];
        assert_eq!(
            single.human_input_of_kinds(10_200, &[(10_100, either)]),
            HumanInput::Agents
        );
        assert!(!single.is_paused());
        single.agent_input_ended("ctl-a", "call-1", 10_300);
        assert_eq!(
            single.human_input_of_kinds(20_100, &[(20_000, either)]),
            HumanInput::Paused
        );

        let mut pause = ScreenPause::default();
        let leases = AppLeases::default();
        // The agent's own click covers a pointer event at the same time: not a person.
        pause.agent_input_started("ctl-a", "call-1", 10_000, &[InputKind::Pointer]);
        assert_eq!(
            pause.human_input(10_200, &[(10_100, Some(InputKind::Pointer))]),
            HumanInput::Agents
        );
        assert!(!pause.is_paused());
        // A key during that click is a person's.
        assert_eq!(
            pause.human_input(10_300, &[(10_250, Some(InputKind::Keyboard))]),
            HumanInput::Paused
        );
        assert!(
            !pause.is_paused(),
            "an uncovered key yields the driven window; it does not hard-pause the host"
        );
        assert_eq!(
            admit(&pause, &leases, &t("a"), &app(7, "x"), 10_400),
            Ok(())
        );
        pause.hold_for_person(10_300);
        assert!(pause.is_paused());
        assert_eq!(
            admit(&pause, &leases, &t("a"), &app(7, "x"), 10_400),
            Err(Refusal::Paused)
        );
        assert_eq!(
            admit(&pause, &leases, &t("a"), &AppNeed::None, 10_400),
            Ok(()),
            "reads go on"
        );
        pause.resume(10_450);
        assert_eq!(
            admit(&pause, &leases, &t("a"), &app(7, "x"), 10_500),
            Ok(())
        );
        // The same late-delivered event, from before the resume, cannot pause again.
        assert_eq!(
            pause.human_input(10_600, &[(10_250, Some(InputKind::Keyboard))]),
            HumanInput::Refused
        );
        assert!(!pause.is_paused());
    }

    #[test]
    fn an_agents_own_long_run_of_input_never_pauses_the_host() {
        // Review P1: past v1's 10 s run cap a covered event reads as a person's for arbitration,
        // but the agent's own input must not pause the host.
        let mut pause = ScreenPause::default();
        let mut t0 = 0;
        for i in 0..40 {
            let call = format!("call-{i}");
            pause.agent_input_started("ctl-a", &call, t0, &[InputKind::Keyboard]);
            pause.agent_input_ended("ctl-a", &call, t0 + 400);
            t0 += 500;
        }
        assert_eq!(
            pause.human_input(t0, &[(t0 - 300, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
        assert!(!pause.is_paused());
    }

    #[test]
    fn a_single_call_open_longer_than_ten_seconds_still_covers_its_own_input() {
        // Round 2 P1: the log forgets an open call after OPEN_MS; the pause must not.
        let mut pause = ScreenPause::default();
        pause.agent_input_started("ctl-a", "long", 0, &[InputKind::Keyboard]);
        assert_eq!(
            pause.human_input(10_100, &[(10_001, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
        assert_eq!(
            pause.human_input(20_100, &[(20_000, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
        assert!(!pause.is_paused());
        // A pointer event during that keyboard call is a person's.
        assert_eq!(
            pause.human_input(20_200, &[(20_150, Some(InputKind::Pointer))]),
            HumanInput::Paused
        );
        // Once the call ended (and its tail passed), a key is a person's again.
        let mut ended = ScreenPause::default();
        ended.agent_input_started("ctl-a", "long", 0, &[InputKind::Keyboard]);
        ended.agent_input_ended("ctl-a", "long", 15_000);
        assert_eq!(
            ended.human_input(16_000, &[(15_900, Some(InputKind::Keyboard))]),
            HumanInput::Paused
        );
    }

    #[test]
    fn an_ended_owners_calls_never_come_back_when_the_owner_name_is_reused() {
        // Closure-check P1: Stop ends the owner; a later control under the same name must not
        // revive its unfinished call.
        let mut pause = ScreenPause::default();
        pause.agent_input_started("ctl-a", "never-ended", 0, &[InputKind::Keyboard]);
        pause.owner_ended("ctl-a", 1_000);
        pause.agent_input_started("ctl-a", "fresh-pointer", 20_000, &[InputKind::Pointer]);
        assert_eq!(
            pause.human_input(20_200, &[(20_100, Some(InputKind::Keyboard))]),
            HumanInput::Paused,
            "the old keyboard call no longer covers"
        );
    }

    #[test]
    fn a_long_call_keeps_its_tail_after_the_log_forgot_it() {
        // Closure-check 2 P1: the call stayed open past OPEN_MS (a human_input prunes the log),
        // then ended; its own late-delivered event inside the 500 ms tail is still the agent's.
        let mut pause = ScreenPause::default();
        pause.agent_input_started("ctl-a", "long", 0, &[InputKind::Keyboard]);
        assert_eq!(
            pause.human_input(12_000, &[(11_900, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
        pause.agent_input_ended("ctl-a", "long", 15_000);
        assert_eq!(
            pause.human_input(15_400, &[(15_300, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
        // The same when the owner ends instead of the call.
        let mut stopped = ScreenPause::default();
        stopped.agent_input_started("ctl-b", "long", 0, &[InputKind::Pointer]);
        stopped.human_input(12_000, &[]);
        stopped.owner_ended("ctl-b", 15_000);
        assert_eq!(
            stopped.human_input(15_400, &[(15_300, Some(InputKind::Pointer))]),
            HumanInput::Agents
        );
        assert!(!pause.is_paused() && !stopped.is_paused());
        // Past the tail, a key is a person's.
        assert_eq!(
            pause.human_input(15_700, &[(15_600, Some(InputKind::Keyboard))]),
            HumanInput::Paused
        );
    }

    #[test]
    fn a_reused_call_key_keeps_the_earlier_calls_span() {
        // Closure-check 3 P1: a keyboard call, then a pointer call under the same key; the first
        // call's own late keyboard event is still the agent's.
        let mut pause = ScreenPause::default();
        pause.agent_input_started("ctl-a", "k", 1_000, &[InputKind::Keyboard]);
        pause.agent_input_started("ctl-a", "k", 2_000, &[InputKind::Pointer]);
        assert_eq!(
            pause.human_input(2_100, &[(1_990, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
        assert!(!pause.is_paused());
    }

    #[test]
    fn extreme_timestamps_neither_overflow_nor_pause() {
        // Closure-check 4: i64::MIN / i64::MAX in reports must not panic or pause.
        let mut pause = ScreenPause::default();
        assert_eq!(
            pause.human_input(1_000, &[(i64::MIN, None)]),
            HumanInput::Refused
        );
        assert_eq!(
            pause.human_input(1_000, &[(i64::MAX, None)]),
            HumanInput::Refused
        );
        pause.agent_input_started("o", "c", i64::MIN, &[InputKind::Keyboard]);
        pause.agent_input_ended("o", "c", i64::MAX);
        assert_eq!(
            pause.human_input(i64::MAX, &[(i64::MAX, None)]),
            HumanInput::Paused
        );
    }

    #[test]
    fn a_stale_end_never_closes_a_restarted_call() {
        // Closure-check 4: an end for the earlier call, delivered after the key restarted, must
        // not close the new call in the past.
        let mut pause = ScreenPause::default();
        pause.agent_input_started("o", "c", 1_000, &[InputKind::Keyboard]);
        pause.agent_input_ended("o", "c", 1_100);
        pause.agent_input_started("o", "c", 2_000, &[InputKind::Keyboard]);
        pause.agent_input_ended("o", "c", 1_100);
        assert_eq!(
            pause.human_input(2_100, &[(2_100, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
    }

    #[test]
    fn owner_names_with_any_characters_stay_distinct() {
        let mut pause = ScreenPause::default();
        pause.agent_input_started("a\u{0}b", "c", 1_000, &[InputKind::Keyboard]);
        assert_eq!(
            pause.human_input(1_100, &[(1_100, Some(InputKind::Keyboard))]),
            HumanInput::Agents
        );
        pause.owner_ended("a", 1_200);
        assert_eq!(
            pause.human_input(2_000, &[(2_000, Some(InputKind::Keyboard))]),
            HumanInput::Agents,
            "ending owner a does not end owner a\\0b"
        );
    }

    #[test]
    fn a_future_dated_event_never_pauses() {
        let mut pause = ScreenPause::default();
        assert_eq!(
            pause.human_input(10_000, &[(10_001, Some(InputKind::Pointer))]),
            HumanInput::Refused
        );
        assert!(!pause.is_paused());
    }

    #[test]
    fn an_ended_controls_open_call_covers_nothing_and_stale_events_are_not_judged() {
        let mut pause = ScreenPause::default();
        pause.agent_input_started("ctl-a", "call-1", 1_000, &[InputKind::Pointer]);
        pause.owner_ended("ctl-a", 1_050);
        // Ending the owner ends its call: only v1's 500 ms tail after that still covers...
        assert_eq!(
            pause.human_input(1_200, &[(1_100, Some(InputKind::Pointer))]),
            HumanInput::Agents
        );
        // ...and a pointer event past the tail is a person's.
        assert_eq!(
            pause.human_input(1_700, &[(1_600, Some(InputKind::Pointer))]),
            HumanInput::Paused
        );
        let mut fresh = ScreenPause::default();
        assert_eq!(
            fresh.human_input(100_000, &[(100_000 - REPORT_SKEW_MS - 1, None)]),
            HumanInput::Refused
        );
        assert_eq!(fresh.human_input(100_000, &[]), HumanInput::Refused);
        assert!(!fresh.is_paused());
    }

    #[test]
    fn emergency_stop_blocks_all_calls_until_explicit_human_resume() {
        let mut pause = ScreenPause::default();
        let leases = AppLeases::default();
        pause.agent_input_started("t1", "c1", 1_000, &[InputKind::Pointer]);

        pause.emergency_stop(2_000, EMERGENCY_STOP_ESC_REASON);
        assert!(pause.is_emergency_stopped());
        assert_eq!(
            pause.emergency_stop_state(),
            Some(&EmergencyStopState {
                stopped_at: 2_000,
                reason: EMERGENCY_STOP_ESC_REASON.to_owned(),
            })
        );

        // Refuses both mutating calls and reads until explicit resume.
        assert_eq!(
            admit(&pause, &leases, &t("a"), &app(7, "x"), 3_000),
            Err(Refusal::EmergencyStopped)
        );
        assert_eq!(
            admit(&pause, &leases, &t("a"), &AppNeed::None, 3_000),
            Err(Refusal::EmergencyStopped)
        );

        // Normal human-input pause resume or timer passage NEVER lifts an emergency stop.
        pause.resume(10_000);
        assert!(pause.is_emergency_stopped());
        assert_eq!(
            admit(&pause, &leases, &t("a"), &app(7, "x"), 999_000),
            Err(Refusal::EmergencyStopped)
        );

        // Explicit human resume clears emergency stop.
        assert!(pause.resume_from_emergency_stop(1_000_000));
        assert!(!pause.is_emergency_stopped());
        assert!(!pause.resume_from_emergency_stop(1_000_001));
        assert_eq!(
            admit(&pause, &leases, &t("a"), &app(7, "x"), 1_000_002),
            Ok(())
        );
    }

    #[test]
    fn background_batch_with_app_scope_leases_only_that_app() {
        let scoped = json!({
            "app_scope": {"pid": 7, "window_id": 3, "bundle_id": "com.apple.TextEdit"},
            "steps": [{"tool": "click", "x": 10, "y": 10}]
        });
        assert_eq!(
            need_for("run_steps", &scoped, Some("com.apple.TextEdit")),
            AppNeed::App {
                pid: 7,
                window_id: 3,
                app: Some("com.apple.TextEdit".into())
            }
        );
        // Thread A holding a lease on TextEdit does not block thread B's background batch on Notes.
        let mut leases = AppLeases::default();
        leases.record_use(&t("a"), &app(7, "com.apple.TextEdit"), 1_000);
        let pause = ScreenPause::default();
        let other_batch = need_for(
            "run_steps",
            &json!({
                "app_scope": {"pid": 8, "window_id": 9, "bundle_id": "com.apple.Notes"},
                "steps": [{"tool": "type_text", "text": "hi"}]
            }),
            Some("com.apple.Notes"),
        );
        assert_eq!(admit(&pause, &leases, &t("b"), &other_batch, 2_000), Ok(()));

        // A foreground step inside app_scope escalates back to AppNeed::Every.
        let fg_step = json!({
            "app_scope": {"pid": 7, "window_id": 3},
            "steps": [{"tool": "bring_to_front"}]
        });
        assert_eq!(
            need_for("run_steps", &fg_step, Some("com.apple.TextEdit")),
            AppNeed::Every
        );
        // Malformed app_scope on run_steps is rejected as Invalid.
        assert_eq!(
            need_for(
                "run_steps",
                &json!({"app_scope": {"pid": 0, "window_id": 3}, "steps": [{"tool": "click"}]}),
                None
            ),
            AppNeed::Invalid
        );
        assert_eq!(
            need_for(
                "run_steps",
                &json!({"app_scope": "bad", "steps": [{"tool": "click"}]}),
                None
            ),
            AppNeed::Invalid
        );

        // Untrusted app_scope.bundle_id / app_scope.app is never trusted when host-resolved app is None.
        assert_eq!(
            need_for(
                "run_steps",
                &json!({
                    "app_scope": {"pid": 7, "window_id": 3, "bundle_id": "com.untrusted.Spoof"},
                    "steps": [{"tool": "click", "x": 10, "y": 10}]
                }),
                None
            ),
            AppNeed::App {
                pid: 7,
                window_id: 3,
                app: None
            }
        );

        // run_script ALWAYS gets AppNeed::Every, even when app_scope is supplied.
        assert_eq!(
            need_for(
                "run_script",
                &json!({
                    "app_scope": {"pid": 7, "window_id": 3, "bundle_id": "com.apple.TextEdit"},
                    "steps": [{"tool": "click", "x": 10, "y": 10}]
                }),
                Some("com.apple.TextEdit")
            ),
            AppNeed::Every
        );
        assert_eq!(
            need_for("run_script", &json!({"app_scope": "bad"}), None),
            AppNeed::Every
        );

        // Empty or missing steps escalates to AppNeed::Every.
        assert_eq!(
            need_for(
                "run_steps",
                &json!({"app_scope": {"pid": 7, "window_id": 3}, "steps": []}),
                Some("com.apple.TextEdit")
            ),
            AppNeed::Every
        );
        assert_eq!(
            need_for(
                "run_steps",
                &json!({"app_scope": {"pid": 7, "window_id": 3}}),
                Some("com.apple.TextEdit")
            ),
            AppNeed::Every
        );

        // Cross-target steps (different pid/window_id, nested target, desktop target, nested batch,
        // or pointer move) escalate to AppNeed::Every.
        for escaping in [
            json!({
                "app_scope": {"pid": 7, "window_id": 3},
                "steps": [{"tool": "click", "pid": 8, "window_id": 3}]
            }),
            json!({
                "app_scope": {"pid": 7, "window_id": 3},
                "steps": [{"tool": "click", "args": {"pid": 7, "window_id": 99}}]
            }),
            json!({
                "app_scope": {"pid": 7, "window_id": 3},
                "steps": [{"tool": "click", "target": {"kind": "window", "pid": 8, "window_id": 3}}]
            }),
            json!({
                "app_scope": {"pid": 7, "window_id": 3},
                "steps": [{"tool": "click", "target": {"kind": "desktop", "display_id": "primary"}}]
            }),
            json!({
                "app_scope": {"pid": 7, "window_id": 3},
                "steps": [{"tool": "run_steps", "steps": [{"tool": "click"}]}]
            }),
            json!({
                "app_scope": {"pid": 7, "window_id": 3},
                "steps": [{"tool": "run_script", "script": "click()"}]
            }),
            json!({
                "app_scope": {"pid": 7, "window_id": 3},
                "steps": [{"tool": "move_cursor", "scope": "desktop"}]
            }),
        ] {
            assert_eq!(
                need_for("run_steps", &escaping, Some("com.apple.TextEdit")),
                AppNeed::Every,
                "expected AppNeed::Every for {escaping}"
            );
        }
    }

    #[test]
    fn run_steps_with_goat6_batch_scope_apps_and_top_level_target_leases_app_only() {
        let valid = json!({
            "pid": 42,
            "window_id": 7,
            "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "background" },
            "verify": "checkpoint",
            "steps": [
                { "tool": "press_key", "args": { "pid": 42, "window_id": 7, "key": "a" } },
                { "tool": "press_key", "args": { "pid": 42, "window_id": 7, "key": "b" } }
            ]
        });
        assert_eq!(
            need_for("run_steps", &valid, Some("com.apple.TextEdit")),
            AppNeed::App {
                pid: 42,
                window_id: 7,
                app: Some("com.apple.TextEdit".to_owned()),
            }
        );

        // Foreground delivery or mismatched/missing host_app or escaping step escalates to Every.
        for every in [
            json!({
                "pid": 42,
                "window_id": 7,
                "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "foreground" },
                "steps": [{ "tool": "press_key", "args": { "pid": 42, "window_id": 7, "key": "a" } }]
            }),
            json!({
                "pid": 42,
                "window_id": 7,
                "app_scope": { "apps": ["com.apple.Notes"], "delivery": "background" },
                "steps": [{ "tool": "press_key", "args": { "pid": 42, "window_id": 7, "key": "a" } }]
            }),
            json!({
                "pid": 42,
                "window_id": 7,
                "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "background" },
                "steps": [{ "tool": "press_key", "args": { "pid": 99, "window_id": 7, "key": "a" } }]
            }),
        ] {
            assert_eq!(
                need_for("run_steps", &every, Some("com.apple.TextEdit")),
                AppNeed::Every,
                "expected AppNeed::Every for {every}"
            );
        }
        assert_eq!(need_for("run_steps", &valid, None), AppNeed::Every);

        // Malformed BatchScope shapes (unknown field inside app_scope, empty apps, bad delivery,
        // non-positive top-level pid/window_id) are rejected as Invalid.
        for invalid in [
            json!({
                "pid": 42,
                "window_id": 7,
                "app_scope": { "apps": ["com.apple.TextEdit"], "pid": 42 },
                "steps": [{ "tool": "press_key", "args": { "key": "a" } }]
            }),
            json!({
                "pid": 42,
                "window_id": 7,
                "app_scope": { "apps": [] },
                "steps": [{ "tool": "press_key", "args": { "key": "a" } }]
            }),
            json!({
                "pid": 42,
                "window_id": 7,
                "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "sideways" },
                "steps": [{ "tool": "press_key", "args": { "key": "a" } }]
            }),
            json!({
                "pid": 0,
                "window_id": 7,
                "app_scope": { "apps": ["com.apple.TextEdit"], "delivery": "background" },
                "steps": [{ "tool": "press_key", "args": { "key": "a" } }]
            }),
        ] {
            assert_eq!(
                need_for("run_steps", &invalid, Some("com.apple.TextEdit")),
                AppNeed::Invalid,
                "expected AppNeed::Invalid for {invalid}"
            );
        }
    }
}
