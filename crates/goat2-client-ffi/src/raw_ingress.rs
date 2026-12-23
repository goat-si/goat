//! Raw frame ingress (Part 12 P12-9): the phone's socket reader hands every host frame, as the text it read, to
//! [crate::ClientCoreEngine::classify_and_ingest_raw], which decides with one JSON decode whether the frame stays in
//! Rust, goes on to JavaScript, or both. Swift and Kotlin never parse a frame.
//!
//! Rules, in order:
//! 1. No subscription routed ([crate::ClientCoreEngine::route_subscription]): `Passthrough`, nothing decoded.
//! 2. One serde pass reads `type` and `subId` and keeps every other field as a raw span. Not a JSON object with a
//!    string `type`: `Passthrough` (JavaScript reports it as it does today).
//! 3. [never_taken] types (the handshake, SchemaBinary negotiation, status, keepalive, command answers, errors and the
//!    host's pushes) and every type outside [TAKEN_TYPES]: `Passthrough`, whatever subscription they name.
//! 4. A `subId` with no route: `Passthrough`.
//! 5. A routed frame decodes its spans. A field missing or of the wrong type: `Passthrough`, counted as rejected.
//! 6. The frame applies to the routed scope only when its `machine.nodeId` (absent for the connected host) is the
//!    scope's machine and the scope takes its `threadId`; anything the core ignores is `Passthrough`, so no frame is
//!    lost. Taken log, reset and cursor frames are `ConsumedAndPassthrough`, because JavaScript still builds the
//!    thread's structure from them.
//! 7. Item text has one owner (see [ItemOwners]). A `text_append` of an item Rust saw start (offset 0 or a replace,
//!    after the route) is Rust's: `Consumed`, and a reducer resync also returns the `resync_item` frame to send. An
//!    item whose first frame after the route lands mid-stream started before the route, so JavaScript holds its
//!    beginning: it stays JavaScript's (`Passthrough`, not applied) until it ends, and JavaScript repairs its own gaps.
//!
//! The engine applies these rules only while its change drainer is subscribed (`ClientCoreEngine::subscribe`): the
//! drainer is the surface that draws the text Rust keeps from JavaScript.

