//! Whether the host has started on a person's bot message, or still keeps it in the queue
//! (packages/client-runtime/src/goatBot/rows.ts, "unaccepted").
//!
//! The queue rules are those of [ThreadControlFoldProjector]. This module only remembers which
//! messages a person sent and names the state of each.

use std::collections::{HashSet, VecDeque};

use serde_json::{Map, Value};

use crate::domains::bot_session::types::{
    BotMessageDelivery, BotMessageDeliveryState, BotSessionDomainError,
};
use crate::feed_projection::turn_items::resolve_input_attribution;
use crate::thread_control::ThreadControlFoldProjector;

/// Most messages remembered for one chat. The oldest settled ones go first.
const MAX_TRACKED_MESSAGES: usize = 512;
/// Most recent queue lines kept for one chat, to join its live lines with a page.
const MAX_RECENT_LINES: usize = 1_024;

/// The fields of a line the queue rules read. Message texts and tool output stay out, so a tracker
/// stays small whatever the chat holds.
const LINE_FIELDS: [&str; 17] = [
    "seq",
    "type",
    "at",
    "inputId",
    "runId",
    "inputIds",
    "requestId",
    "as",
    "outcome",
    "mode",
    "startsRun",
    "cancelled",
    "from",
    "clientRequestId",
    "createdBy",
    "creationSource",
    "senderThreadId",
];
const FOLD_INPUT_FIELDS: [&str; 6] = [
    "inputId",
    "mode",
    "source",
    "createdBy",
    "creationSource",
    "senderThreadId",
];
const FOLD_INPUT_LISTS: [&str; 3] = ["queuedInputs", "steeredInputs", "pendingSteers"];
const FOLD_FIELDS: [&str; 4] = [
    "activeRunId",
    "activeRunInputIds",
    "activeRunReachedEngine",
    "startingInputIds",
];

type Object = Map<String, Value>;

fn text<'a>(object: &'a Object, key: &str) -> Option<&'a str> {
    let value = object.get(key)?.as_str()?.trim();
    (!value.is_empty()).then_some(value)
}

fn pick(object: &Object, keys: &[&str]) -> Object {
    keys.iter()
        .filter_map(|key| Some(((*key).to_owned(), object.get(*key)?.clone())))
        .collect()
}

/// A line of input.accepted (from) or an input of a checkpoint's fold (source).
fn is_from_person(input: &Object) -> bool {
    let source = input.get("source").or_else(|| input.get("from"));
    let kind = source.and_then(|s| s.get("kind")).and_then(Value::as_str);
    resolve_input_attribution(
        kind,
        text(input, "createdBy"),
        text(input, "creationSource"),
        text(input, "senderThreadId"),
    )
    .1
}

fn input_objects(list: Option<&Value>) -> impl Iterator<Item = &Object> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

fn slim_inputs(list: Option<&Value>) -> Value {
    input_objects(list)
        .map(|input| Value::Object(pick(input, &FOLD_INPUT_FIELDS)))
        .collect()
}

/// The part of a line the queue rules read; None for a line they do not know.
fn slim_line(line: &Object) -> Option<Object> {
    Some(match text(line, "type").unwrap_or_default() {
        "checkpoint" => {
            let mut slim = pick(line, &["seq", "type"]);
            let fold = line.get("fold").and_then(Value::as_object)?;
            slim.insert("fold".to_owned(), slim_fold(fold));
            slim
        }
        "input.accepted" | "input.changed" | "input.delivered" | "input.steering"
        | "input.steer_read" | "request.resolved" | "run.started" | "run.accepted"
        | "run.finished" => pick(line, &LINE_FIELDS),
        // Only proves that the run reached its engine.
        "item.completed" => pick(line, &["seq", "type", "runId"]),
        _ => return None,
    })
}

fn seq_of(line: &Object) -> Option<u64> {
    line.get("seq").and_then(Value::as_u64)
}

