//! Session and turn state of one OpenCode 1.x session.
//!
//! Ports the fields of `OpenCodeSession` and the `Turn`, `Admission`, `SteerReceipt`, `Background`
//! and `Pending` types of `apps/engine-helper/src/engines/opencode/session.ts:16-24,74-96`. The TS
//! session compared objects by identity (`this.active === turn`, `a.statusCheck === check`); here
//! every turn, admission, steer receipt, background and lookup carries a serial number instead.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};

use goat2_contracts::{InputId, TurnItemStatus};
use goat2_engine_api::{Instructions, TurnOutcome};
use serde_json::Value;
use tokio::sync::watch;

use super::step_end::StepEnd;
use crate::seam::Settings;

/// A string-keyed map that iterates in insertion order (the JS `Map` the TS used; replacing a
/// value keeps its position).
#[derive(Debug)]
pub(super) struct Ordered<V> {
    entries: Vec<(String, V)>,
}

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<V> Ordered<V> {
    pub(super) fn get(&self, key: &str) -> Option<&V> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub(super) fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub(super) fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub(super) fn insert(&mut self, key: String, value: V) {
        match self.get_mut(&key) {
            Some(slot) => *slot = value,
            None => self.entries.push((key, value)),
        }
    }

    pub(super) fn remove(&mut self, key: &str) -> Option<V> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(index).1)
    }

    /// Keep only the values `keep` accepts, in order.
    pub(super) fn retain(&mut self, mut keep: impl FnMut(&V) -> bool) {
        self.entries.retain(|(_, value)| keep(value));
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn keys(&self) -> Vec<String> {
        self.entries.iter().map(|(k, _)| k.clone()).collect()
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|(_, v)| v)
    }
}

/// `session.ts:18` `Admission`: whether the latest prompt (turn start or steer) is known to have
/// reached OpenCode.
#[derive(Debug, Clone)]
pub(super) struct Admission {
    pub serial: u64,
    /// The `messageID` GOAT gave the prompt.
    pub id: String,
    pub accepted: bool,
    pub observed: bool,
    pub idle: bool,
    pub pending: bool,
    /// The idle status read in flight (`statusCheck`).
    pub status_check: Option<u64>,
}

/// `session.ts:19` `SteerReceipt`.
#[derive(Debug, Clone)]
pub(super) struct SteerReceipt {
    pub serial: u64,
    pub input_ids: Vec<InputId>,
    pub accepted: bool,
    pub ready: bool,
    pub observed: bool,
}

/// `session.ts:20` `OrderedUsage`: a step's usage and its native order.
#[derive(Debug, Clone)]
pub(super) struct OrderedUsage {
    pub usage: Value,
    pub order: u64,
}

/// A text delta that arrived before its part (`earlyDeltas` entries).
#[derive(Debug, Clone)]
pub(super) struct EarlyDelta {
    pub message_id: String,
    pub text: String,
}

/// Item ids a turn already completed; shared with detached children that complete on the turn
/// after it finished.
pub(super) type Emitted = Arc<Mutex<HashSet<String>>>;

/// Mark `id` emitted; false when it already was.
pub(super) fn first_emit(emitted: &Emitted, id: &str) -> bool {
    emitted
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(id.to_owned())
}

/// Whether an item with `id` already completed.
pub(super) fn is_emitted(emitted: &Emitted, id: &str) -> bool {
    emitted
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(id)
}

/// `session.ts:23` `Background`: native work GOAT did not start (a prompt from another client, a
/// detached child's wake), held until a turn or continuation takes it.
#[derive(Debug, Clone)]
pub(super) struct Background {
    pub serial: u64,
    pub key: String,
    pub prompt_id: String,
    pub prompt_ids: HashSet<String>,
    pub offered: bool,
    pub withdrawn: bool,
    pub events: Vec<(Value, usize)>,
    pub bytes: usize,
    pub settled: bool,
}

