//! The OpenCode 2 session's mutable state (`session.ts:23-96`).
//!
//! The TS session kept its state in object fields that only changed between `await`s. Here it all
//! lives in one [State] behind one mutex, and every synchronous stretch of the TS code runs as one
//! locked section, so the same interleavings are possible and no others. Ordered collections are
//! `Vec`s where the TS iterated a `Map` or `Set` in insertion order and the order is visible
//! (events emitted, requests sent).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use goat2_contracts::InputId;
use goat2_engine_api::{Instructions, TurnOutcome};
use serde_json::Value;

use super::super::events::Projection;
use super::super::model_ref::ModelRef;
use super::super::permissions::Rule;
use super::super::timing::Signal;
use super::goal::GoalState;
use crate::seam::Settings;

/// The most events a buffer may hold, and their bytes (`session.ts`: 4096 / 4 MiB everywhere).
pub(super) const MAX_BUFFERED_EVENTS: usize = 4096;
pub(super) const MAX_BUFFERED_BYTES: usize = 4 * 1024 * 1024;

/// A steer's settled outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SteerOutcome {
    Completed,
    Cancelled,
}

/// `session.ts:24` `Steer`. `reported`: steer_updated completed already went out when the stream
/// showed the delivery.
pub(super) struct Steer {
    pub input_ids: Vec<InputId>,
    pub accepted: bool,
    pub ready: bool,
    pub sent: bool,
    pub invalidated: Signal,
    pub outcome: Option<SteerOutcome>,
    pub reported: bool,
}

/// Text a child streamed, keyed `<assistantMessageID>:<ordinal>`, in arrival order.
#[derive(Debug, Clone, Default)]
pub(super) struct Texts(pub Vec<(String, String)>);

impl Texts {
    pub(super) fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    pub(super) fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    pub(super) fn set(&mut self, key: String, value: String) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key, value)),
        }
    }
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
    /// `[...texts.values()].join("\n") || null`.
    pub(super) fn joined(&self) -> Option<String> {
        let joined = self
            .0
            .iter()
            .map(|(_, v)| v.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        (!joined.is_empty()).then_some(joined)
    }
    pub(super) fn any_key_starts_with(&self, prefix: &str) -> bool {
        self.0.iter().any(|(k, _)| k.starts_with(prefix))
    }
}

/// `session.ts:25` `Tool`.
#[derive(Debug, Clone)]
pub(super) struct Tool {
    pub name: String,
    pub message_id: String,
    pub input: Value,
    pub child_id: Option<String>,
    pub background: bool,
    pub ambiguous: bool,
    pub started_at: String,
    pub texts: Option<Texts>,
    pub early_report: Option<String>,
}

impl Tool {
    pub(super) fn description(&self) -> Option<String> {
        self.input
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }
}

/// `session.ts:26` `Detached`: a background subagent that outlived its parent turn.
#[derive(Debug, Clone)]
pub(super) struct Detached {
    pub child_id: String,
    pub turn_id: String,
    pub id: String,
    pub tool: Tool,
    pub texts: Texts,
    pub ambiguous: bool,
}

/// A detached child's terminal status while it waits for its report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChildStatus {
    Idle,
    Completed,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone)]
pub(super) struct WaitingReport {
    pub status: ChildStatus,
    pub result: Option<String>,
}

/// `session.ts:27` `Turn`.
pub(super) struct Turn {
    pub id: String,
    /// Empty for a continuation (no native boundary).
    pub prompt_id: String,
    /// The turn is a goal command. OpenCode names the input that carries the goal itself.
    pub goal_start: bool,
    pub goal_input: Option<String>,
    pub admitted: bool,
    pub draining: bool,
    pub queue: VecDeque<Value>,
    pub queue_bytes: usize,
    pub taken_wake_keys: Option<Vec<String>>,
    pub taking_wake: bool,
    pub wake_started: bool,
    pub prior_wake_events: HashSet<String>,
    pub prior_wake_terminals: HashSet<String>,
    pub steers: Vec<(String, Steer)>,
    pub settled: HashSet<String>,
    pub running: bool,
    pub awaiting_start: bool,
    pub held: Option<TurnOutcome>,
    pub interrupted: bool,
    pub stopping: bool,
    pub admission_cancelled: Signal,
    pub finished: Signal,
    pub settlement: Option<Signal>,
    pub projection: Projection,
    pub tools: Vec<(String, Tool)>,
    pub completed_tools: HashSet<String>,
    pub usage_limit_reset_at: Option<String>,
}