use crate::records::{RawIngestAction, RawIngestDecision, ResyncRequest};
use goat2_client_core::{
    AppendOutcome, ClientCore, CursorOutcome, LogEvent, StreamKind, StreamScope, TextAppendInput,
    ThreadCursor,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::BTreeSet;

/// Items JavaScript owns (they started before their subscription was routed) are held at most this many at once.
/// While the set is full Rust takes no new item: every frame of an item Rust does not already hold passes on.
pub const MAX_JS_ITEMS: usize = 4096;

/// Items whose text stays with JavaScript, by (scope, source thread, item id). An entry goes when its item ends
/// (`item.completed` of the newest run), when its thread's newest run finishes or the thread resets, and with its scope:
/// the points where JavaScript drops the item's live text too (`threadProjection.ts`, a late finish or an older run's
/// completion keeps it).
#[derive(Debug, Default)]
pub(crate) struct ItemOwners {
    js: BTreeSet<(StreamScope, String, String)>,
}

impl ItemOwners {
    fn is_js(&self, scope: &StreamScope, thread: &str, item: &str) -> bool {
        // Tuple keys of owned strings: build the probe once per lookup.
        self.js
            .contains(&(scope.clone(), thread.to_owned(), item.to_owned()))
    }

    fn give_js(&mut self, scope: &StreamScope, thread: &str, item: &str) {
        if self.js.len() < MAX_JS_ITEMS {
            self.js
                .insert((scope.clone(), thread.to_owned(), item.to_owned()));
        }
    }

    fn full(&self) -> bool {
        self.js.len() >= MAX_JS_ITEMS
    }

    fn item_ended(&mut self, scope: &StreamScope, thread: &str, item: &str) {
        self.js
            .remove(&(scope.clone(), thread.to_owned(), item.to_owned()));
    }

    fn thread_ended(&mut self, scope: &StreamScope, thread: &str) {
        self.js
            .retain(|(held, source, _)| !(held == scope && source == thread));
    }

    /// Forget the items of scopes no longer held.
    pub(crate) fn retain_scopes(&mut self, held: impl Fn(&StreamScope) -> bool) {
        self.js.retain(|(scope, _, _)| held(scope));
    }

    pub(crate) fn len(&self) -> usize {
        self.js.len()
    }
}

/// Frame types never taken, checked before any route lookup: the handshake and the SchemaBinary grant
/// (`transport_negotiated`, and every other `transport_*` name, `transport_grant` included), host status and
/// keepalive, command answers and errors, and the host's pushes.
pub const NEVER_TAKEN_TYPES: [&str; 14] = [
    "phone_hello",
    "host_status",
    "ping",
    "client_pong",
    "command_result",
    "error",
    "phone_alert",
    "push_seal_key",
    "computer_use_state",
    "appearance_updated",
    "live_view_control_changed",
    "notification_dismissed",
    "transport_negotiated",
    "transport_grant",
];

/// The only frame types a route can take.
pub const TAKEN_TYPES: [&str; 5] = [
    "text_append",
    "thread_event",
    "thread_event_batch",
    "thread_reset",
    "thread_caught_up",
];

/// True for a type that always goes to JavaScript untouched.
pub fn never_taken(kind: &str) -> bool {
    kind.starts_with("transport_") || NEVER_TAKEN_TYPES.contains(&kind)
}

/// The first pass: `type` and `subId`, every other field the ingress may read kept as its raw span.
#[derive(Deserialize)]
pub(crate) struct Head<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(rename = "subId", borrow, default)]
    sub_id: Option<Cow<'a, str>>,
    #[serde(rename = "threadId", borrow, default)]
    thread_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    machine: Option<&'a RawValue>,
    #[serde(rename = "itemId", borrow, default)]
    item_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    offset: Option<&'a RawValue>,
    #[serde(borrow, default)]
    text: Option<&'a RawValue>,
    #[serde(borrow, default)]
    replace: Option<&'a RawValue>,
    #[serde(rename = "streamKind", borrow, default)]
    stream_kind: Option<&'a RawValue>,
    #[serde(borrow, default)]
    line: Option<&'a RawValue>,
    #[serde(borrow, default)]
    lines: Option<&'a RawValue>,
    #[serde(borrow, default)]
    epoch: Option<&'a RawValue>,
    #[serde(borrow, default)]
    cursor: Option<&'a RawValue>,
}

impl<'a> Head<'a> {
    /// The head of a frame, or `None` when it is not a JSON object with a string `type`.
    pub(crate) fn parse(raw: &'a str) -> Option<Self> {
        // serde also reads a struct from a JSON array, by position; a host frame is always an object.
        if !raw.trim_start().starts_with('{') {
            return None;
        }
        serde_json::from_str(raw).ok()
    }

    /// The subscription a routable frame names: `None` for a type no route takes.
    pub(crate) fn routable_sub_id(&self) -> Option<&str> {
        let kind = self.kind.as_ref();
        if never_taken(kind) || !TAKEN_TYPES.contains(&kind) {
            return None;
        }
        self.sub_id.as_deref()
    }

    /// The typed frame, or `None` when a field it needs is missing or malformed.
    pub(crate) fn decode(&self) -> Option<RoutedFrame> {
        let thread_id: String = field(self.thread_id)?;
        let machine = match self.machine {
            None => None,
            Some(raw) => Some(serde_json::from_str::<RawMachine>(raw.get()).ok()?.node_id),
        };
        let body = match self.kind.as_ref() {
            "text_append" => Body::Append(TextAppendInput {
                source_thread: thread_id.clone(),
                item_id: field(self.item_id)?,
                offset: field(self.offset)?,
                text: field(self.text)?,
                replace: optional::<bool>(self.replace)?.unwrap_or(false),
                stream_kind: optional::<String>(self.stream_kind)?
                    .map(|name| StreamKind::from_wire(&name)),
            }),
            "thread_event" => {
                let line: RawLine<'_> = serde_json::from_str(self.line?.get()).ok()?;
                Body::Lines(vec![line.event()?])
            }
            "thread_event_batch" => {
                let lines: Vec<RawLine<'_>> = serde_json::from_str(self.lines?.get()).ok()?;
                Body::Lines(lines.iter().map(RawLine::event).collect::<Option<_>>()?)
            }
            "thread_reset" => Body::Reset {
                epoch: field(self.epoch)?,
            },
            "thread_caught_up" => Body::CaughtUp(field::<RawCursor>(self.cursor)?.into()),
            _ => return None,
        };
        Some(RoutedFrame {
            thread_id,
            machine,
            body,
        })
    }
}

