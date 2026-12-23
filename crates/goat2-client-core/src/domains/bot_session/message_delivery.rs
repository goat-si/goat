// Parity-Pair: packages/goat2-client/runtime/goatBot/rows.ts
//! Whether the host has started on a person's bot message, or still keeps it in the queue
//! (packages/client-runtime/src/goatBot/rows.ts, "unaccepted").
//!
//! The queue rules are those of [ThreadControlFoldProjector]. This module only remembers which
//! messages a person sent and names the state of each.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Map, Value, json};

use crate::domains::bot_session::types::{
    BotMessageDelivery, BotMessageDeliveryState, BotSessionDomainError,
};
use crate::feed_projection::turn_items::resolve_input_attribution;
use crate::thread_control::ThreadControlFoldProjector;

/// Most messages remembered for one chat. The oldest settled ones go first.
const MAX_TRACKED_MESSAGES: usize = 512;
/// Most ranges of seen line numbers kept for one chat. A forgotten one counts as missing lines.
const MAX_SEEN_RANGES: usize = 256;
/// Most recent queue lines kept for one chat, to join them with a page. Older ones are folded into
/// one state, which a page no longer changes.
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

fn ids(list: Option<&Value>) -> Vec<&str> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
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
        // A resend request holds the messages of a run that never reached its engine. Any other one
        // proves that the run did.
        "request.opened" => pick(line, &["seq", "type", "requestId", "runId", "kind"]),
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
    let open = input_objects(fold.get("openRequests"));
    let open = open.map(|request| Value::Object(pick(request, &["requestId", "runId", "kind"])));
    slim.insert("openRequests".to_owned(), open.collect());
    Value::Object(slim)
}

#[derive(Debug, Clone)]
struct TrackedMessage {
    input_id: String,
    client_request_id: Option<String>,
    refused: bool,
    /// The engine answered for this message, so no later line changes its state.
    answered: bool,
    /// Lines are missing and the queue rules no longer hold this unanswered message.
    out_of_queue: bool,
    /// It waited when those lines went missing, so its state now is unknown.
    unlisted: bool,
}

/// What the lines say up to one point.
#[derive(Debug, Clone, Default)]
struct ChatState {
    queue: ThreadControlFoldProjector,
    messages: Vec<TrackedMessage>,
    last_seq: Option<u64>,
}