impl Turn {
    pub(super) fn new(id: String, prompt_id: String, projection: Projection) -> Self {
        Self {
            id,
            prompt_id,
            goal_start: false,
            goal_input: None,
            admitted: false,
            draining: true,
            queue: VecDeque::new(),
            queue_bytes: 0,
            taken_wake_keys: None,
            taking_wake: false,
            wake_started: false,
            prior_wake_events: HashSet::new(),
            prior_wake_terminals: HashSet::new(),
            steers: Vec::new(),
            settled: HashSet::new(),
            running: false,
            awaiting_start: false,
            held: None,
            interrupted: false,
            stopping: false,
            admission_cancelled: Signal::new(),
            finished: Signal::new(),
            settlement: None,
            projection,
            tools: Vec::new(),
            completed_tools: HashSet::new(),
            usage_limit_reset_at: None,
        }
    }
    pub(super) fn steer(&self, id: &str) -> Option<&Steer> {
        self.steers.iter().find(|(k, _)| k == id).map(|(_, s)| s)
    }
    pub(super) fn steer_mut(&mut self, id: &str) -> Option<&mut Steer> {
        self.steers
            .iter_mut()
            .find(|(k, _)| k == id)
            .map(|(_, s)| s)
    }
    pub(super) fn remove_steer(&mut self, id: &str) -> Option<Steer> {
        let index = self.steers.iter().position(|(k, _)| k == id)?;
        Some(self.steers.remove(index).1)
    }
    pub(super) fn tool(&self, id: &str) -> Option<&Tool> {
        self.tools.iter().find(|(k, _)| k == id).map(|(_, t)| t)
    }
    pub(super) fn tool_mut(&mut self, id: &str) -> Option<&mut Tool> {
        self.tools.iter_mut().find(|(k, _)| k == id).map(|(_, t)| t)
    }
    pub(super) fn set_tool(&mut self, id: String, tool: Tool) {
        match self.tools.iter_mut().find(|(k, _)| *k == id) {
            Some(entry) => entry.1 = tool,
            None => self.tools.push((id, tool)),
        }
    }
    pub(super) fn remove_tool(&mut self, id: &str) -> Option<Tool> {
        let index = self.tools.iter().position(|(k, _)| k == id)?;
        Some(self.tools.remove(index).1)
    }
}

/// `session.ts:70`: one autonomous execution held for a continuation.
#[derive(Debug, Clone)]
pub(super) struct Wake {
    pub key: String,
    pub events: Vec<Value>,
    pub bytes: usize,
    pub running: bool,
}

impl Wake {
    pub(super) fn new() -> Self {
        Self {
            key: uuid::Uuid::new_v4().to_string(),
            events: Vec::new(),
            bytes: 0,
            running: true,
        }
    }
}

/// `session.ts:28` `Pending`: an open request.
#[derive(Debug, Clone)]
pub(super) enum PendingKind {
    Permission { value: Value, non_cacheable: bool },
    Form { value: Value },
}

#[derive(Debug, Clone)]
pub(super) struct Pending {
    pub key: String,
    pub kind: PendingKind,
    pub answering: bool,
    /// Identity of this open request (the TS compared request objects).
    pub serial: u64,
}