/// `session.ts:21` `Turn`.
#[derive(Debug)]
pub(super) struct Turn {
    pub serial: u64,
    pub id: String,
    pub settings: Settings,
    pub interrupted: bool,
    pub stop_pending: bool,
    pub stop_idle: bool,
    pub deferred: Option<Background>,
    pub reconciliation_failure: Option<String>,
    pub held_outcome: Option<TurnOutcome>,
    pub steers: Ordered<SteerReceipt>,
    pub prompt_ids: HashSet<String>,
    pub usage_owners: HashMap<String, bool>,
    /// How the steps of this turn ended, by part id.
    pub step_ends: HashMap<String, StepEnd>,
    pub usage_pending: HashMap<String, HashMap<String, OrderedUsage>>,
    pub usage_part_ids: HashSet<String>,
    pub usage_order: u64,
    pub last_usage: Option<OrderedUsage>,
    pub usage_lookup: Option<u64>,
    pub usage_lookup_done: bool,
    pub max_tokens: Option<u64>,
    /// The turn's `AbortController`: true once aborted, never reset.
    pub cancel: watch::Sender<bool>,
    pub admission: Admission,
    pub parts: Ordered<Value>,
    pub roles: HashMap<String, String>,
    pub emitted: Emitted,
    pub sent_text: HashMap<String, String>,
    pub early_deltas: HashMap<String, EarlyDelta>,
    pub early_delta_bytes: usize,
    pub reconciling: bool,
    pub admitted: bool,
    pub draining: bool,
    pub todos: Option<Vec<Value>>,
    pub overflow: bool,
    pub usage_limit_reset_at: Option<String>,
}

impl Turn {
    /// `session.ts:622-624` `newTurn`.
    pub(super) fn new(
        serial: u64,
        admission_serial: u64,
        engine_ref: &str,
        settings: Settings,
        prompt_id: String,
    ) -> Self {
        Self {
            serial,
            id: format!("{engine_ref}:attempt:{}", uuid::Uuid::new_v4()),
            settings,
            interrupted: false,
            stop_pending: false,
            stop_idle: false,
            deferred: None,
            reconciliation_failure: None,
            held_outcome: None,
            steers: Ordered::default(),
            prompt_ids: HashSet::from([prompt_id.clone()]),
            usage_owners: HashMap::new(),
            step_ends: HashMap::new(),
            usage_pending: HashMap::new(),
            usage_part_ids: HashSet::new(),
            usage_order: 0,
            last_usage: None,
            usage_lookup: None,
            usage_lookup_done: false,
            max_tokens: None,
            cancel: watch::channel(false).0,
            admission: Admission {
                serial: admission_serial,
                id: prompt_id,
                accepted: false,
                observed: false,
                idle: false,
                pending: true,
                status_check: None,
            },
            parts: Ordered::default(),
            roles: HashMap::new(),
            emitted: Arc::default(),
            sent_text: HashMap::new(),
            early_deltas: HashMap::new(),
            early_delta_bytes: 0,
            reconciling: false,
            admitted: false,
            draining: true,
            todos: None,
            overflow: false,
            usage_limit_reset_at: None,
        }
    }

    /// `turn.controller.abort()`.
    pub(super) fn abort(&self) {
        self.cancel.send_replace(true);
    }
}

/// An open request (`session.ts:22` `Pending`).
#[derive(Debug, Clone)]
pub(super) enum Pending {
    Permission {
        value: Value,
        is_screen: bool,
        non_cacheable: bool,
    },
    Question {
        value: Value,
    },
}

/// A completed `task` part whose child runs on after its turn (`detachedChildren` entries).
#[derive(Debug, Clone)]
pub(super) struct Detached {
    pub part: Value,
    pub turn_id: String,
    pub instance_id: String,
    pub emitted: Emitted,
}

/// Events waiting for a turn's admission or replay (`turn.queued`). Kept by turn serial so a
/// continuation's replay can run on after its turn finished, as the TS loop did.
#[derive(Debug, Default)]
pub(super) struct Queue {
    pub events: VecDeque<(Value, usize)>,
    pub bytes: usize,
}

/// The session-wide fields of `OpenCodeSession`.
#[derive(Debug)]
pub(super) struct Shared {
    pub closed: bool,
    pub starting: bool,
    pub uncertain: bool,
    pub first: bool,
    pub requests: Ordered<Pending>,
    pub child_sessions: HashSet<String>,
    pub child_policies: HashSet<String>,
    pub tasks: HashMap<String, Task>,
    /// By the id of the `task` part: one child can run for more than one call.
    pub detached_children: Ordered<Detached>,
    pub owned_messages: HashSet<String>,
    pub background: Option<Background>,
    pub session_requests: HashSet<String>,
    /// GOAT's instructions sent with every prompt; `withdraw_memory` replaces them.
    pub instructions: Option<Instructions>,
    pub config: Settings,
    pub queues: HashMap<u64, Queue>,
    serial: u64,
}