fn slim_fold(fold: &Object) -> Value {
    let mut slim = pick(fold, &FOLD_FIELDS);
    for key in FOLD_INPUT_LISTS {
        slim.insert(key.to_owned(), slim_inputs(fold.get(key)));
    }
    let held = input_objects(fold.get("heldInputs")).map(|group| {
        let mut slim = pick(group, &["requestId", "runId"]);
        slim.insert("inputs".to_owned(), slim_inputs(group.get("inputs")));
        Value::Object(slim)
    });
    slim.insert("heldInputs".to_owned(), held.collect());
    Value::Object(slim)
}

#[derive(Debug, Clone)]
struct TrackedMessage {
    input_id: String,
    client_request_id: Option<String>,
    refused: bool,
}

/// The delivery state of the messages of one chat, from its log lines.
#[derive(Debug, Clone, Default)]
pub(super) struct MessageDeliveryTracker {
    queue: ThreadControlFoldProjector,
    messages: Vec<TrackedMessage>,
    last_seq: Option<u64>,
    /// The newest lines the queue rules read, to rebuild the chat when a page brings older ones.
    recent: VecDeque<Object>,
}

impl MessageDeliveryTracker {
    /// Rebuilds the chat from its own recent lines and those of a page.
    pub(super) fn join(&mut self, page: Self) -> Result<(), BotSessionDomainError> {
        // The page goes first: of two lines with one seq, the host's fold comes last.
        let mut lines: Vec<Object> = page.recent.into_iter().collect();
        lines.extend(std::mem::take(&mut self.recent));
        lines.sort_by_key(seq_of);
        *self = Self::default();
        lines.iter().try_for_each(|line| self.apply_line(line))
    }

    fn remember(&mut self, line: Object) {
        let repeats_run = |last: &Object| {
            text(last, "type") == Some("item.completed")
                && text(&line, "type") == Some("item.completed")
                && last.get("runId") == line.get("runId")
        };
        if self.recent.back().is_some_and(repeats_run) {
            return;
        }
        self.recent.push_back(line);
        if self.recent.len() > MAX_RECENT_LINES {
            self.recent.pop_front();
        }
    }

    fn track(&mut self, input: &Object) {
        let Some(input_id) = text(input, "inputId") else {
            return;
        };
        let client_request_id = text(input, "clientRequestId").map(str::to_owned);
        if let Some(known) = self.messages.iter_mut().find(|m| m.input_id == input_id) {
            known.client_request_id = client_request_id.or(known.client_request_id.take());
        } else if is_from_person(input) {
            self.messages.push(TrackedMessage {
                input_id: input_id.to_owned(),
                client_request_id,
                refused: false,
            });
        }
    }

    fn track_fold(&mut self, fold: &Object) {
        for group in input_objects(fold.get("heldInputs")) {
            input_objects(group.get("inputs")).for_each(|input| self.track(input));
        }
        for key in ["steeredInputs", "pendingSteers", "queuedInputs"] {
            input_objects(fold.get(key)).for_each(|input| self.track(input));
        }
    }