/// Everything the TS session kept in mutable fields.
pub(super) struct State {
    pub instructions: Option<Instructions>,
    pub requests: Vec<Pending>,
    pub request_serial: u64,
    pub session_requests: HashSet<String>,
    pub external_prompts: HashMap<String, String>,
    pub children: Vec<String>,
    pub running_children: Vec<String>,
    pub detached: Vec<(String, Detached)>,
    pub waiting_reports: Vec<(String, WaitingReport)>,
    /// The child session of every subagent call of this session, by tool id.
    pub subagent_sessions: HashMap<String, String>,
    /// How a subagent's child ended while the call still ran, by tool id. The call can turn out to
    /// have moved to the background after that, and then no other end follows.
    pub early_ends: HashMap<String, ChildStatus>,
    /// The background commands that still run in the server.
    pub shells: Vec<Shell>,
    /// Commands known to have ended, oldest first: a replayed call must not start one over.
    ended_shells: VecDeque<String>,
    /// The history is being read for a notice the event stream lost.
    pub checking_shells: bool,
    pub stranded: Vec<String>,
    pub catalog: Vec<Value>,
    pub active: Option<Turn>,
    pub wakes: Vec<Wake>,
    pub pending_wake_offers: Vec<String>,
    pub wake_offers_scheduled: bool,
    pub recovered_request_events: Option<VecDeque<(Value, u64)>>,
    pub request_recovery_done: Option<Signal>,
    pub request_recovery_bytes: usize,
    pub stream_generation: u64,
    pub settings: Settings,
    pub native_model: Option<ModelRef>,
    pub grants: HashMap<String, Vec<Rule>>,
    pub closed: bool,
    pub starting: bool,
    pub uncertain: bool,
    pub first: bool,
    pub mcp_added: bool,
    pub mcp_owned: bool,
    pub mcp_fresh: bool,
    pub external_mcp_owned: Vec<String>,
    pub recovering: bool,
    pub discarding_wake: bool,
    pub fatal_reason: Option<String>,
    pub awaiting_cancelled_form: bool,
    pub cancelled_request_ids: HashSet<String>,
    pub cancelled_form_timer: Option<Signal>,
    /// `closeRuntime` was called (the TS `closing` promise exists).
    pub closing_started: bool,
    pub goal: GoalState,
}

impl State {
    pub(super) fn new(
        settings: Settings,
        instructions: Option<Instructions>,
        first: bool,
        model: Option<ModelRef>,
        catalog: Vec<Value>,
    ) -> Self {
        Self {
            instructions,
            requests: Vec::new(),
            request_serial: 0,
            session_requests: HashSet::new(),
            external_prompts: HashMap::new(),
            children: Vec::new(),
            running_children: Vec::new(),
            detached: Vec::new(),
            waiting_reports: Vec::new(),
            subagent_sessions: HashMap::new(),
            early_ends: HashMap::new(),
            shells: Vec::new(),
            ended_shells: VecDeque::new(),
            checking_shells: false,
            stranded: Vec::new(),
            catalog,
            active: None,
            wakes: Vec::new(),
            pending_wake_offers: Vec::new(),
            wake_offers_scheduled: false,
            recovered_request_events: None,
            request_recovery_done: None,
            request_recovery_bytes: 0,
            stream_generation: 0,
            settings,
            native_model: model,
            grants: HashMap::new(),
            closed: false,
            starting: false,
            uncertain: false,
            first,
            mcp_added: false,
            mcp_owned: false,
            mcp_fresh: false,
            external_mcp_owned: Vec::new(),
            recovering: false,
            discarding_wake: false,
            fatal_reason: None,
            awaiting_cancelled_form: false,
            cancelled_request_ids: HashSet::new(),
            cancelled_form_timer: None,
            closing_started: false,
            goal: GoalState::default(),
        }
    }

    pub(super) fn is_active(&self, turn_id: &str) -> bool {
        self.active.as_ref().is_some_and(|turn| turn.id == turn_id)
    }

    /// The child session of subagent call `tool_id`, and what it streamed while the call or its
    /// background run is still followed.
    pub(super) fn subagent(&self, tool_id: &str) -> Option<(String, Texts)> {
        let tool = self.active.as_ref().and_then(|turn| turn.tool(tool_id));
        let detached = self.detached(tool_id);
        let child = self
            .subagent_sessions
            .get(tool_id)
            .or_else(|| tool.and_then(|tool| tool.child_id.as_ref()))
            .filter(|child| self.has_child(child))?;
        let texts = detached
            .map(|detached| &detached.texts)
            .or_else(|| tool.and_then(|tool| tool.texts.as_ref()));
        Some((child.clone(), texts.cloned().unwrap_or_default()))
    }

