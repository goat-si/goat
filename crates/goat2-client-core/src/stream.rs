// Parity-Pair: packages/goat2-client/src/threadSync.ts
// Parity-Pair: packages/goat2-client/src/liveLineWindow.ts
//! The text_append reducer: an exact port of `appendStream`, `keepTail`, `applyTextAppendUpdate` and
//! `finishToolOutputMap` in `packages/goat2-client/src/threadSync.ts`, plus the log-line handling
//! `packages/client-runtime/src/goat2/threadProjection.ts` applies to the same state (`item.completed`
//! drops a stream and finishes or deletes a tool output, a non-late `run.finished` clears every
//! stream and finishes every output).
//!
//! The shared golden vectors in `tests/fixtures/thread-stream.json` are replayed by this crate and by
//! `packages/goat2-client/src/threadSync.test.ts`; both must agree on every step.

use crate::changes::Change;
use crate::cursor::{Utf16Text, byte_at_unit, utf16_len};
use crate::scope::{ItemKey, StreamLane, StreamScope};
use std::collections::{BTreeMap, HashMap};

/// UTF-16 units of `command_output` a client keeps (`goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16`;
/// a test pins the two together).
pub const COMMAND_OUTPUT_TAIL_UTF16: u64 = 64 * 1024;
/// Finished tool outputs kept per thread; older ones are pruned in key order (`FINISHED_OUTPUTS_KEPT`).
pub const FINISHED_OUTPUTS_KEPT: usize = 64;
/// Log lines a thread holds (`MAX_IN_MEMORY_THREAD_LINES` in threadProjection.ts).
pub const DEFAULT_LINE_WINDOW: u64 = 600;
/// Log lines an expanded thread holds (`MAX_EXPANDED_THREAD_LINES`).
pub const EXPANDED_LINE_WINDOW: u64 = 6000;

/// Kind of streamed content (`ContentStreamKind`); a kind this build does not know keeps its wire name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StreamKind {
    AssistantText,
    ReasoningText,
    ReasoningSummaryText,
    PlanText,
    CommandOutput,
    FileChangeOutput,
    WidgetHtml,
    Unknown,
    Other { name: String },
}

impl StreamKind {
    /// The kind a wire name names.
    pub fn from_wire(name: &str) -> Self {
        match name {
            "assistant_text" => Self::AssistantText,
            "reasoning_text" => Self::ReasoningText,
            "reasoning_summary_text" => Self::ReasoningSummaryText,
            "plan_text" => Self::PlanText,
            "command_output" => Self::CommandOutput,
            "file_change_output" => Self::FileChangeOutput,
            "widget_html" => Self::WidgetHtml,
            "unknown" => Self::Unknown,
            other => Self::Other {
                name: other.to_owned(),
            },
        }
    }

    /// The wire name.
    pub fn as_wire(&self) -> &str {
        match self {
            Self::AssistantText => "assistant_text",
            Self::ReasoningText => "reasoning_text",
            Self::ReasoningSummaryText => "reasoning_summary_text",
            Self::PlanText => "plan_text",
            Self::CommandOutput => "command_output",
            Self::FileChangeOutput => "file_change_output",
            Self::WidgetHtml => "widget_html",
            Self::Unknown => "unknown",
            Self::Other { name } => name,
        }
    }

    /// True for the tool-output kinds (`isToolOutputKind`).
    pub fn is_tool_output(&self) -> bool {
        matches!(self, Self::CommandOutput | Self::FileChangeOutput)
    }
}

/// The fields of one `text_append` frame the reducer reads. `offset` counts UTF-16 units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextAppendInput {
    pub source_thread: String,
    pub item_id: String,
    pub offset: u64,
    pub text: String,
    pub replace: bool,
    pub stream_kind: Option<StreamKind>,
}

/// The log lines the reducer reads (every other line type is `Other`, which only takes a seq).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogEvent {
    RunStarted {
        seq: u64,
        run_id: String,
    },
    /// `output_persisted`: the line carries the item's output inline or as a blob (`outputPersisted`).
    ItemCompleted {
        seq: u64,
        run_id: String,
        item_id: String,
        output_persisted: bool,
    },
    RunFinished {
        seq: u64,
        run_id: String,
    },
    Other {
        seq: u64,
    },
}