    /// Applies one log line. A line older than the newest one seen changes nothing.
    pub(super) fn apply_line(&mut self, line: &Object) -> Result<(), BotSessionDomainError> {
        let kind = text(line, "type").unwrap_or_default();
        if let Some(seq) = seq_of(line) {
            // thread_caught_up brings the fold of the last line itself.
            let known = |last| seq < last || (seq == last && kind != "checkpoint");
            if self.last_seq.is_some_and(known) {
                return Ok(());
            }
            self.last_seq = Some(seq);
        }
        let Some(slim) = slim_line(line) else {
            return Ok(());
        };
        let input_id = text(&slim, "inputId");
        let mut waited = HashSet::new();
        match kind {
            "checkpoint" => {
                waited = self.waiting();
                if let Some(fold) = slim.get("fold").and_then(Value::as_object) {
                    for input_id in fold
                        .get("activeRunInputIds")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        waited.remove(input_id);
                    }
                    self.track_fold(fold);
                }
            }
            "input.accepted" => self.track(&slim),
            "input.changed" if slim.get("cancelled").and_then(Value::as_bool) == Some(true) => {
                self.messages
                    .retain(|m| Some(m.input_id.as_str()) != input_id);
            }
            "input.delivered" => {
                let refused = text(&slim, "outcome") == Some("refused");
                for message in &mut self.messages {
                    if Some(message.input_id.as_str()) == input_id {
                        message.refused = refused;
                    }
                }
            }
            // Dropping an unconfirmed send takes its messages out of the queue for good.
            "request.resolved" if text(&slim, "outcome") != Some("resend") => {
                self.forget_held(text(&slim, "requestId"));
            }
            _ => {}
        }
        let slim = Value::Object(slim);
        self.queue
            .apply_event_json(&slim.to_string())
            .map_err(|error| BotSessionDomainError::InvalidState {
                reason: format!("message queue: {error}"),
            })?;
        if let Value::Object(slim) = slim {
            self.remember(slim);
        }
        if !waited.is_empty() {
            // Such a message left the queue in lines this client missed. Whether it was sent,
            // cancelled or refused is unknown, so it is not listed until those lines arrive.
            let waits = self.waiting();
            self.messages
                .retain(|m| !waited.contains(&m.input_id) || waits.contains(&m.input_id));
        }
        self.trim();
        Ok(())
    }

    /// Replaces the queue with the host's own fold as of its cursor (thread_caught_up).
    pub(super) fn apply_caught_up(&mut self, frame: &Object) -> Result<(), BotSessionDomainError> {
        let seq = frame.get("cursor").and_then(|cursor| cursor.get("seq"));
        let mut line = pick(frame, &["fold"]);
        line.insert("type".to_owned(), "checkpoint".into());
        if let Some(seq) = seq {
            line.insert("seq".to_owned(), seq.clone());
        }
        self.apply_line(&line)
    }

    /// Every message the queue still holds, in whatever way.
    fn waiting(&self) -> HashSet<String> {
        let snapshot = self.queue.snapshot();
        let held = snapshot
            .open_resend_items
            .into_iter()
            .flat_map(|item| item.held_inputs);
        snapshot
            .visible_queued_inputs
            .into_iter()
            .chain(snapshot.starting_inputs)
            .chain(snapshot.pending_steers)
            .chain(held)
            .map(|input| input.input_id)
            .collect()
    }

    fn forget_held(&mut self, request_id: Option<&str>) {
        let held: HashSet<String> = self
            .queue
            .snapshot()
            .open_resend_items
            .into_iter()
            .filter(|item| Some(item.request_id.as_str()) == request_id)
            .flat_map(|item| item.held_inputs)
            .map(|input| input.input_id)
            .collect();
        self.messages.retain(|m| !held.contains(&m.input_id));
    }

    fn trim(&mut self) {
        let mut excess = self.messages.len().saturating_sub(MAX_TRACKED_MESSAGES);
        if excess == 0 {
            return;
        }
        let settled: HashSet<String> = self
            .project()
            .into_iter()
            .filter(|m| m.state == BotMessageDeliveryState::Sent)
            .map(|m| m.input_id)
            .collect();
        self.messages.retain(|m| {
            let drop = excess > 0 && settled.contains(&m.input_id);
            excess -= usize::from(drop);
            !drop
        });
    }

    /// The person's messages in the order the host took them.
    pub(super) fn project(&self) -> Vec<BotMessageDelivery> {
        let snapshot = self.queue.snapshot();
        // A steer the engine has not taken yet waits like a queued message. A message that starts
        // the next run right away never shows as queued.
        let queued: HashSet<&str> = snapshot
            .visible_queued_inputs
            .iter()
            .chain(&snapshot.pending_steers)
            .map(|input| input.input_id.as_str())
            .collect();
        let unconfirmed: HashSet<&str> = snapshot
            .open_resend_items
            .iter()
            .flat_map(|item| &item.held_inputs)
            .map(|input| input.input_id.as_str())
            .collect();
        self.messages
            .iter()
            .map(|message| {
                let id = message.input_id.as_str();
                let state = if message.refused {
                    BotMessageDeliveryState::Refused
                } else if unconfirmed.contains(id) {
                    BotMessageDeliveryState::Unconfirmed
                } else if queued.contains(id) {
                    BotMessageDeliveryState::Queued
                } else {
                    BotMessageDeliveryState::Sent
                };
                BotMessageDelivery {
                    input_id: message.input_id.clone(),
                    client_request_id: message.client_request_id.clone(),
                    state,
                }
            })
            .collect()
    }
}