    /// Follow the server's background commands: a shell call that returned while its command runs
    /// starts one, and OpenCode's synthetic notice of its result ends it. `owned`: the event belongs
    /// to this session or to one of its children.
    pub(super) fn track_shell(&mut self, event: &Value, owned: bool) {
        let data = data(event);
        match kind(event) {
            "session.tool.success" if owned => {
                let metadata = &data["metadata"];
                let Some(id) = metadata["shellID"].as_str().filter(|id| !id.is_empty()) else {
                    return;
                };
                if metadata["status"] != "running" && metadata["background"] != true {
                    self.end_shell(id);
                } else if !self.ended_shells.iter().any(|ended| ended == id)
                    && !self.shells.iter().any(|shell| shell.id == id)
                {
                    // A call recovered from the history was missed live, and so may its notice be.
                    let recovered = event_id(event).starts_with("recovery:");
                    self.shells.push(Shell {
                        id: id.to_owned(),
                        session: field(event, "sessionID").unwrap_or_default().to_owned(),
                        message: field(event, "assistantMessageID")
                            .unwrap_or_default()
                            .to_owned(),
                        generation: (!recovered).then_some(self.stream_generation),
                        exited: None,
                    });
                }
            }
            "session.inbox.enqueued" if owned => {
                if let Some(id) = shell_notice(&data["item"]["payload"]["metadata"]) {
                    self.end_shell(id);
                }
            }
            // The session is gone, and with it whoever would be told.
            "session.deleted" if owned => {
                let session = field(event, "sessionID").unwrap_or_default();
                self.shells.retain(|shell| shell.session != session);
            }
            // These name no session. The notice follows an exit, so the exit alone ends nothing yet.
            "shell.exited" => {
                let id = field(event, "id").unwrap_or_default();
                for shell in self.shells.iter_mut().filter(|shell| shell.id == id) {
                    shell.exited.get_or_insert_with(Instant::now);
                }
            }
            "shell.deleted" => {
                let id = field(event, "id").unwrap_or_default();
                if self.shells.iter().any(|shell| shell.id == id) {
                    self.end_shell(id);
                }
            }
            _ => {}
        }
    }

    pub(super) fn end_shell(&mut self, id: &str) {
        self.shells.retain(|shell| shell.id != id);
        if !self.ended_shells.iter().any(|ended| ended == id) {
            if self.ended_shells.len() >= MAX_BUFFERED_EVENTS {
                self.ended_shells.pop_front();
            }
            self.ended_shells.push_back(id.to_owned());
        }
    }

    /// Whether the live stream can no longer tell when `shell` ends: it was interrupted since the
    /// command started, or the command ended without a notice.
    pub(super) fn shell_in_doubt(&self, shell: &Shell) -> bool {
        shell.exited.is_some() || shell.generation != Some(self.stream_generation)
    }

    /// What a search for the notices of `session`'s shells in doubt (`ids`) found, begun while stream
    /// `generation` was up. `complete`: it saw everything since those shells started.
    pub(super) fn settle_shells(
        &mut self,
        ids: &[String],
        ended: &HashSet<String>,
        complete: bool,
        generation: u64,
    ) {
        for id in ids {
            let Some(shell) = self.shells.iter_mut().find(|shell| shell.id == *id) else {
                continue;
            };
            let given_up = shell.exited.is_some_and(|at| at.elapsed() >= NOTICE_GRACE);
            if ended.contains(id) || (complete && given_up) {
                self.end_shell(id);
            } else if complete {
                // Not reported yet, so its notice will come over that stream.
                shell.generation = Some(generation);
            }
        }
    }

    pub(super) fn has_child(&self, id: &str) -> bool {
        self.children.iter().any(|child| child == id)
    }

    pub(super) fn add_child(&mut self, id: &str) {
        if !self.has_child(id) {
            self.children.push(id.to_owned());
        }
    }

    pub(super) fn is_running_child(&self, id: &str) -> bool {
        self.running_children.iter().any(|child| child == id)
    }

    pub(super) fn add_running_child(&mut self, id: &str) {
        if !self.is_running_child(id) {
            self.running_children.push(id.to_owned());
        }
    }

    pub(super) fn remove_running_child(&mut self, id: &str) {
        self.running_children.retain(|child| child != id);
    }

    pub(super) fn request(&self, key: &str) -> Option<&Pending> {
        self.requests.iter().find(|request| request.key == key)
    }

    pub(super) fn has_request(&self, key: &str) -> bool {
        self.request(key).is_some()
    }

    /// `requests.delete(key)`: whether it was there.
    pub(super) fn remove_request(&mut self, key: &str) -> bool {
        let before = self.requests.len();
        self.requests.retain(|request| request.key != key);
        before != self.requests.len()
    }

    pub(super) fn insert_request(&mut self, key: String, kind: PendingKind) {
        self.request_serial += 1;
        let serial = self.request_serial;
        self.remove_request(&key);
        self.requests.push(Pending {
            key,
            kind,
            answering: false,
            serial,
        });
    }

    pub(super) fn detached(&self, id: &str) -> Option<&Detached> {
        self.detached.iter().find(|(k, _)| k == id).map(|(_, d)| d)
    }