/// What one chunk does to a held `{ base, text }` slice (`appendStream`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendDecision {
    /// Already held: nothing changes (`"same"`).
    Same,
    /// A gap or a mismatch: the client asks for `resync_item` (`"resync"`).
    Resync,
    /// The slice becomes the chunk, starting at `base`.
    Replace { base: u64 },
    /// The chunk's UTF-16 units from `from_unit` on are appended.
    Append { from_unit: u64 },
}

/// `appendStream` in threadSync.ts, on UTF-16 units. Comparisons walk code units, so an offset that
/// lands inside a surrogate pair compares exactly as JavaScript's `slice` and `startsWith` do.
pub fn decide_append(
    held: Option<&Utf16Text>,
    offset: u64,
    text: &str,
    replace: bool,
) -> AppendDecision {
    if replace {
        return AppendDecision::Replace { base: offset };
    }
    let units = utf16_len(text);
    if offset == 0 {
        if let Some(held) = held {
            let base = held.base();
            if base == 0 {
                if units <= held.len_utf16() && same_units(held, 0, text, 0, units) {
                    return AppendDecision::Same;
                }
            } else {
                if units <= base {
                    return AppendDecision::Same;
                }
                if units <= held.end() && same_units(held, base, text, base, units - base) {
                    return AppendDecision::Same;
                }
            }
        }
        return AppendDecision::Replace { base: 0 };
    }
    let (base, end) = held.map_or((0, 0), |h| (h.base(), h.end()));
    let Some(frame_end) = offset.checked_add(units) else {
        return AppendDecision::Resync;
    };
    if offset > end {
        return AppendDecision::Resync;
    }
    if frame_end <= base {
        return AppendDecision::Same;
    }
    let from = offset.max(base);
    let shared = end.min(frame_end);
    if shared > from {
        let Some(held) = held else {
            return AppendDecision::Resync;
        };
        if !same_units(held, from, text, from - offset, shared - from) {
            return AppendDecision::Resync;
        }
    }
    if frame_end <= end {
        return AppendDecision::Same;
    }
    AppendDecision::Append {
        from_unit: end - offset,
    }
}

/// True when `count` units of `held` from stream offset `at` equal `count` units of `text` from `skip`.
fn same_units(held: &Utf16Text, at: u64, text: &str, skip: u64, count: u64) -> bool {
    let count = count as usize;
    held.units_from(at)
        .take(count)
        .eq(text.encode_utf16().skip(skip as usize).take(count))
}

/// Apply a decision to a held slice (`None` starts empty). Returns the appended text's byte start,
/// `Some(0)` for a replace, or `None` when the suffix would start inside a surrogate pair: JavaScript
/// would keep a lone low surrogate there, which a Rust string cannot hold, so the caller resyncs.
fn apply_decision(held: &mut Utf16Text, decision: AppendDecision, text: &str) -> Option<usize> {
    match decision {
        AppendDecision::Replace { base } => {
            *held = Utf16Text::new(base, text);
            Some(0)
        }
        AppendDecision::Append { from_unit } => {
            let at = byte_at_unit(text, from_unit)?;
            held.push_str(&text[at..]);
            Some(at)
        }
        AppendDecision::Same | AppendDecision::Resync => None,
    }
}

/// What a `text_append` did (`TextAppendUpdate`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppendOutcome {
    /// The frame names a thread outside the scope, or a scope the core does not hold.
    Ignored,
    Noop,
    Resync,
    ToolOutput {
        item: ItemKey,
        kind: StreamKind,
        base: u64,
        rev: u64,
    },
    Streaming {
        item: ItemKey,
        kind: StreamKind,
        kind_changed: bool,
        first_delta: bool,
    },
}

/// A held item's live text. `base_utf16`: UTF-16 units of the stream dropped before `text` (the same `base` its
/// `TextReplaced` / `TextAppended` changes carry), so a client resuming from a snapshot holds `{ base_utf16, text }`
/// exactly. A live text restarts at 0 on every replace today, so it is 0 unless that ever changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSnapshot {
    pub item: ItemKey,
    pub kind: StreamKind,
    pub base_utf16: u64,
    pub text: String,
}