impl ChatState {
    fn track(&mut self, input: &Object) {
        let Some(input_id) = text(input, "inputId") else {
            return;
        };
        let client_request_id = text(input, "clientRequestId").map(str::to_owned);
        if let Some(known) = self.messages.iter_mut().find(|m| m.input_id == input_id) {
            known.client_request_id = client_request_id.or(known.client_request_id.take());
            known.out_of_queue = false;
            known.unlisted = false;
        } else if is_from_person(input) {
            self.messages.push(TrackedMessage {
                input_id: input_id.to_owned(),
                client_request_id,
                refused: false,
                answered: false,
                out_of_queue: false,
                unlisted: false,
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

    fn apply_to_queue(&mut self, event: &Value) -> Result<(), BotSessionDomainError> {
        self.queue
            .apply_event_json(&event.to_string())
            .map_err(|error| BotSessionDomainError::InvalidState {
                reason: format!("message queue: {error}"),
            })
    }

    /// Lines are missing before the next one. A message that waited may have been sent, cancelled
    /// or refused in them, so it is not listed until a line or a fold names it again. One that went
    /// into a turn stays sent.
    fn cross_gap(&mut self) -> Result<(), BotSessionDomainError> {
        let waited = self.waiting();
        for message in &mut self.messages {
            message.out_of_queue |= !message.answered;
            message.unlisted |= waited.contains(&message.input_id);
        }
        self.apply_to_queue(&json!({"type": "checkpoint", "fold": {}}))
    }

    /// A line names a message the queue rules lost at a gap: it was still waiting then.
    fn recall(&mut self, input_id: &str) -> Result<(), BotSessionDomainError> {
        let lost = self
            .messages
            .iter_mut()
            .find(|m| m.input_id == input_id && m.out_of_queue);
        if let Some(message) = lost {
            message.out_of_queue = false;
            message.unlisted = false;
            self.apply_to_queue(&json!({"type": "input.accepted", "inputId": input_id}))?;
        }
        Ok(())
    }

    fn apply(&mut self, line: &Object, after_gap: bool) -> Result<(), BotSessionDomainError> {
        if after_gap {
            self.cross_gap()?;
        }
        self.last_seq = seq_of(line).or(self.last_seq);
        let input_id = text(line, "inputId");
        let kind = text(line, "type").unwrap_or_default();
        let named = match kind {
            "input.changed" | "input.steering" | "input.delivered" => {
                input_id.into_iter().collect()
            }
            "run.started" => ids(line.get("inputIds")),
            _ => Vec::new(),
        };
        for id in named {
            self.recall(id)?;
        }
        let mut waited = HashSet::new();
        match kind {
            "checkpoint" => {
                waited = self.waiting();
                if let Some(fold) = line.get("fold").and_then(Value::as_object) {
                    self.track_fold(fold);
                    let running = ids(fold.get("activeRunInputIds"));
                    for message in &mut self.messages {
                        if running.contains(&message.input_id.as_str()) {
                            waited.remove(&message.input_id);
                            message.unlisted = false;
                        }
                    }
                }
            }
            "input.accepted" => self.track(line),
            "input.changed" if line.get("cancelled").and_then(Value::as_bool) == Some(true) => {
                self.messages
                    .retain(|m| Some(m.input_id.as_str()) != input_id);
            }
            "input.delivered" => {
                let outcome = text(line, "outcome");
                for message in &mut self.messages {
                    if Some(message.input_id.as_str()) == input_id {
                        message.refused = outcome == Some("refused");
                        message.answered = matches!(outcome, Some("accepted" | "refused"));
                    }
                }
            }
            // Dropping an unconfirmed send takes its messages out of the queue for good.
            "request.resolved" if text(line, "outcome") != Some("resend") => {
                self.forget_held(text(line, "requestId"));
            }
            _ => {}
        }
        self.apply_to_queue(&Value::Object(line.clone()))?;
        if !waited.is_empty() {
            // The host's own queue no longer holds these, so lines about them are missing.
            let waits = self.waiting();
            for message in &mut self.messages {
                if waited.contains(&message.input_id) && !waits.contains(&message.input_id) {
                    message.out_of_queue = true;
                    message.unlisted = true;
                }
            }
        }
        self.trim();
        Ok(())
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
        let open: HashSet<String> = self
            .project()
            .into_iter()
            .filter(|m| m.state != BotMessageDeliveryState::Sent)
            .map(|m| m.input_id)
            .collect();
        self.messages.retain(|m| {
            let drop = excess > 0 && !open.contains(&m.input_id);
            excess -= usize::from(drop);
            !drop
        });
    }

    fn project(&self) -> Vec<BotMessageDelivery> {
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
            .filter(|message| !message.unlisted)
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

/// The line numbers a client has seen, as ascending ranges that do not touch.
#[derive(Debug, Clone, Default)]
struct SeenLines(Vec<(u64, u64)>);

impl SeenLines {
    fn newest(&self) -> Option<u64> {
        self.0.last().map(|(_, last)| *last)
    }

    fn add(&mut self, seqs: impl IntoIterator<Item = u64>) {
        self.0.extend(seqs.into_iter().map(|seq| (seq, seq)));
        self.0.sort_unstable();
        self.0.dedup_by(|next, range| {
            let touches = next.0 <= range.1.saturating_add(1);
            if touches {
                range.1 = range.1.max(next.1);
            }
            touches
        });
        let excess = self.0.len().saturating_sub(MAX_SEEN_RANGES);
        self.0.drain(..excess);
    }

    fn gap_between(&self, earlier: Option<u64>, later: Option<u64>) -> bool {
        let (Some(earlier), Some(later)) = (earlier, later) else {
            return false;
        };
        !self
            .0
            .iter()
            .any(|(first, last)| *first <= earlier && later <= *last)
    }
}

/// The delivery state of the messages of one chat, from its log lines and pages.
#[derive(Debug, Clone, Default)]
pub(super) struct MessageDeliveryTracker {
    state: ChatState,
    /// The state before the lines in recent, to rebuild the chat when a page brings missing ones.
    base: ChatState,
    recent: VecDeque<Object>,
    seen: SeenLines,
    epoch: Option<String>,
}

impl MessageDeliveryTracker {
    /// Applies one live log line. A line older than the newest one seen changes nothing.
    pub(super) fn apply_line(&mut self, line: &Object) -> Result<(), BotSessionDomainError> {
        if let Some(seq) = seq_of(line) {
            // thread_caught_up brings the fold of the last line itself.
            let is_fold = text(line, "type") == Some("checkpoint");
            let known = |newest| seq < newest || (seq == newest && !is_fold);
            if self.seen.newest().is_some_and(known) {
                return Ok(());
            }
            self.seen.add([seq]);
        }
        slim_line(line).map_or(Ok(()), |slim| self.record(slim))
    }

    /// Takes the host's own queue as of its cursor (thread_caught_up).
    pub(super) fn apply_caught_up(&mut self, frame: &Object) -> Result<(), BotSessionDomainError> {
        let cursor = frame.get("cursor").and_then(Value::as_object);
        let epoch = cursor.and_then(|cursor| text(cursor, "epoch"));
        if epoch.is_some() && self.epoch.as_deref() != epoch {
            if self.epoch.is_some() {
                // Another epoch is another log.
                *self = Self::default();
            }
            self.epoch = epoch.map(str::to_owned);
        }
        let mut line = pick(frame, &["fold"]);
        line.insert("type".to_owned(), "checkpoint".into());
        if let Some(seq) = cursor.and_then(|cursor| cursor.get("seq")) {
            line.insert("seq".to_owned(), seq.clone());
        }
        self.apply_line(&line)
    }

    /// Joins the lines of a page and rebuilds the chat from them and its own recent ones.
    pub(super) fn join_page(&mut self, page: &[Value]) -> Result<(), BotSessionDomainError> {
        let page: Vec<&Object> = page.iter().filter_map(Value::as_object).collect();
        if page.is_empty() {
            return Ok(());
        }
        let mut lines: Vec<Object> = page.iter().copied().filter_map(slim_line).collect();
        if self.is_of_another_log(&lines) {
            *self = Self::default();
        }
        self.seen.add(page.into_iter().filter_map(seq_of));
        // The page goes first: of two lines with one number, the host's fold comes last.
        lines.extend(std::mem::take(&mut self.recent));
        lines.sort_by_key(seq_of);
        self.state = self.base.clone();
        lines.into_iter().try_for_each(|line| self.record(line))
    }

    /// True when a page holds another line under a number this chat already has: the log was
    /// replaced. A page does not name its epoch.
    fn is_of_another_log(&self, page: &[Object]) -> bool {
        let is_line = |line: &&Object| text(line, "type") != Some("checkpoint");
        let own: HashMap<u64, &Object> = self
            .recent
            .iter()
            .filter(is_line)
            .filter_map(|line| Some((seq_of(line)?, line)))
            .collect();
        page.iter().filter(is_line).any(|line| {
            seq_of(line)
                .and_then(|seq| own.get(&seq))
                .is_some_and(|known| *known != line)
        })
    }

    fn record(&mut self, line: Object) -> Result<(), BotSessionDomainError> {
        let seq = seq_of(&line);
        let is_fold = text(&line, "type") == Some("checkpoint");
        if seq.is_some() && (seq < self.state.last_seq || (seq == self.state.last_seq && !is_fold))
        {
            return Ok(());
        }
        let after_gap = self.seen.gap_between(self.state.last_seq, seq);
        let repeats_run = self.recent.back().is_some_and(|last| {
            text(last, "type") == Some("item.completed")
                && text(&line, "type") == Some("item.completed")
                && last.get("runId") == line.get("runId")
        });
        if repeats_run && !after_gap {
            self.state.last_seq = seq.or(self.state.last_seq);
            return Ok(());
        }
        self.state.apply(&line, after_gap)?;
        self.recent.push_back(line);
        if self.recent.len() > MAX_RECENT_LINES {
            for line in self.recent.drain(..MAX_RECENT_LINES / 2) {
                let after_gap = self.seen.gap_between(self.base.last_seq, seq_of(&line));
                self.base.apply(&line, after_gap)?;
            }
        }
        Ok(())
    }

    /// The person's messages in the order the host took them.
    pub(super) fn project(&self) -> Vec<BotMessageDelivery> {
        self.state.project()
    }
}