impl Shared {
    pub(super) fn new(first: bool, instructions: Option<Instructions>, config: Settings) -> Self {
        Self {
            closed: false,
            starting: false,
            uncertain: false,
            first,
            requests: Ordered::default(),
            child_sessions: HashSet::new(),
            child_policies: HashSet::new(),
            tasks: HashMap::new(),
            detached_children: Ordered::default(),
            owned_messages: HashSet::new(),
            background: None,
            session_requests: HashSet::new(),
            instructions,
            config,
            queues: HashMap::new(),
            serial: 0,
        }
    }

    /// A fresh serial for identity checks.
    pub(super) fn next(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    /// The detached `task` parts whose child is session `child`.
    pub(super) fn detached_parts(&self, child: &str) -> Vec<String> {
        let mut parts = self.detached_children.keys();
        parts.retain(|part| self.task_child(part) == Some(child));
        parts
    }

    /// The child session of a `task` part of this session.
    pub(super) fn task_child(&self, part_id: &str) -> Option<&str> {
        self.tasks.get(part_id)?.child.as_deref()
    }

    /// The `task` calls that still run in session `child`.
    pub(super) fn running_tasks(&mut self, child: &str) -> impl Iterator<Item = &mut Task> {
        self.tasks
            .values_mut()
            .filter(move |task| !task.ended && task.child.as_deref() == Some(child))
    }
}

/// Everything behind the session's lock. `active` is apart from the rest so a turn and the
/// session fields can be borrowed together.
#[derive(Debug)]
pub(super) struct State {
    pub active: Option<Turn>,
    pub s: Shared,
}

impl State {
    /// The active turn when it is the one with `serial` (`this.active === turn`).
    pub(super) fn turn(&mut self, serial: u64) -> Option<&mut Turn> {
        self.active.as_mut().filter(|turn| turn.serial == serial)
    }

    pub(super) fn is_active(&self, serial: u64) -> bool {
        self.active
            .as_ref()
            .is_some_and(|turn| turn.serial == serial)
    }
}

/// `session.ts:26-31` `messageId`: an OpenCode-ordered message id
/// (`msg_` + 12 hex digits of milliseconds and a counter + 28 random base62 characters).
pub(super) fn message_id() -> String {
    use rand::RngCore as _;
    static CLOCK: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    let counter = {
        let mut clock = CLOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        clock.1 = if clock.0 == now { clock.1 + 1 } else { 1 };
        clock.0 = now;
        clock.1
    };
    let time = (now.wrapping_mul(0x1000).wrapping_add(counter)) & 0xFFFF_FFFF_FFFF;
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut bytes = [0u8; 28];
    rand::rng().fill_bytes(&mut bytes);
    let tail: String = bytes
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
        .collect();
    format!("msg_{time:012x}{tail}")
}

/// `session.ts:32-35` `parsedModel`: `provider/model` with both sides non-empty.
pub(super) fn parsed_model(model: &str) -> Option<(String, String)> {
    let split = model.find('/')?;
    (split > 0 && split < model.len() - 1)
        .then(|| (model[..split].to_owned(), model[split + 1..].to_owned()))
}

/// A bus event's `type`.
pub(super) fn kind(event: &Value) -> &str {
    event.get("type").and_then(Value::as_str).unwrap_or("")
}

/// A bus event's `properties`.
pub(super) fn props(event: &Value) -> &Value {
    event.get("properties").unwrap_or(&Value::Null)
}

/// `value[key]` as a string.
pub(super) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// JavaScript truthiness of an optional JSON value.
pub(super) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `Buffer.byteLength(JSON.stringify(event))`.
pub(super) fn json_bytes(event: &Value) -> usize {
    serde_json::to_string(event).map_or(0, |encoded| encoded.len())
}

/// The child session a `task` tool part names (`state.metadata.sessionId`).
pub(super) fn task_child(part: &Value) -> Option<&str> {
    part.get("state")
        .and_then(|state| state.get("metadata"))
        .and_then(|metadata| metadata.get("sessionId"))
        .and_then(Value::as_str)
}

/// A `tool` part whose tool is `task` (any case).
pub(super) fn is_task_tool(part: &Value) -> bool {
    text(part, "type") == Some("tool")
        && text(part, "tool").is_some_and(|tool| tool.to_lowercase() == "task")
}

/// What the session knows of one `task` part, by part id: the id every report of its subagent
/// carries, since the child session is named only once the part runs.
#[derive(Debug, Clone, Default)]
pub(super) struct Task {
    pub child: Option<String>,
    /// Its last report went out. OpenCode may write the part again (it marks old outputs
    /// compacted), which must not start the subagent over.
    pub ended: bool,
    /// How its child ended while the call still ran. The call can turn out to have moved to the
    /// background after that, and then no other end follows.
    pub child_end: Option<TurnItemStatus>,
}