/// A held item's tool output. `base`: UTF-16 units dropped by the command tail; `rev`: full
/// replacements so far; `finished_run_id`: set once the item or run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOutputSnapshot {
    pub item: ItemKey,
    pub kind: StreamKind,
    pub base: u64,
    pub text: String,
    pub rev: u64,
    pub finished_run_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LineSummary {
    RunStarted { run_id: String },
    ItemCompleted { item_id: String },
    Other,
}

#[derive(Clone, Debug)]
struct LiveText {
    text: Utf16Text,
    kind: StreamKind,
    run_id: Option<String>,
}

#[derive(Clone, Debug)]
struct ToolOutputState {
    kind: StreamKind,
    text: Utf16Text,
    rev: u64,
    finished_run_id: Option<String>,
    run_id: Option<String>,
}

/// The JavaScript array-index value of a property key: canonical decimal of a u32 below 2^32 - 1.
pub fn js_array_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if key.len() > 1 && key.starts_with('0') {
        return None;
    }
    let value: u64 = key.parse().ok()?;
    (value < u64::from(u32::MAX)).then_some(value as u32)
}

/// A string-keyed map that enumerates like a JavaScript object (`for...in`, `Object.entries`):
/// array-index keys first in ascending numeric order, then the other keys in insertion order. An
/// overwrite keeps the key's place; a deleted key inserted again is placed anew.
#[derive(Clone, Debug)]
struct JsOrderedMap<V> {
    entries: HashMap<String, (u64, V)>,
    next: u64,
}

impl<V> Default for JsOrderedMap<V> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            next: 0,
        }
    }
}

impl<V> JsOrderedMap<V> {
    fn get(&self, key: &str) -> Option<&V> {
        self.entries.get(key).map(|(_, v)| v)
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.entries.get_mut(key).map(|(_, v)| v)
    }

    fn insert(&mut self, key: &str, value: V) {
        if let Some(slot) = self.entries.get_mut(key) {
            slot.1 = value;
            return;
        }
        self.entries.insert(key.to_owned(), (self.next, value));
        self.next += 1;
    }

    fn remove(&mut self, key: &str) -> Option<V> {
        self.entries.remove(key).map(|(_, v)| v)
    }

    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<(Option<u32>, u64, &String)> = self
            .entries
            .iter()
            .map(|(k, (at, _))| (js_array_index(k), *at, k))
            .collect();
        keys.sort_by(|a, b| match (a.0, b.0) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.1.cmp(&b.1),
        });
        keys.into_iter().map(|(_, _, k)| k.clone()).collect()
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn shrink_to_fit(&mut self, mut value: impl FnMut(&mut V)) {
        for (_, held) in self.entries.values_mut() {
            value(held);
        }
        self.entries.shrink_to_fit();
    }
}

/// Everything held for one source thread: a seq-ordered window of the log lines the reducer reads
/// (capped like threadProjection's `capLines`, so a long run can lose its `run.started` as it does
/// there), live item text, and tool outputs.
#[derive(Clone, Debug)]
pub(crate) struct ThreadStreams {
    source_thread: String,
    line_window: u64,
    lines: BTreeMap<u64, LineSummary>,
    streaming: JsOrderedMap<LiveText>,
    outputs: JsOrderedMap<ToolOutputState>,
}

