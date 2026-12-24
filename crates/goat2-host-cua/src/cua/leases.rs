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
pub(crate) const DEFAULT_IDLE_RECLAIM_GRACE: std::time::Duration =
    std::time::Duration::from_secs(90);

pub(crate) struct IdleReclaimTracker {
    grace: std::time::Duration,
    idle_since: Option<std::time::Instant>,
}

impl Default for IdleReclaimTracker {
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_RECLAIM_GRACE)
    }
}

impl IdleReclaimTracker {
    pub(crate) fn new(grace: std::time::Duration) -> Self {
        Self {
            grace,
            idle_since: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn idle_since(&self) -> Option<std::time::Instant> {
        self.idle_since
    }

    /// When the current idle stretch reaches the grace period, if one is running.
    pub(crate) fn deadline(&self) -> Option<std::time::Instant> {
        self.idle_since.map(|since| since + self.grace)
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
    "select_option",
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

    /// Earliest expiry among leases still live at the supplied wall clock time.
    pub(crate) fn next_expiry(&self, now: i64) -> Option<i64> {
        self.leases
            .iter()
            .filter(|lease| lease.live(now))
            .map(|lease| lease.used_at.saturating_add(APP_LEASE_IDLE_MS))
            .min()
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
    /// Emergency stops ever triggered: a capture compares it across its driver call, so a stop
    /// that was resumed before the frame came back still drops that frame.
    emergency_stops: u64,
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
        if self
            .open_calls
            .get(&key)
            .is_some_and(|(start, _)| at >= *start)
            && let Some((start, kinds)) = self.open_calls.remove(&key)
        {
            self.closed_calls.push((start, at, kinds));
            self.log.ended(&Self::log_key(owner, call), at);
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
            let Some((start, kinds)) = self.open_calls.remove(&key) else {
                continue;
            };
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
        self.emergency_stops = self.emergency_stops.wrapping_add(1);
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

    pub fn emergency_stop_count(&self) -> u64 {
        self.emergency_stops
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
mod tests;