/// A required field.
fn field<T: for<'de> Deserialize<'de>>(raw: Option<&RawValue>) -> Option<T> {
    serde_json::from_str(raw?.get()).ok()
}

/// An optional field: `Some(None)` when absent or `null`, `None` when present and malformed.
fn optional<T: for<'de> Deserialize<'de>>(raw: Option<&RawValue>) -> Option<Option<T>> {
    match raw {
        None => Some(None),
        Some(raw) => serde_json::from_str(raw.get()).ok(),
    }
}

#[derive(Deserialize)]
struct RawMachine {
    #[serde(rename = "nodeId")]
    node_id: String,
}

#[derive(Deserialize)]
struct RawCursor {
    epoch: String,
    seq: u64,
}

impl From<RawCursor> for ThreadCursor {
    fn from(cursor: RawCursor) -> Self {
        Self {
            epoch: cursor.epoch,
            seq: cursor.seq,
        }
    }
}

/// One log line, as far as the reducer reads it (`LogLine` in `HostFrame`).
#[derive(Deserialize)]
struct RawLine<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    seq: u64,
    #[serde(rename = "runId", borrow, default)]
    run_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    item: Option<&'a RawValue>,
    #[serde(borrow, default)]
    blob: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawItem<'a> {
    id: String,
    #[serde(borrow, default)]
    output: Option<&'a RawValue>,
}

impl RawLine<'_> {
    fn event(&self) -> Option<LogEvent> {
        let seq = self.seq;
        Some(match self.kind.as_ref() {
            "run.started" => LogEvent::RunStarted {
                seq,
                run_id: field(self.run_id)?,
            },
            "item.completed" => {
                let item: RawItem<'_> = serde_json::from_str(self.item?.get()).ok()?;
                // threadSync.ts outputPersisted: the item carries its output as a string, or the line has a blob.
                let output_persisted = item
                    .output
                    .is_some_and(|output| output.get().trim_start().starts_with('"'))
                    || self.blob.is_some();
                LogEvent::ItemCompleted {
                    seq,
                    run_id: field(self.run_id)?,
                    item_id: item.id,
                    output_persisted,
                }
            }
            "run.finished" => LogEvent::RunFinished {
                seq,
                run_id: field(self.run_id)?,
            },
            _ => LogEvent::Other { seq },
        })
    }
}

/// A routed frame, decoded.
#[derive(Debug)]
pub(crate) struct RoutedFrame {
    thread_id: String,
    machine: Option<String>,
    body: Body,
}

#[derive(Debug)]
enum Body {
    Append(TextAppendInput),
    Lines(Vec<LogEvent>),
    Reset { epoch: String },
    CaughtUp(ThreadCursor),
}

/// The `resync_item` client frame (`packages/goat2-client/src/wire.ts`).
#[derive(Serialize)]
struct ResyncItemFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "subId")]
    sub_id: &'a str,
    #[serde(rename = "itemId")]
    item_id: &'a str,
}

fn resync_request(sub_id: &str, thread_id: &str, item_id: &str) -> ResyncRequest {
    let frame = serde_json::to_string(&ResyncItemFrame {
        kind: "resync_item",
        sub_id,
        item_id,
    })
    .unwrap_or_default();
    ResyncRequest {
        sub_id: sub_id.to_owned(),
        thread_id: thread_id.to_owned(),
        item_id: item_id.to_owned(),
        frame,
    }
}

fn scope_machine(scope: &StreamScope) -> Option<&str> {
    match scope {
        StreamScope::Thread { key } => key.machine_id.as_deref(),
        StreamScope::GoatBot { machine_id, .. } => machine_id.as_deref(),
    }
}