impl ThreadStreams {
    pub(crate) fn new(source_thread: &str, line_window: u64) -> Self {
        Self {
            source_thread: source_thread.to_owned(),
            line_window: line_window.max(1),
            lines: BTreeMap::new(),
            streaming: JsOrderedMap::default(),
            outputs: JsOrderedMap::default(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.streaming.is_empty() && self.outputs.is_empty()
    }

    /// Memory pressure: compacts every held text and releases spare map capacity. What the thread holds and every
    /// snapshot of it stay the same.
    pub(crate) fn shrink_to_fit(&mut self) {
        self.streaming
            .shrink_to_fit(|live| live.text.shrink_to_fit());
        self.outputs
            .shrink_to_fit(|output| output.text.shrink_to_fit());
    }

    /// True while `item_id` streams live text or an unfinished tool output here.
    pub(crate) fn holds_live(&self, item_id: &str) -> bool {
        self.streaming.get(item_id).is_some()
            || self
                .outputs
                .get(item_id)
                .is_some_and(|output| output.finished_run_id.is_none())
    }

    pub(crate) fn set_line_window(&mut self, line_window: u64) {
        self.line_window = line_window.max(1);
        self.trim_lines();
    }

    fn key(&self, run_id: Option<&str>, item_id: &str) -> ItemKey {
        ItemKey {
            source_thread: self.source_thread.clone(),
            run_id: run_id.map(str::to_owned),
            item_id: item_id.to_owned(),
        }
    }

    /// `newestRunId`: the highest-seq `run.started` held.
    pub(crate) fn newest_run_id(&self) -> Option<&str> {
        self.lines.values().rev().find_map(|line| match line {
            LineSummary::RunStarted { run_id } => Some(run_id.as_str()),
            _ => None,
        })
    }

    /// `completedInNewestRun`: an `item.completed` for the id after the newest `run.started` (any
    /// completion when none is held).
    pub(crate) fn completed_in_newest_run(&self, item_id: &str) -> bool {
        for line in self.lines.values().rev() {
            match line {
                LineSummary::ItemCompleted { item_id: id } if id == item_id => return true,
                LineSummary::RunStarted { .. } => return false,
                _ => {}
            }
        }
        false
    }

    fn merge_line(&mut self, seq: u64, line: LineSummary) {
        self.lines.insert(seq, line);
        self.trim_lines();
    }

    fn trim_lines(&mut self) {
        while self.lines.len() as u64 > self.line_window {
            self.lines.pop_first();
        }
    }

    /// Forget everything (`applyThreadReset`).
    pub(crate) fn reset(&mut self) {
        self.lines.clear();
        self.streaming.clear();
        self.outputs.clear();
    }

    /// Apply one log line. Whether a completion drops a live stream, and whether a finish is late,
    /// is decided from the newest run held before the line is inserted, as threadProjection's
    /// `applyThreadEvents` reads it from the previous window.
    pub(crate) fn apply_log(
        &mut self,
        scope: &StreamScope,
        event: &LogEvent,
        out: &mut Vec<Change>,
    ) {
        let newest_before = self.newest_run_id().map(str::to_owned);
        match event {
            LogEvent::RunStarted { seq, run_id } => self.merge_line(
                *seq,
                LineSummary::RunStarted {
                    run_id: run_id.clone(),
                },
            ),
            LogEvent::Other { seq } => self.merge_line(*seq, LineSummary::Other),
            LogEvent::ItemCompleted {
                seq,
                run_id,
                item_id,
                output_persisted,
            } => {
                self.merge_line(
                    *seq,
                    LineSummary::ItemCompleted {
                        item_id: item_id.clone(),
                    },
                );
                if newest_before
                    .as_ref()
                    .is_some_and(|newest| newest != run_id)
                {
                    return;
                }
                if let Some(live) = self.streaming.remove(item_id) {
                    out.push(Change::ItemCleared {
                        scope: scope.clone(),
                        item: self.key(live.run_id.as_deref(), item_id),
                        lane: StreamLane::Text,
                    });
                }
                if self.outputs.get(item_id).is_some() {
                    if *output_persisted {
                        if let Some(gone) = self.outputs.remove(item_id) {
                            out.push(Change::ItemCleared {
                                scope: scope.clone(),
                                item: self.key(gone.run_id.as_deref(), item_id),
                                lane: StreamLane::ToolOutput,
                            });
                        }
                    } else {
                        self.finish(scope, run_id, Some(item_id), out);
                    }
                }
            }
            LogEvent::RunFinished { seq, run_id } => {
                self.merge_line(*seq, LineSummary::Other);
                if newest_before
                    .as_ref()
                    .is_some_and(|newest| newest != run_id)
                {
                    return;
                }
                for id in self.streaming.keys() {
                    if let Some(live) = self.streaming.remove(&id) {
                        out.push(Change::ItemCleared {
                            scope: scope.clone(),
                            item: self.key(live.run_id.as_deref(), &id),
                            lane: StreamLane::Text,
                        });
                    }
                }
                self.finish(scope, run_id, None, out);
            }
        }
    }

    /// `finishToolOutputMap`: mark one unfinished output (or all of them) finished under `run_id`,
    /// then prune the oldest finished outputs past [FINISHED_OUTPUTS_KEPT].
    pub(crate) fn finish(
        &mut self,
        scope: &StreamScope,
        run_id: &str,
        item_id: Option<&str>,
        out: &mut Vec<Change>,
    ) {
        let ids = match item_id {
            Some(id) => match self.outputs.get(id) {
                Some(cur) if cur.finished_run_id.is_none() => vec![id.to_owned()],
                _ => return,
            },
            None => self
                .outputs
                .keys()
                .into_iter()
                .filter(|id| {
                    self.outputs
                        .get(id)
                        .is_some_and(|o| o.finished_run_id.is_none())
                })
                .collect(),
        };
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            if let Some(cur) = self.outputs.get_mut(id) {
                cur.finished_run_id = Some(run_id.to_owned());
                let item = ItemKey {
                    source_thread: self.source_thread.clone(),
                    run_id: cur.run_id.clone(),
                    item_id: id.clone(),
                };
                out.push(Change::ToolOutputFinished {
                    scope: scope.clone(),
                    item,
                    finished_run_id: run_id.to_owned(),
                });
            }
        }
        let finished: Vec<String> = self
            .outputs
            .keys()
            .into_iter()
            .filter(|id| {
                self.outputs
                    .get(id)
                    .is_some_and(|o| o.finished_run_id.is_some())
            })
            .collect();
        let excess = finished.len().saturating_sub(FINISHED_OUTPUTS_KEPT);
        for id in finished.into_iter().take(excess) {
            if let Some(gone) = self.outputs.remove(&id) {
                out.push(Change::ItemCleared {
                    scope: scope.clone(),
                    item: self.key(gone.run_id.as_deref(), &id),
                    lane: StreamLane::ToolOutput,
                });
            }
        }
    }

    /// `applyTextAppendUpdate` and the state write each client makes with its result.
    pub(crate) fn apply_append(
        &mut self,
        scope: &StreamScope,
        frame: &TextAppendInput,
        out: &mut Vec<Change>,
    ) -> AppendOutcome {
        let item_id = frame.item_id.as_str();
        let mut reused: Option<ItemKey> = None;
        let mut live_output = false;
        if let Some(output) = self.outputs.get(item_id) {
            match &output.finished_run_id {
                Some(finished) => {
                    // A finished output is never written again; a stream for its id belongs to a later run.
                    if self.newest_run_id() == Some(finished.as_str())
                        || self.completed_in_newest_run(item_id)
                    {
                        return AppendOutcome::Noop;
                    }
                    reused = Some(self.key(output.run_id.as_deref(), item_id));
                }
                None => live_output = true,
            }
        }
        let frame_tool = frame
            .stream_kind
            .as_ref()
            .filter(|kind| kind.is_tool_output());
        if live_output || frame_tool.is_some() {
            return self.apply_tool_output(scope, frame, live_output, reused, out);
        }
        self.apply_streaming(scope, frame, out)
    }

    fn apply_tool_output(
        &mut self,
        scope: &StreamScope,
        frame: &TextAppendInput,
        live_output: bool,
        reused: Option<ItemKey>,
        out: &mut Vec<Change>,
    ) -> AppendOutcome {
        let item_id = frame.item_id.as_str();
        if !live_output && self.completed_in_newest_run(item_id) {
            return AppendOutcome::Noop;
        }
        let newest = self.newest_run_id().map(str::to_owned);
        let held = if live_output {
            self.outputs.get(item_id)
        } else {
            None
        };
        let decision = decide_append(
            held.map(|o| &o.text),
            frame.offset,
            &frame.text,
            frame.replace,
        );
        let item = self.key(
            held.map_or(newest.as_deref(), |o| o.run_id.as_deref()),
            item_id,
        );
        match decision {
            AppendDecision::Same => return AppendOutcome::Noop,
            AppendDecision::Resync => return resync(scope, item, StreamLane::ToolOutput, out),
            _ => {}
        }
        let replaced = live_output && (frame.replace || frame.offset == 0);
        if live_output {
            // Written in place: a failed decision returns before the held text is touched.
            let Some(held) = self.outputs.get_mut(item_id) else {
                return AppendOutcome::Noop;
            };
            let old_end = held.text.end();
            let Some(suffix_at) = apply_decision(&mut held.text, decision, &frame.text) else {
                return resync(scope, item, StreamLane::ToolOutput, out);
            };
            if held.kind == StreamKind::CommandOutput {
                held.text.keep_tail(COMMAND_OUTPUT_TAIL_UTF16);
            }
            if replaced {
                held.rev += 1;
            }
            let appended = !replaced && matches!(decision, AppendDecision::Append { .. });
            out.push(text_change(
                scope,
                &item,
                StreamLane::ToolOutput,
                &held.kind,
                &held.text,
                held.rev,
                appended.then(|| (old_end, &frame.text[suffix_at..])),
            ));
            return AppendOutcome::ToolOutput {
                item,
                kind: held.kind.clone(),
                base: held.text.base(),
                rev: held.rev,
            };
        }
        let mut next = ToolOutputState {
            kind: frame
                .stream_kind
                .clone()
                .filter(StreamKind::is_tool_output)
                .unwrap_or(StreamKind::CommandOutput),
            text: Utf16Text::default(),
            rev: 0,
            finished_run_id: None,
            run_id: newest,
        };
        if apply_decision(&mut next.text, decision, &frame.text).is_none() {
            return resync(scope, item, StreamLane::ToolOutput, out);
        }
        if next.kind == StreamKind::CommandOutput {
            next.text.keep_tail(COMMAND_OUTPUT_TAIL_UTF16);
        }
        if let Some(old) = reused {
            out.push(Change::ItemCleared {
                scope: scope.clone(),
                item: old,
                lane: StreamLane::ToolOutput,
            });
        }
        out.push(text_change(
            scope,
            &item,
            StreamLane::ToolOutput,
            &next.kind,
            &next.text,
            next.rev,
            None,
        ));
        let outcome = AppendOutcome::ToolOutput {
            item,
            kind: next.kind.clone(),
            base: next.text.base(),
            rev: next.rev,
        };
        self.outputs.insert(item_id, next);
        outcome
    }

    fn apply_streaming(
        &mut self,
        scope: &StreamScope,
        frame: &TextAppendInput,
        out: &mut Vec<Change>,
    ) -> AppendOutcome {
        let item_id = frame.item_id.as_str();
        let have = self.streaming.get(item_id);
        if have.is_none() && self.completed_in_newest_run(item_id) {
            return AppendOutcome::Noop;
        }
        let offset = if frame.replace { 0 } else { frame.offset };
        let decision = decide_append(have.map(|h| &h.text), offset, &frame.text, frame.replace);
        let run_id = have.map_or_else(
            || self.newest_run_id().map(str::to_owned),
            |h| h.run_id.clone(),
        );
        let item = self.key(run_id.as_deref(), item_id);
        match decision {
            AppendDecision::Same => return AppendOutcome::Noop,
            AppendDecision::Resync => return resync(scope, item, StreamLane::Text, out),
            _ => {}
        }
        let first_delta = have.is_none();
        let kind = have
            .map(|h| h.kind.clone())
            .or_else(|| frame.stream_kind.clone())
            .unwrap_or(StreamKind::AssistantText);
        let kind_changed = have.is_none_or(|h| h.kind != kind);
        if first_delta {
            self.streaming.insert(
                item_id,
                LiveText {
                    text: Utf16Text::default(),
                    kind: kind.clone(),
                    run_id,
                },
            );
        }
        // Written in place: a failed decision returns before the held text is touched.
        let Some(live) = self.streaming.get_mut(item_id) else {
            return AppendOutcome::Noop;
        };
        let old_end = live.text.end();
        let Some(suffix_at) = apply_decision(&mut live.text, decision, &frame.text) else {
            if first_delta {
                self.streaming.remove(item_id);
            }
            return resync(scope, item, StreamLane::Text, out);
        };
        let appended = !first_delta && matches!(decision, AppendDecision::Append { .. });
        out.push(text_change(
            scope,
            &item,
            StreamLane::Text,
            &kind,
            &live.text,
            0,
            appended.then(|| (old_end, &frame.text[suffix_at..])),
        ));
        AppendOutcome::Streaming {
            item,
            kind,
            kind_changed,
            first_delta,
        }
    }

    /// Live texts, in the key order JavaScript enumerates them.
    pub(crate) fn texts(&self) -> Vec<TextSnapshot> {
        self.streaming
            .keys()
            .into_iter()
            .filter_map(|id| {
                let live = self.streaming.get(&id)?;
                Some(TextSnapshot {
                    item: self.key(live.run_id.as_deref(), &id),
                    kind: live.kind.clone(),
                    base_utf16: live.text.base(),
                    text: live.text.as_str().to_owned(),
                })
            })
            .collect()
    }

    /// Tool outputs, in JavaScript key order.
    pub(crate) fn tool_outputs(&self) -> Vec<ToolOutputSnapshot> {
        self.outputs
            .keys()
            .into_iter()
            .filter_map(|id| {
                let o = self.outputs.get(&id)?;
                Some(ToolOutputSnapshot {
                    item: self.key(o.run_id.as_deref(), &id),
                    kind: o.kind.clone(),
                    base: o.text.base(),
                    text: o.text.as_str().to_owned(),
                    rev: o.rev,
                    finished_run_id: o.finished_run_id.clone(),
                })
            })
            .collect()
    }
}

fn resync(
    scope: &StreamScope,
    item: ItemKey,
    lane: StreamLane,
    out: &mut Vec<Change>,
) -> AppendOutcome {
    out.push(Change::ResyncNeeded {
        scope: scope.clone(),
        item,
        lane,
    });
    AppendOutcome::Resync
}

/// The change one text write makes: the appended suffix when the slice only grew (and the tail cut
/// stayed at or before where it grew), else the whole kept slice.
fn text_change(
    scope: &StreamScope,
    item: &ItemKey,
    lane: StreamLane,
    kind: &StreamKind,
    held: &Utf16Text,
    rev: u64,
    appended: Option<(u64, &str)>,
) -> Change {
    match appended {
        Some((offset, text)) if held.base() <= offset => Change::TextAppended {
            scope: scope.clone(),
            item: item.clone(),
            lane,
            kind: kind.clone(),
            offset,
            text: text.to_owned(),
            base: held.base(),
            rev,
        },
        _ => Change::TextReplaced {
            scope: scope.clone(),
            item: item.clone(),
            lane,
            kind: kind.clone(),
            base: held.base(),
            text: held.as_str().to_owned(),
            rev,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_array_index_follows_canonical_u32_rule() {
        assert_eq!(js_array_index("0"), Some(0));
        assert_eq!(js_array_index("10"), Some(10));
        assert_eq!(js_array_index("4294967294"), Some(4_294_967_294));
        for not_index in ["", "01", "-1", "1.5", "4294967295", "4294967296", "a", "+1"] {
            assert_eq!(js_array_index(not_index), None, "{not_index}");
        }
    }

    #[test]
    fn js_ordered_map_enumerates_indices_first_then_insertion() {
        let mut map = JsOrderedMap::default();
        for key in ["b", "10", "a", "2", "01", "4294967295"] {
            map.insert(key, ());
        }
        assert_eq!(map.keys(), ["2", "10", "b", "a", "01", "4294967295"]);
        map.remove("b");
        map.insert("b", ());
        map.insert("a", ());
        map.remove("2");
        map.insert("2", ());
        assert_eq!(map.keys(), ["2", "10", "a", "01", "4294967295", "b"]);
    }

    #[test]
    fn suffix_inside_a_pair_after_an_empty_tail_resyncs() {
        // An empty replace leaves { base: 3, text: "" }; a chunk from offset 2 whose pair straddles
        // base 3 would leave JavaScript holding a lone low surrogate. Rust resyncs instead.
        let held = Utf16Text::new(3, "");
        let decision = decide_append(Some(&held), 2, "😀b", false);
        assert_eq!(decision, AppendDecision::Append { from_unit: 1 });
        let mut next = held.clone();
        assert_eq!(apply_decision(&mut next, decision, "😀b"), None);
    }
}