    pub(super) fn waiting(&self, id: &str) -> Option<&WaitingReport> {
        self.waiting_reports
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, w)| w)
    }

    pub(super) fn add_stranded(&mut self, id: &str) {
        if !self.stranded.iter().any(|entry| entry == id) {
            self.stranded.push(id.to_owned());
        }
    }

    /// The catalog entry of `slug` (`providerID/id`).
    pub(super) fn model(&self, slug: &str) -> Option<&Value> {
        let slug = slug.trim();
        self.catalog.iter().find(|model| {
            let provider = model
                .get("providerID")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let id = model.get("id").and_then(Value::as_str).unwrap_or_default();
            format!("{provider}/{id}") == slug
        })
    }
}

/// A command a shell call left running in the server.
#[derive(Debug, Clone)]
pub(super) struct Shell {
    pub id: String,
    /// The session whose call started it; its notice goes there.
    pub session: String,
    /// The message of that call: the notice is newer.
    pub message: String,
    /// The event stream ([State::stream_generation]) that will show the notice; None: unknown.
    pub generation: Option<u64>,
    /// When OpenCode said the command ended. Its notice is still due.
    pub exited: Option<Instant>,
}

/// How long an ended command may take to send its notice before GOAT stops waiting for it.
pub(super) const NOTICE_GRACE: Duration = Duration::from_secs(60);

/// A walk back through a session's messages, newest first, for the notices of some shells.
#[derive(Debug, Default)]
pub(super) struct NoticeSearch {
    /// The messages that started the shells; nothing older can report them.
    pub calls: HashSet<String>,
    pub ended: HashSet<String>,
}

impl NoticeSearch {
    /// Take one page. True when the search has passed every call.
    pub(super) fn take(&mut self, messages: &[Value]) -> bool {
        for message in messages {
            if message["type"] == "synthetic"
                && let Some(id) = shell_notice(&message["metadata"])
            {
                self.ended.insert(id.to_owned());
            }
            if let Some(id) = message["id"].as_str() {
                self.calls.remove(id);
            }
        }
        self.calls.is_empty()
    }
}

/// The command a synthetic message's metadata reports as ended.
pub(super) fn shell_notice(metadata: &Value) -> Option<&str> {
    (metadata["source"] == "shell" && metadata["state"] != "running")
        .then(|| metadata["shellID"].as_str())
        .flatten()
}

/// The event's `type`.
pub(super) fn kind(event: &Value) -> &str {
    event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The event's `data` (`Value::Null` when absent).
pub(super) fn data(event: &Value) -> &Value {
    static NULL: Value = Value::Null;
    event.get("data").unwrap_or(&NULL)
}

/// A string field of the event's data.
pub(super) fn field<'a>(event: &'a Value, key: &str) -> Option<&'a str> {
    data(event).get(key).and_then(Value::as_str)
}

/// The event's `id` as text.
pub(super) fn event_id(event: &Value) -> String {
    super::super::events::js_text(event.get("id"))
}

/// `session.ts:43-47` `eventSession`.
pub(super) fn event_session(event: &Value) -> Option<String> {
    if kind(event) == "form.created" {
        return data(event)
            .get("form")
            .and_then(|form| form.get("sessionID"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    field(event, "sessionID").map(str::to_owned)
}

/// `Buffer.byteLength(JSON.stringify(event))`.
pub(super) fn bytes(event: &Value) -> usize {
    serde_json::to_vec(event).map_or(0, |encoded| encoded.len())
}

pub(super) fn is_terminal(kind: &str) -> bool {
    matches!(
        kind,
        "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted"
    )
}

pub(super) fn is_request_event(kind: &str) -> bool {
    matches!(
        kind,
        "permission.asked"
            | "permission.replied"
            | "form.created"
            | "form.replied"
            | "form.cancelled"
    )
}

/// The request key a `permission.replied` / `form.replied` / `form.cancelled` event closes.
pub(super) fn closed_request_key(event: &Value) -> Option<String> {
    let key = if kind(event) == "permission.replied" {
        "requestID"
    } else {
        "id"
    };
    field(event, key).map(str::to_owned)
}

/// `id in active` for the record `session.active()` answered.
pub(super) fn is_in(active: &Value, id: &str) -> bool {
    active.as_object().is_some_and(|map| map.contains_key(id))
}