/// What applying a routed frame did: the decision and, for a consumed frame, the streamed text bytes it carried.
pub(crate) struct Applied {
    pub(crate) decision: RawIngestDecision,
    pub(crate) text_bytes: u64,
}

impl Applied {
    pub(crate) fn pass() -> Self {
        Self {
            decision: RawIngestDecision::passthrough(),
            text_bytes: 0,
        }
    }

    fn taken(action: RawIngestAction) -> Self {
        Self {
            decision: RawIngestDecision {
                action,
                resync_needed: None,
            },
            text_bytes: 0,
        }
    }
}

/// Apply a routed frame to `scope`.
pub(crate) fn apply(
    core: &mut ClientCore,
    owners: &mut ItemOwners,
    scope: &StreamScope,
    sub_id: &str,
    frame: RoutedFrame,
) -> Applied {
    if frame.machine.as_deref() != scope_machine(scope) {
        return Applied::pass();
    }
    let thread = frame.thread_id.as_str();
    match frame.body {
        Body::Append(input) => {
            if !scope.accepts(thread) || owners.is_js(scope, thread, &input.item_id) {
                return Applied::pass();
            }
            let starts = input.offset == 0 || input.replace;
            if !core.holds_live_item(scope, thread, &input.item_id) {
                if !starts {
                    // Rust never saw this item start: it streamed before the route, so JavaScript holds its beginning.
                    owners.give_js(scope, thread, &input.item_id);
                    return Applied::pass();
                }
                if owners.full() {
                    // Ownership can no longer be recorded: a new item stays JavaScript's whole.
                    return Applied::pass();
                }
            }
            let text_bytes = input.text.len() as u64;
            let resync_needed = match core.apply_text_append(scope, &input) {
                AppendOutcome::Ignored => return Applied::pass(),
                AppendOutcome::Resync => Some(resync_request(sub_id, thread, &input.item_id)),
                AppendOutcome::Noop
                | AppendOutcome::ToolOutput { .. }
                | AppendOutcome::Streaming { .. } => None,
            };
            Applied {
                decision: RawIngestDecision {
                    action: RawIngestAction::Consumed,
                    resync_needed,
                },
                text_bytes,
            }
        }
        Body::Lines(events) => {
            if events.is_empty() {
                return Applied::pass();
            }
            for event in &events {
                // JavaScript drops live text only for the newest run's completion or finish (threadProjection.ts);
                // the core applies the same rule, so ownership ends at the same lines.
                let newest = core.newest_run_id(scope, thread);
                let current = |run_id: &str| newest.as_deref().is_none_or(|held| held == run_id);
                // Every line names the same thread, so the first answer holds for all of them.
                if !core.apply_log_event(scope, thread, event) {
                    return Applied::pass();
                }
                match event {
                    LogEvent::ItemCompleted {
                        item_id, run_id, ..
                    } if current(run_id) => owners.item_ended(scope, thread, item_id),
                    LogEvent::RunFinished { run_id, .. } if current(run_id) => {
                        owners.thread_ended(scope, thread)
                    }
                    _ => {}
                }
            }
            Applied::taken(RawIngestAction::ConsumedAndPassthrough)
        }
        Body::Reset { epoch } => {
            // threadProjection applyThreadReset: the thread starts over. A new epoch already drops what the scope held;
            // a reset in the same epoch (invalid cursor, too far behind) drops it here, so it is dropped once.
            match core.observe_cursor(scope, thread, ThreadCursor { epoch, seq: 0 }) {
                CursorOutcome::Ignored => return Applied::pass(),
                CursorOutcome::EpochChanged => {}
                CursorOutcome::First | CursorOutcome::Same | CursorOutcome::Advanced => {
                    core.reset_source(scope, thread);
                }
            }
            owners.thread_ended(scope, thread);
            Applied::taken(RawIngestAction::ConsumedAndPassthrough)
        }
        Body::CaughtUp(cursor) => match core.observe_cursor(scope, thread, cursor) {
            CursorOutcome::Ignored => Applied::pass(),
            outcome => {
                if outcome == CursorOutcome::EpochChanged {
                    owners.thread_ended(scope, thread);
                }
                Applied::taken(RawIngestAction::ConsumedAndPassthrough)
            }
        },
    }
}
