//! [RowProjector]: core streaming state, child-card and follow indexes and the caller's structural row list, projected
//! into revisioned [RowBatch]es for the native thread feed. One projector per [StreamScope]: a thread and a GOAT Bot
//! conversation share every line of it.
//!
//! The caller owns the structure: [RowProjector::set_entries] takes the ordered rows it wants (its own keys, bodies and
//! committed text), plus child-card and followed-thread entries the projector fills from [CardIndexes]. A row opts into
//! live text with a [LiveBinding] (the streamed item it shows); core [Change]s then reach that row as lane ops without
//! another structural pass. See the module docs of [crate::projection] for the rules.

use super::ids::{child_row_id, follow_row_id, live_row_id, named_row_id};
use super::queue::OpQueue;
use super::row::{
    DrainBoundsError, DrainLimits, FeedRow, FeedRowKind, InvalidRowReason, MAX_SAFE_INTEGER,
    RowBatch, RowBody, RowOp, TextLane, TextLaneName, WorkStatus,
};
use crate::ClientCore;
use crate::changes::{Change, ChangeBatch};
use crate::cursor::{Utf16Text, byte_at_unit, utf16_len};
use crate::indexes::{
    CardIndexes, ChildCard, FollowedThread, FollowedThreadKey, IndexNotifications, child_list_key,
    encode_remote_machine_thread_id, js_trim,
};
use crate::scope::{ItemKey, StreamLane, StreamScope};
use crate::stream::StreamKind;
use goat2_client_markdown::{MarkdownStream, PatchBatch};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

/// Projector switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectorOptions {
    /// Keep an incremental [MarkdownStream] per assistant and reasoning row (read with [RowProjector::markdown]).
    pub markdown: bool,
    /// Show an assistant text stream no listed row binds as its own `assistant` row at the end of the window once it
    /// is non-blank (a thread reply that streams before its item is listed). Off: such streams wait for a row.
    pub show_unlisted_replies: bool,
}

/// The streamed item a row shows. `run_id: None` matches the item in any run; `Some` matches that run, and a stream the
/// core holds without a run (its `run.started` was not held). When several streams match, the newest one shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LiveBinding {
    pub source_thread: String,
    pub item_id: String,
    pub run_id: Option<String>,
}

/// One caller row. Its id is [named_row_id] of `key`.
#[derive(Clone, Debug, PartialEq)]
pub struct EntryRow {
    pub key: String,
    pub body: RowBody,
    /// The committed text lane (kinds with a `text` lane only).
    pub text: Option<TextLane>,
    /// The committed output lane (tool rows only).
    pub output: Option<TextLane>,
    /// The streamed item whose live lane this row shows while it streams.
    pub live: Option<LiveBinding>,
    /// Leave the row out while its shown `text` lane is blank (a reply that has not said anything yet).
    pub hide_while_blank: bool,
}

impl EntryRow {
    pub fn new(key: impl Into<String>, body: RowBody) -> Self {
        Self {
            key: key.into(),
            body,
            text: None,
            output: None,
            live: None,
            hide_while_blank: false,
        }
    }

    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(TextLane::new(0, text));
        self
    }

    pub fn with_output(mut self, output: TextLane) -> Self {
        self.output = Some(output);
        self
    }

    pub fn with_live(mut self, source_thread: &str, item_id: &str, run_id: Option<&str>) -> Self {
        self.live = Some(LiveBinding {
            source_thread: source_thread.to_owned(),
            item_id: item_id.to_owned(),
            run_id: run_id.map(str::to_owned),
        });
        self
    }

    pub fn hidden_while_blank(mut self) -> Self {
        self.hide_while_blank = true;
        self
    }
}

/// One entry of the structural list.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI records cannot hold a Box; entries are built once per structural change
pub enum FeedEntry {
    Row(EntryRow),
    /// Every child card listed under `parent_thread_id` ([CardIndexes::child_cards], in its order), except cards
    /// placed by a [FeedEntry::ChildCard] entry. `steer_label`: the localized Steer title for running children.
    ChildCards {
        parent_thread_id: String,
        steer_label: Option<String>,
    },
    /// One child card, placed here; left out while the indexes do not hold it.
    ChildCard {
        parent_thread_id: String,
        thread_id: String,
        node_id: Option<String>,
        steer_label: Option<String>,
    },
    /// The threads `bot_id` follows ([CardIndexes::followed_threads]) as `botActivity` rows. Follow rows carry no
    /// title: `titles` names the threads the caller knows, the rest show `fallback_title`.
    FollowedThreads {
        bot_id: String,
        titles: Vec<FollowTitle>,
        fallback_title: String,
    },
}

impl From<EntryRow> for FeedEntry {
    fn from(row: EntryRow) -> Self {
        Self::Row(row)
    }
}

/// A followed thread's title, as the caller knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowTitle {
    pub environment_id: String,
    pub thread_id: String,
    pub title: String,
}

/// Why a projector call was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectionError {
    /// A row the native feed would reject.
    InvalidRow {
        id: String,
        reason: InvalidRowReason,
    },
    /// Two entries make the same row id.
    DuplicateRow { id: String },
    /// Two section entries for the same child list or bot.
    DuplicateSection { key: String },
    /// A change batch does not start where the last one ended: re-seed with [RowProjector::seed_streams].
    ChangeGap { expected: u64, got: u64 },
    /// A text append does not continue the held stream (the stream is dropped): re-seed.
    TextMismatch { item_id: String },
    /// [RowProjector::seed_streams] needs a drained core (no queued changes), so nothing older replays after it.
    PendingChanges { pending: u64 },
    /// The scope was removed; the projector takes no more input.
    ScopeRemoved,
}

impl fmt::Display for ProjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRow { id, reason } => write!(f, "invalid row {id:?}: {}", reason.as_str()),
            Self::DuplicateRow { id } => write!(f, "duplicate row id {id:?}"),
            Self::DuplicateSection { key } => write!(f, "duplicate section {key:?}"),
            Self::ChangeGap { expected, got } => {
                write!(f, "change batch from {got}, expected {expected}")
            }
            Self::TextMismatch { item_id } => write!(f, "append does not continue {item_id:?}"),
            Self::PendingChanges { pending } => write!(f, "{pending} core changes not drained"),
            Self::ScopeRemoved => write!(f, "scope removed"),
        }
    }
}

impl std::error::Error for ProjectionError {}

/// Ops made so far, by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpCounts {
    pub insert: u64,
    pub append_text: u64,
    pub replace_text: u64,
    pub update_item: u64,
    pub remove: u64,
    pub reset_window: u64,
}

impl OpCounts {
    /// Ops that change the list's structure or a row's fields (everything but the two text ops).
    pub fn structural(&self) -> u64 {
        self.insert + self.update_item + self.remove + self.reset_window
    }
}

/// Projector counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectorStats {
    pub rows: u64,
    pub streams: u64,
    pub queued_ops: u64,
    pub revision: u64,
    pub ops: OpCounts,
    /// Full keyed diffs of the row order (structural passes).
    pub order_diffs: u64,
}

type StreamKey = (ItemKey, StreamLane);
type ItemRef = (String, String);

#[derive(Clone, Debug)]
struct Stream {
    kind: StreamKind,
    text: Utf16Text,
    /// Order the stream first appeared in (newest wins a binding).
    seq: u64,
    /// When its text last changed.
    tick: u64,
    /// Cleared, or its source was reset: no more text is coming.
    settled: bool,
    /// The tool output finished.
    finished: bool,
    nonblank: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Listed {
    body: RowBody,
    text: Option<TextLane>,
    output: Option<TextLane>,
    live: Option<LiveBinding>,
    hide_while_blank: bool,
    /// When the committed lanes last changed.
    committed_tick: u64,
    committed_nonblank: bool,
    /// Child rows: the card and the Steer title the body was built with (compared by content: instance revisions
    /// restart with a new [CardIndexes], after a reconnect or an account switch).
    card: Option<Box<(ChildCard, Option<String>)>>,
}

#[derive(Clone, Debug)]
struct Shown {
    body: RowBody,
    text: Option<Utf16Text>,
    output: Option<Utf16Text>,
}

impl Shown {
    fn lane(&self, lane: TextLaneName) -> Option<&Utf16Text> {
        match lane {
            TextLaneName::Text => self.text.as_ref(),
            TextLaneName::Output => self.output.as_ref(),
        }
    }

    fn lane_mut(&mut self, lane: TextLaneName) -> &mut Option<Utf16Text> {
        match lane {
            TextLaneName::Text => &mut self.text,
            TextLaneName::Output => &mut self.output,
        }
    }

    fn to_row(&self, id: &str) -> FeedRow {
        let lane = |l: &Option<Utf16Text>| {
            l.as_ref()
                .map(|t| TextLane::new(t.base(), t.as_str().to_owned()))
        };
        FeedRow {
            id: id.to_owned(),
            body: self.body.clone(),
            text: lane(&self.text),
            output: lane(&self.output),
        }
    }
}

#[derive(Clone, Debug)]
enum Segment {
    Row(String),
    Children {
        parent: String,
        steer_label: Option<String>,
        rows: Vec<String>,
    },
    Card {
        thread_id: String,
        node_id: Option<String>,
        steer_label: Option<String>,
        id: String,
        held: bool,
    },
    Follows {
        bot_id: String,
        titles: BTreeMap<FollowedThreadKey, String>,
        fallback_title: String,
        rows: Vec<String>,
    },
}

/// The row lane a kind binds live text to, and the stream lane it reads.
fn live_lane(kind: FeedRowKind) -> Option<(TextLaneName, StreamLane)> {
    if kind.has_lane(TextLaneName::Text) {
        Some((TextLaneName::Text, StreamLane::Text))
    } else if kind.has_lane(TextLaneName::Output) {
        Some((TextLaneName::Output, StreamLane::ToolOutput))
    } else {
        None
    }
}

fn row_lane(lane: StreamLane) -> TextLaneName {
    match lane {
        StreamLane::Text => TextLaneName::Text,
        StreamLane::ToolOutput => TextLaneName::Output,
    }
}

fn nonblank(text: &str) -> bool {
    !js_trim(text).is_empty()
}

fn binding_matches(binding: &LiveBinding, key: &StreamKey, lane: StreamLane) -> bool {
    key.1 == lane
        && key.0.source_thread == binding.source_thread
        && key.0.item_id == binding.item_id
        && match (&binding.run_id, &key.0.run_id) {
            (None, _) | (_, None) => true,
            (Some(want), Some(have)) => want == have,
        }
}

/// `isRunningChildCard` (`threadRegistry.ts`).
fn card_running(card: &ChildCard) -> bool {
    let archived = card.archived_at.as_deref().is_some_and(|at| !at.is_empty());
    !card.fenced && !archived && (card.active_run_id.is_some() || card.status == "running")
}

/// A card as a work status, after `goat2CardTaskStatus` (`botChannelMethods.ts`): waiting on the person (or never
/// ran) is waiting, a cancelled run is done.
pub fn card_work_status(card: &ChildCard) -> WorkStatus {
    let waiting = card.status == "needs_you" || card.needs_you_kind.is_some() || card.open_asks > 0;
    if card.active_run_id.is_some() {
        return if waiting {
            WorkStatus::Waiting
        } else {
            WorkStatus::Running
        };
    }
    match card.status.as_str() {
        "queued" | "running" => return WorkStatus::Running,
        "needs_you" => return WorkStatus::Waiting,
        "failed" => return WorkStatus::Failed,
        _ => {}
    }
    match card.latest_run_outcome.as_deref() {
        Some("failed") => WorkStatus::Failed,
        Some(_) => WorkStatus::Done,
        None if card.latest_run_completed_at.is_some() => WorkStatus::Done,
        None => WorkStatus::Waiting,
    }
}

/// A followed thread's task status (`ChannelTaskStatus`, free text on the wire) as a work status. Every value maps:
/// unknown or missing ones are running, the state of a thread a bot still follows.
pub fn follow_work_status(status: Option<&str>) -> WorkStatus {
    match status {
        Some("completed" | "cancelled" | "stopped") => WorkStatus::Done,
        Some("failed") => WorkStatus::Failed,
        Some("waiting_input" | "waiting" | "received") => WorkStatus::Waiting,
        _ => WorkStatus::Running,
    }
}

/// The `subagent` row of a child card. A running child's answer excerpt is left out, as `childCardViewEqual` leaves
/// it out, so its streaming ticks change nothing.
pub fn child_card_body(card: &ChildCard, steer_label: Option<&str>) -> RowBody {
    let running = card_running(card);
    let thread_id = match &card.node_id {
        Some(node) => encode_remote_machine_thread_id(node, &card.id),
        None => card.id.clone(),
    };
    let excerpt = js_trim(&card.latest_answer_excerpt);
    let can_steer = running && steer_label.is_some();
    RowBody::Subagent {
        thread_id,
        title: card.title.clone(),
        status: card_work_status(card),
        detail: (!running && !excerpt.is_empty()).then(|| excerpt.to_owned()),
        can_steer: can_steer.then_some(true),
        steer_label: if can_steer {
            steer_label.map(str::to_owned)
        } else {
            None
        },
    }
}

/// The `botActivity` row of a followed thread.
pub fn followed_thread_body(row: &FollowedThread, title: &str) -> RowBody {
    RowBody::BotActivity {
        thread_id: row.thread_id.clone(),
        title: title.to_owned(),
        status: follow_work_status(row.status.as_deref()),
        machine: None,
        detail: row.pull_request.clone().or_else(|| row.done_means.clone()),
    }
}

/// Indices of a longest strictly increasing subsequence of `values`.
fn longest_increasing(values: &[usize]) -> Vec<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; values.len()];
    for (i, &v) in values.iter().enumerate() {
        let at = tails.partition_point(|&t| values[t] < v);
        if at > 0 {
            prev[i] = Some(tails[at - 1]);
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied();
    while let Some(i) = at {
        out.push(i);
        at = prev[i];
    }
    out.reverse();
    out
}

/// The op that turns the shown lane into `desired` (`None` when they are equal): an append when `desired` continues
/// what is shown, else a replace.
fn lane_op(
    id: &str,
    lane: TextLaneName,
    shown: Option<&Utf16Text>,
    desired: Option<(u64, &str)>,
) -> Option<RowOp> {
    let replace = |base: u64, text: &str| RowOp::ReplaceText {
        id: id.to_owned(),
        lane,
        base,
        text: text.to_owned(),
    };
    match (shown, desired) {
        (None, None) => None,
        (Some(s), None) => (s.base() != 0 || !s.is_empty()).then(|| replace(0, "")),
        (None, Some((base, text))) => Some(replace(base, text)),
        (Some(s), Some((base, text))) => {
            if s.base() == base && s.as_str() == text {
                return None;
            }
            if base >= s.base() && base - s.base() <= s.len_utf16() {
                let kept = byte_at_unit(s.as_str(), base - s.base()).map(|cut| &s.as_str()[cut..]);
                if let Some(kept) = kept
                    && let Some(suffix) = text.strip_prefix(kept)
                {
                    return Some(RowOp::AppendText {
                        id: id.to_owned(),
                        lane,
                        offset: s.end(),
                        text: suffix.to_owned(),
                        base,
                    });
                }
            }
            Some(replace(base, text))
        }
    }
}

/// The projector. See the module docs.
#[derive(Debug)]
pub struct RowProjector {
    scope: StreamScope,
    options: ProjectorOptions,
    segments: Vec<Segment>,
    listed: HashMap<String, Listed>,
    /// Item -> rows that bind it, in list order.
    bindings: HashMap<ItemRef, Vec<String>>,
    /// Row ids of child cards placed one by one (left out of child sections).
    placed_cards: HashSet<String>,
    streams: BTreeMap<StreamKey, Stream>,
    streams_by_item: HashMap<ItemRef, Vec<StreamKey>>,
    next_seq: u64,
    tick: u64,
    /// What the native feed holds once every queued op is applied.
    order: Vec<String>,
    shown: HashMap<String, Shown>,
    queue: OpQueue,
    group: u64,
    dirty: BTreeSet<String>,
    structure: bool,
    /// The core revision the next change batch must start from: 0 until seeded (a projector opened after the core
    /// delivered changes must seed first).
    change_revision: Option<u64>,
    inert: bool,
    markdown: HashMap<String, MarkdownStream>,
    /// Shown lanes that hold exactly a stream's text, by the stream's `seq` (the append fast path needs it).
    mirrors: HashMap<(String, TextLaneName), u64>,
    /// Tool rows shown finished for the stream with this `seq` under this binding: they stay finished after the stream
    /// is forgotten, while the row keeps the binding.
    finished_latch: HashMap<String, (u64, Option<LiveBinding>)>,
    counts: OpCounts,
    order_diffs: u64,
}

impl RowProjector {
    pub fn new(scope: StreamScope) -> Self {
        Self::with_options(scope, ProjectorOptions::default())
    }

    pub fn with_options(scope: StreamScope, options: ProjectorOptions) -> Self {
        Self {
            scope,
            options,
            segments: Vec::new(),
            listed: HashMap::new(),
            bindings: HashMap::new(),
            placed_cards: HashSet::new(),
            streams: BTreeMap::new(),
            streams_by_item: HashMap::new(),
            next_seq: 0,
            tick: 0,
            order: Vec::new(),
            shown: HashMap::new(),
            queue: OpQueue::default(),
            group: 0,
            dirty: BTreeSet::new(),
            structure: false,
            change_revision: Some(0),
            inert: false,
            markdown: HashMap::new(),
            mirrors: HashMap::new(),
            finished_latch: HashMap::new(),
            counts: OpCounts::default(),
            order_diffs: 0,
        }
    }

    /// A projector that takes over a native feed view an earlier projector drove (a reopened scope, a rebuilt
    /// facade): it starts with an empty `resetWindow` from `native_revision` (the revision the view holds) and never
    /// hands out a revision at or below `issued_floor` (the earlier projector's [Self::issued_revision]), so a batch of
    /// the earlier projector still on its way is refused as a gap instead of applying to these rows.
    pub fn for_view(
        scope: StreamScope,
        options: ProjectorOptions,
        native_revision: u64,
        issued_floor: u64,
    ) -> Self {
        let mut projector = Self::with_options(scope, options);
        projector.queue.restart(native_revision);
        projector.queue.raise_issued(issued_floor);
        projector.group += 1;
        projector.emit(RowOp::ResetWindow { rows: Vec::new() });
        projector
    }

    /// The highest batch revision handed out so far: keep it with the native view and pass it to [Self::for_view] when
    /// another projector takes the view over.
    pub fn issued_revision(&self) -> u64 {
        self.queue.issued()
    }

    pub fn scope(&self) -> &StreamScope {
        &self.scope
    }

    /// True after `ScopeRemoved`: the projector takes no more input.
    pub fn is_inert(&self) -> bool {
        self.inert
    }

    /// The rows the native feed holds once every queued op is applied, in order.
    pub fn rows(&self) -> Vec<FeedRow> {
        self.order
            .iter()
            .map(|id| self.shown[id].to_row(id))
            .collect()
    }

    /// The rows the inputs ask for, worked out from scratch (no queue, no incremental state). Once every input call
    /// has returned it equals [Self::rows]; tests and diagnostics compare the two.
    pub fn wanted_rows(&self) -> Vec<FeedRow> {
        self.desired_order()
            .iter()
            .map(|id| self.desired_row(id))
            .collect()
    }

    /// One row as the native feed will hold it.
    pub fn row(&self, id: &str) -> Option<FeedRow> {
        self.shown.get(id).map(|shown| shown.to_row(id))
    }

    /// The revision of the last drained batch.
    pub fn revision(&self) -> u64 {
        self.queue.revision()
    }

    pub fn stats(&self) -> ProjectorStats {
        ProjectorStats {
            rows: self.order.len() as u64,
            streams: self.streams.len() as u64,
            queued_ops: self.queue.len() as u64,
            revision: self.queue.revision(),
            ops: self.counts,
            order_diffs: self.order_diffs,
        }
    }

    /// The row's incremental Markdown (assistant and reasoning rows, with [ProjectorOptions::markdown]), following
    /// its shown `text` lane.
    pub fn markdown(&self, id: &str) -> Option<&MarkdownStream> {
        self.markdown.get(id)
    }

    /// The row's Markdown block patches since the last call.
    pub fn drain_markdown(&mut self, id: &str) -> Option<PatchBatch> {
        self.markdown.get_mut(id).map(MarkdownStream::drain)
    }

    /// Take the queued ops that fit `byte_budget` as the next batch (`None` when nothing is queued). The first op always
    /// goes, a too-large `insert` or `resetWindow` is split by rows from the tail, and the ops of a move (a `remove`
    /// and what follows it in the same pass) always go together.
    pub fn drain(&mut self, byte_budget: u64) -> Option<RowBatch> {
        self.queue.drain(byte_budget)
    }

    /// Bounded, lossless drain: validates `byte_budget` and the planned batch against `limits`
    /// before popping from the queue or advancing `issued_revision`.
    pub fn try_drain_bounded(
        &mut self,
        byte_budget: u64,
        limits: &DrainLimits,
    ) -> Result<Option<RowBatch>, DrainBoundsError> {
        self.queue.try_drain_bounded(byte_budget, limits)
    }

    /// After the native feed refused a batch: forget the queue (and every batch drained after the refused one) and send
    /// the whole window as one `resetWindow` from `native_revision`, the revision the refusal reported.
    pub fn reset_window(&mut self, native_revision: u64) {
        self.queue.restart(native_revision);
        self.group += 1;
        let rows = self.rows();
        self.emit(RowOp::ResetWindow { rows });
    }

    // ----- structural list -----

    /// Set the structural list. Rows are diffed by id against what is shown: rows gone or moved are removed, new or
    /// moved rows inserted, changed fields updated, changed lanes appended or replaced; an unchanged list makes no op.
    /// On error nothing changes.
    pub fn set_entries(
        &mut self,
        entries: Vec<FeedEntry>,
        indexes: &CardIndexes,
    ) -> Result<(), ProjectionError> {
        if self.inert {
            return Err(ProjectionError::ScopeRemoved);
        }
        self.tick += 1;
        let tick = self.tick;
        let mut ids: HashSet<String> = HashSet::new();
        let mut sections: HashSet<String> = HashSet::new();
        let mut placed: HashSet<String> = HashSet::new();
        for entry in &entries {
            if let FeedEntry::ChildCard {
                parent_thread_id,
                thread_id,
                node_id,
                ..
            } = entry
            {
                placed.insert(child_row_id(
                    &child_list_key(parent_thread_id),
                    node_id.as_deref(),
                    thread_id,
                ));
            }
        }
        let mut segments = Vec::with_capacity(entries.len());
        let mut listed: HashMap<String, Listed> = HashMap::with_capacity(self.listed.len());
        let claim = |id: &str, ids: &mut HashSet<String>| {
            if ids.insert(id.to_owned()) {
                Ok(())
            } else {
                Err(ProjectionError::DuplicateRow { id: id.to_owned() })
            }
        };
        for entry in entries {
            match entry {
                FeedEntry::Row(row) => {
                    let id = named_row_id(&row.key);
                    claim(&id, &mut ids)?;
                    FeedRow {
                        id: id.clone(),
                        body: row.body.clone(),
                        text: row.text.clone(),
                        output: row.output.clone(),
                    }
                    .validate()
                    .map_err(|row| ProjectionError::InvalidRow {
                        id: row.id,
                        reason: row.reason,
                    })?;
                    // A row without committed text (None: not known yet, say a row that adopts a reply before its
                    // text) never replaces streamed text; committed text, even empty, is newer than the stream.
                    let committed_tick = match self.listed.get(&id) {
                        Some(old) if old.text == row.text && old.output == row.output => {
                            old.committed_tick
                        }
                        _ if row.text.is_none() && row.output.is_none() => 0,
                        _ => tick,
                    };
                    let committed_nonblank = row.text.as_ref().is_some_and(|t| nonblank(&t.value));
                    listed.insert(
                        id.clone(),
                        Listed {
                            body: row.body,
                            text: row.text,
                            output: row.output,
                            live: row.live,
                            hide_while_blank: row.hide_while_blank,
                            committed_tick,
                            committed_nonblank,
                            card: None,
                        },
                    );
                    segments.push(Segment::Row(id));
                }
                FeedEntry::ChildCards {
                    parent_thread_id,
                    steer_label,
                } => {
                    let list = child_list_key(&parent_thread_id);
                    if !sections.insert(format!("children:{list}")) {
                        return Err(ProjectionError::DuplicateSection { key: list });
                    }
                    let rows = self.child_rows(
                        indexes,
                        &parent_thread_id,
                        steer_label.as_deref(),
                        &placed,
                        &mut listed,
                    );
                    for id in &rows {
                        claim(id, &mut ids)?;
                    }
                    segments.push(Segment::Children {
                        parent: parent_thread_id,
                        steer_label,
                        rows,
                    });
                }
                FeedEntry::ChildCard {
                    parent_thread_id,
                    thread_id,
                    node_id,
                    steer_label,
                } => {
                    let id = child_row_id(
                        &child_list_key(&parent_thread_id),
                        node_id.as_deref(),
                        &thread_id,
                    );
                    claim(&id, &mut ids)?;
                    let held = self.card_row(
                        indexes,
                        &id,
                        &thread_id,
                        node_id.as_deref(),
                        steer_label.as_deref(),
                        &mut listed,
                    );
                    segments.push(Segment::Card {
                        thread_id,
                        node_id,
                        steer_label,
                        id,
                        held,
                    });
                }
                FeedEntry::FollowedThreads {
                    bot_id,
                    titles,
                    fallback_title,
                } => {
                    if !sections.insert(format!("follows:{bot_id}")) {
                        return Err(ProjectionError::DuplicateSection { key: bot_id });
                    }
                    let titles: BTreeMap<FollowedThreadKey, String> = titles
                        .into_iter()
                        .map(|t| {
                            let key = FollowedThreadKey {
                                environment_id: t.environment_id,
                                thread_id: t.thread_id,
                            };
                            (key, t.title)
                        })
                        .collect();
                    let rows =
                        Self::follow_rows(indexes, &bot_id, &titles, &fallback_title, &mut listed);
                    for id in &rows {
                        claim(id, &mut ids)?;
                    }
                    segments.push(Segment::Follows {
                        bot_id,
                        titles,
                        fallback_title,
                        rows,
                    });
                }
            }
        }
        // Commit.
        for (id, row) in &listed {
            let bound = row.live.is_some();
            if bound || self.listed.get(id) != Some(row) {
                self.dirty.insert(id.clone());
            }
        }
        let mut bindings: HashMap<ItemRef, Vec<String>> = HashMap::new();
        for segment in &segments {
            if let Segment::Row(id) = segment
                && let Some(live) = &listed[id].live
            {
                bindings
                    .entry((live.source_thread.clone(), live.item_id.clone()))
                    .or_default()
                    .push(id.clone());
            }
        }
        self.segments = segments;
        self.listed = listed;
        self.bindings = bindings;
        self.placed_cards = placed;
        let listed = &self.listed;
        self.finished_latch
            .retain(|id, (_, binding)| listed.get(id).is_some_and(|row| &row.live == binding));
        self.collect_settled();
        self.structure = true;
        self.flush();
        Ok(())
    }

    /// The child rows of `parent` (cards placed one by one left out), recording their [Listed]; reuses a held row whose
    /// card instance and Steer title are unchanged.
    fn child_rows(
        &self,
        indexes: &CardIndexes,
        parent: &str,
        steer_label: Option<&str>,
        placed: &HashSet<String>,
        listed: &mut HashMap<String, Listed>,
    ) -> Vec<String> {
        let list = child_list_key(parent);
        let mut rows = Vec::new();
        for held in indexes.child_cards(parent) {
            let id = child_row_id(&list, held.card.node_id.as_deref(), &held.card.id);
            if placed.contains(&id) {
                continue;
            }
            listed.insert(id.clone(), self.card_listed(&id, &held.card, steer_label));
            rows.push(id);
        }
        rows
    }

    fn card_listed(&self, id: &str, card: &ChildCard, steer_label: Option<&str>) -> Listed {
        let stamp = (card.clone(), steer_label.map(str::to_owned));
        if let Some(old) = self.listed.get(id)
            && old.card.as_deref() == Some(&stamp)
        {
            return old.clone();
        }
        Listed {
            body: child_card_body(card, steer_label),
            text: None,
            output: None,
            live: None,
            hide_while_blank: false,
            committed_tick: 0,
            committed_nonblank: false,
            card: Some(Box::new(stamp)),
        }
    }

    fn card_row(
        &self,
        indexes: &CardIndexes,
        id: &str,
        thread_id: &str,
        node_id: Option<&str>,
        steer_label: Option<&str>,
        listed: &mut HashMap<String, Listed>,
    ) -> bool {
        match indexes.card(thread_id, node_id) {
            Some(held) => {
                listed.insert(id.to_owned(), self.card_listed(id, &held.card, steer_label));
                true
            }
            None => false,
        }
    }

    fn follow_rows(
        indexes: &CardIndexes,
        bot_id: &str,
        titles: &BTreeMap<FollowedThreadKey, String>,
        fallback_title: &str,
        listed: &mut HashMap<String, Listed>,
    ) -> Vec<String> {
        let mut rows = Vec::new();
        for row in indexes.followed_threads(bot_id) {
            let id = follow_row_id(bot_id, &row.environment_id, &row.thread_id, &row.task_id);
            // The host's list is kept whole; a repeated (thread, task) row shows once, at its first place.
            if listed.contains_key(&id) {
                continue;
            }
            let title = titles
                .get(&row.key())
                .map_or(fallback_title, String::as_str);
            listed.insert(
                id.clone(),
                Listed {
                    body: followed_thread_body(&row, title),
                    text: None,
                    output: None,
                    live: None,
                    hide_while_blank: false,
                    committed_tick: 0,
                    committed_nonblank: false,
                    card: None,
                },
            );
            rows.push(id);
        }
        rows
    }

    /// Re-read the child lists and bots `told` names that this projector shows (P12-7 notifications), and every card
    /// placed one by one ([FeedEntry::ChildCard]: a card outside any child list changes without telling a list, so call
    /// this after every index change, even one that told nothing). Only rows whose card instance changed are rebuilt,
    /// and only rows whose fields changed are updated.
    pub fn apply_index_notifications(&mut self, indexes: &CardIndexes, told: &IndexNotifications) {
        if self.inert {
            return;
        }
        let told_lists: HashSet<&str> = told.child_lists.iter().map(String::as_str).collect();
        let told_bots: HashSet<&str> = told.bots.iter().map(String::as_str).collect();
        let mut segments = std::mem::take(&mut self.segments);
        let mut changed_rows: Vec<(Vec<String>, Vec<String>)> = Vec::new();
        for segment in &mut segments {
            match segment {
                Segment::Children {
                    parent,
                    steer_label,
                    rows,
                } if told_lists.contains(child_list_key(parent).as_str()) => {
                    let mut listed = HashMap::new();
                    let next = self.child_rows(
                        indexes,
                        parent,
                        steer_label.as_deref(),
                        &self.placed_cards,
                        &mut listed,
                    );
                    self.absorb(listed);
                    changed_rows.push((std::mem::replace(rows, next.clone()), next));
                }
                Segment::Card {
                    thread_id,
                    node_id,
                    steer_label,
                    id,
                    held,
                    ..
                } => {
                    let mut listed = HashMap::new();
                    let now = self.card_row(
                        indexes,
                        id,
                        thread_id,
                        node_id.as_deref(),
                        steer_label.as_deref(),
                        &mut listed,
                    );
                    self.absorb(listed);
                    if now != *held {
                        *held = now;
                        self.structure = true;
                    }
                    if !now {
                        self.listed.remove(id.as_str());
                    }
                }
                Segment::Follows {
                    bot_id,
                    titles,
                    fallback_title,
                    rows,
                } if told_bots.contains(bot_id.as_str()) => {
                    let mut listed = HashMap::new();
                    let next =
                        Self::follow_rows(indexes, bot_id, titles, fallback_title, &mut listed);
                    self.absorb(listed);
                    changed_rows.push((std::mem::replace(rows, next.clone()), next));
                }
                _ => {}
            }
        }
        self.segments = segments;
        for (before, after) in changed_rows {
            if before != after {
                self.structure = true;
                let keep: HashSet<&String> = after.iter().collect();
                for id in before.iter().filter(|id| !keep.contains(id)) {
                    self.listed.remove(id);
                }
            }
        }
        self.flush();
    }

    /// Re-read every child section, placed card and followed-thread section from `indexes`. Call it after replacing
    /// the indexes (a reconnect or an account switch: a fresh [CardIndexes] tells no list about the cards it no longer
    /// holds).
    pub fn refresh_cards(&mut self, indexes: &CardIndexes) {
        let mut every = IndexNotifications::default();
        for segment in &self.segments {
            match segment {
                Segment::Children { parent, .. } => every.child_lists.push(child_list_key(parent)),
                Segment::Follows { bot_id, .. } => every.bots.push(bot_id.clone()),
                Segment::Row(_) | Segment::Card { .. } => {}
            }
        }
        self.apply_index_notifications(indexes, &every);
    }

    /// Take rebuilt rows into [Self::listed], marking the ones whose fields changed.
    fn absorb(&mut self, rows: HashMap<String, Listed>) {
        for (id, row) in rows {
            if self.listed.get(&id) != Some(&row) {
                self.dirty.insert(id.clone());
                self.listed.insert(id, row);
            }
        }
    }

    // ----- streams -----

    /// Start live lanes from the core's held streams of this scope (`texts` with `base_utf16`, `tool_outputs`), for a
    /// feed opened while its scope streams, or after [ProjectionError::ChangeGap] / [ProjectionError::TextMismatch].
    /// The core must hold no queued changes (drain them first and hand them to every projector), so the next batch
    /// starts exactly at this cut and nothing older replays over the snapshot.
    pub fn seed_streams(&mut self, core: &ClientCore) -> Result<(), ProjectionError> {
        if self.inert {
            return Err(ProjectionError::ScopeRemoved);
        }
        let pending = core.pending_changes();
        if pending > 0 {
            return Err(ProjectionError::PendingChanges { pending });
        }
        let mut held: Vec<(StreamKey, StreamKind, Utf16Text, bool)> = Vec::new();
        for source in core.source_threads(&self.scope) {
            for text in core.texts(&self.scope, &source) {
                let text_len = utf16_len(&text.text);
                if text.base_utf16 > MAX_SAFE_INTEGER
                    || text
                        .base_utf16
                        .checked_add(text_len)
                        .is_none_or(|end| end > MAX_SAFE_INTEGER)
                {
                    return Err(ProjectionError::TextMismatch {
                        item_id: text.item.item_id,
                    });
                }
                let lane = Utf16Text::new(text.base_utf16, &text.text);
                held.push(((text.item, StreamLane::Text), text.kind, lane, false));
            }
            for output in core.tool_outputs(&self.scope, &source) {
                let out_len = utf16_len(&output.text);
                if output.base > MAX_SAFE_INTEGER
                    || output
                        .base
                        .checked_add(out_len)
                        .is_none_or(|end| end > MAX_SAFE_INTEGER)
                {
                    return Err(ProjectionError::TextMismatch {
                        item_id: output.item.item_id,
                    });
                }
                let lane = Utf16Text::new(output.base, &output.text);
                let finished = output.finished_run_id.is_some();
                held.push((
                    (output.item, StreamLane::ToolOutput),
                    output.kind,
                    lane,
                    finished,
                ));
            }
        }
        self.tick += 1;
        let tick = self.tick;
        // Streams the core no longer holds ended (completed, pruned or reset): keep their text as settled, as
        // ItemCleared and SourceReset do, so a row still showing it (an unlisted reply waiting for its row, a reply
        // waiting for its committed text) does not lose it.
        let in_core: HashSet<&StreamKey> = held.iter().map(|(key, ..)| key).collect();
        let ended: Vec<StreamKey> = self
            .streams
            .keys()
            .filter(|key| !in_core.contains(key))
            .cloned()
            .collect();
        for key in &ended {
            if let Some(stream) = self.streams.get_mut(key) {
                stream.settled = true;
            }
            self.touch_stream_rows(key);
        }
        for (key, kind, lane, finished) in held {
            match self.streams.get_mut(&key) {
                Some(stream) => {
                    if stream.settled
                        || stream.text.base() != lane.base()
                        || stream.text.as_str() != lane.as_str()
                    {
                        // The core's text wins; a stream that had ended is a new generation.
                        if stream.settled {
                            self.next_seq += 1;
                            stream.seq = self.next_seq;
                        }
                        stream.nonblank = nonblank(lane.as_str());
                        stream.text = lane;
                        stream.tick = tick;
                        stream.settled = false;
                    }
                    stream.kind = kind;
                    stream.finished = finished;
                }
                None => self.insert_stream(key.clone(), kind, lane, tick, finished),
            }
            self.touch_stream_rows(&key);
        }
        self.change_revision = Some(core.revision());
        self.structure = true;
        self.flush();
        Ok(())
    }

    fn insert_stream(
        &mut self,
        key: StreamKey,
        kind: StreamKind,
        text: Utf16Text,
        tick: u64,
        finished: bool,
    ) {
        self.next_seq += 1;
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        let stream = Stream {
            kind,
            nonblank: nonblank(text.as_str()),
            text,
            seq: self.next_seq,
            tick,
            settled: false,
            finished,
        };
        self.streams_by_item
            .entry(item)
            .or_default()
            .push(key.clone());
        self.streams.insert(key, stream);
    }

    fn drop_stream(&mut self, key: &StreamKey) {
        self.touch_stream_rows(key);
        if self.streams.remove(key).is_none() {
            return;
        }
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        if let Some(keys) = self.streams_by_item.get_mut(&item) {
            keys.retain(|k| k != key);
            if keys.is_empty() {
                self.streams_by_item.remove(&item);
            }
        }
    }

    /// Mark the rows a stream may show in for a fresh look (and the structure, for unlisted replies).
    fn touch_stream_rows(&mut self, key: &StreamKey) {
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        if let Some(rows) = self.bindings.get(&item) {
            for id in rows {
                self.dirty.insert(id.clone());
            }
            self.structure |= rows
                .iter()
                .any(|id| self.listed.get(id).is_some_and(|l| l.hide_while_blank));
        }
        if self.options.show_unlisted_replies && key.1 == StreamLane::Text {
            self.structure = true;
            self.dirty.insert(live_row_id(&key.0));
        }
    }

    /// Forget settled streams nothing shows any more: unbound ones (an unlisted reply stays until a row adopts it), and
    /// bound ones whose rows' committed text is newer.
    fn collect_settled(&mut self) {
        let settled: Vec<StreamKey> = self
            .streams
            .iter()
            .filter(|(_, s)| s.settled)
            .map(|(k, _)| k.clone())
            .collect();
        for key in settled {
            let rows = self.rows_showing(&key);
            let stream = &self.streams[&key];
            let wanted = rows
                .iter()
                .any(|id| self.listed[id].committed_tick < stream.tick)
                || self.unlisted_reply(&key, stream);
            if !wanted {
                self.drop_stream(&key);
            }
        }
    }

    fn rows_showing_bound(&self, key: &StreamKey) -> Vec<String> {
        self.rows_showing(key)
    }

    /// The listed rows whose binding picks this stream.
    fn rows_showing(&self, key: &StreamKey) -> Vec<String> {
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        let Some(rows) = self.bindings.get(&item) else {
            return Vec::new();
        };
        rows.iter()
            .filter(|id| self.bound_stream(id).is_some_and(|(k, _)| k == key))
            .cloned()
            .collect()
    }

    /// The stream a listed row binds (the newest matching one) and its row lane.
    fn bound_stream(&self, id: &str) -> Option<(&StreamKey, TextLaneName)> {
        let listed = self.listed.get(id)?;
        let binding = listed.live.as_ref()?;
        let (lane, stream_lane) = live_lane(listed.body.kind())?;
        let keys = self
            .streams_by_item
            .get(&(binding.source_thread.clone(), binding.item_id.clone()))?;
        keys.iter()
            .filter(|key| binding_matches(binding, key, stream_lane))
            .max_by_key(|key| self.streams[*key].seq)
            .map(|key| (key, lane))
    }

    /// The stream a listed row shows right now: its bound stream while it streams, or after it settled while the
    /// committed text is older than its last text.
    fn showing_stream(&self, id: &str) -> Option<(&Stream, TextLaneName)> {
        let (key, lane) = self.bound_stream(id)?;
        let stream = &self.streams[key];
        let listed = &self.listed[id];
        (!stream.settled || stream.tick > listed.committed_tick).then_some((stream, lane))
    }

    /// True when no listed row binds this stream.
    fn unbound(&self, key: &StreamKey) -> bool {
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        !self.bindings.get(&item).is_some_and(|rows| {
            rows.iter().any(|id| {
                let listed = &self.listed[id];
                listed.live.as_ref().is_some_and(|b| {
                    live_lane(listed.body.kind())
                        .is_some_and(|(_, lane)| binding_matches(b, key, lane))
                })
            })
        })
    }

    /// A stream shown as its own row (`show_unlisted_replies`).
    fn unlisted_reply(&self, key: &StreamKey, stream: &Stream) -> bool {
        self.options.show_unlisted_replies
            && key.1 == StreamLane::Text
            && stream.kind == StreamKind::AssistantText
            && stream.nonblank
            && !self.listed.contains_key(&live_row_id(&key.0))
            && self.unbound(key)
    }

    /// Apply one drained core batch (hand every batch to every projector: changes of other scopes are skipped).
    pub fn apply_change_batch(&mut self, batch: &ChangeBatch) -> Result<(), ProjectionError> {
        if self.inert {
            return Ok(());
        }
        if let Some(expected) = self.change_revision
            && batch.from_revision != expected
        {
            return Err(ProjectionError::ChangeGap {
                expected,
                got: batch.from_revision,
            });
        }
        self.change_revision = Some(batch.revision);
        self.group += 1;
        let mut error = None;
        for change in &batch.changes {
            if change.scope() != &self.scope {
                continue;
            }
            if let Err(e) = self.apply_change(change)
                && error.is_none()
            {
                error = Some(e);
            }
            if self.inert {
                break;
            }
        }
        self.flush();
        error.map_or(Ok(()), Err)
    }

    fn apply_change(&mut self, change: &Change) -> Result<(), ProjectionError> {
        self.tick += 1;
        let tick = self.tick;
        match change {
            Change::TextReplaced {
                item,
                lane,
                kind,
                base,
                text,
                ..
            } => {
                let key = (item.clone(), *lane);
                let text_len = utf16_len(text);
                if *base > MAX_SAFE_INTEGER
                    || base
                        .checked_add(text_len)
                        .is_none_or(|end| end > MAX_SAFE_INTEGER)
                {
                    self.drop_stream(&key);
                    return Err(ProjectionError::TextMismatch {
                        item_id: item.item_id.clone(),
                    });
                }
                match self.streams.get_mut(&key) {
                    Some(stream) => {
                        if stream.settled {
                            // A new stream for the same key (a re-stream after a reset): a new generation, not finished.
                            self.next_seq += 1;
                            stream.seq = self.next_seq;
                            stream.finished = false;
                        }
                        stream.text = Utf16Text::new(*base, text);
                        stream.kind = kind.clone();
                        stream.tick = tick;
                        stream.settled = false;
                        stream.nonblank = nonblank(text);
                    }
                    None => self.insert_stream(
                        key.clone(),
                        kind.clone(),
                        Utf16Text::new(*base, text),
                        tick,
                        false,
                    ),
                }
                self.stream_text_changed(&key, None);
            }
            Change::TextAppended {
                item,
                lane,
                kind,
                offset,
                text,
                base,
                ..
            } => {
                let key = (item.clone(), *lane);
                let next_end = offset.checked_add(utf16_len(text));
                let continues = *offset <= MAX_SAFE_INTEGER
                    && *base <= MAX_SAFE_INTEGER
                    && next_end.is_some_and(|end| {
                        end <= MAX_SAFE_INTEGER
                            && self.streams.get(&key).is_some_and(|stream| {
                                stream.text.checked_end() == Some(*offset)
                                    && *base >= stream.text.base()
                                    && *base <= end
                            })
                    });
                if !continues {
                    self.drop_stream(&key);
                    return Err(ProjectionError::TextMismatch {
                        item_id: item.item_id.clone(),
                    });
                }
                let resumed = self.streams.get(&key).is_some_and(|stream| stream.settled);
                if resumed {
                    // A settled stream goes on: its rows' fields (streaming) and sources change, not just the text.
                    self.touch_stream_rows(&key);
                }
                let Some(stream) = self.streams.get_mut(&key) else {
                    return Ok(());
                };
                stream.text.push_str(text);
                let cut = *base > stream.text.base();
                if cut {
                    let keep = stream.text.end().saturating_sub(*base);
                    stream.text.keep_tail(keep);
                }
                stream.kind = kind.clone();
                stream.tick = tick;
                stream.settled = false;
                if cut {
                    stream.nonblank = nonblank(stream.text.as_str());
                } else if !stream.nonblank {
                    stream.nonblank = nonblank(text);
                }
                self.stream_text_changed(&key, Some((*offset, text.as_str(), *base)));
            }
            Change::ItemCleared { item, lane, .. } => {
                let key = (item.clone(), *lane);
                if let Some(stream) = self.streams.get_mut(&key) {
                    stream.settled = true;
                }
                if self.streams.contains_key(&key) {
                    self.touch_stream_rows(&key);
                    let shown_anywhere = !self.rows_showing(&key).is_empty()
                        || self.shown.contains_key(&live_row_id(item))
                        || self.unlisted_reply(&key, &self.streams[&key]);
                    if !shown_anywhere {
                        self.drop_stream(&key);
                    }
                }
            }
            Change::ToolOutputFinished { item, .. } => {
                let key = (item.clone(), StreamLane::ToolOutput);
                if let Some(stream) = self.streams.get_mut(&key) {
                    stream.finished = true;
                    let seq = stream.seq;
                    for id in self.rows_showing_bound(&key) {
                        let binding = self.listed.get(&id).and_then(|row| row.live.clone());
                        self.finished_latch.insert(id, (seq, binding));
                    }
                    self.touch_stream_rows(&key);
                }
            }
            Change::SourceReset { source_thread, .. } => {
                // Detach: keep what is shown until a new stream or newer committed text replaces it.
                let keys: Vec<StreamKey> = self
                    .streams
                    .keys()
                    .filter(|key| &key.0.source_thread == source_thread)
                    .cloned()
                    .collect();
                for key in keys {
                    if let Some(stream) = self.streams.get_mut(&key) {
                        stream.settled = true;
                    }
                    self.touch_stream_rows(&key);
                }
            }
            Change::ScopeRemoved { .. } => {
                self.inert = true;
            }
            Change::ResyncNeeded { .. } => {}
        }
        Ok(())
    }

    /// Show a stream's new text: a direct lane op on every shown row that shows it and holds exactly the text before
    /// this change (the streaming fast path: no structural pass), a fresh look for anything else.
    fn stream_text_changed(&mut self, key: &StreamKey, append: Option<(u64, &str, u64)>) {
        let item = (key.0.source_thread.clone(), key.0.item_id.clone());
        let mut targets: Vec<String> = Vec::new();
        if let Some(rows) = self.bindings.get(&item) {
            for id in rows {
                if self.bound_stream(id).is_some_and(|(k, _)| k == key) {
                    targets.push(id.clone());
                } else {
                    self.dirty.insert(id.clone());
                }
            }
        }
        let stream = &self.streams[key];
        let live_id = live_row_id(&key.0);
        if self.unlisted_reply(key, stream) || self.shown.contains_key(&live_id) {
            targets.push(live_id);
        }
        for id in targets {
            let lane = row_lane(key.1);
            let hidden_rule = self.listed.get(&id).is_some_and(|l| l.hide_while_blank)
                || !self.listed.contains_key(&id);
            let Some(shown) = self.shown.get(&id) else {
                self.structure = true;
                continue;
            };
            if hidden_rule && !self.streams[key].nonblank {
                // Went blank: hidden rows leave.
                self.structure = true;
                continue;
            }
            let stream = &self.streams[key];
            let mirrored = self.mirrors.get(&(id.clone(), lane)) == Some(&stream.seq);
            let op = match append {
                Some((offset, text, base))
                    if mirrored
                        && shown
                            .lane(lane)
                            .is_some_and(|l| l.end() == offset && l.base() <= base) =>
                {
                    Some(RowOp::AppendText {
                        id: id.clone(),
                        lane,
                        offset,
                        text: text.to_owned(),
                        base,
                    })
                }
                Some(_) => {
                    self.dirty.insert(id.clone());
                    None
                }
                None => {
                    // A replace (a new stream, or a restart): the body may change too (`streaming`, kind).
                    self.dirty.insert(id.clone());
                    if self.listed.contains_key(&id) {
                        Some(RowOp::ReplaceText {
                            id: id.clone(),
                            lane,
                            base: stream.text.base(),
                            text: stream.text.as_str().to_owned(),
                        })
                    } else {
                        self.structure = true;
                        None
                    }
                }
            };
            let seq = stream.seq;
            if let Some(op) = op {
                self.emit(op);
                self.mirrors.insert((id, lane), seq);
            }
        }
    }

    // ----- reconcile -----

    fn desired_body(&self, id: &str) -> Option<(RowBody, Option<(TextLaneName, &Stream)>)> {
        if let Some(listed) = self.listed.get(id) {
            let mut body = listed.body.clone();
            let bound = self
                .bound_stream(id)
                .map(|(key, lane)| (lane, &self.streams[key]));
            let showing = self.showing_stream(id).map(|(s, lane)| (lane, s));
            let latched = self
                .finished_latch
                .get(id)
                .filter(|(_, binding)| binding == &listed.live)
                .map(|(seq, _)| *seq);
            let tool_finished = match bound {
                Some((_, stream)) => stream.finished || latched == Some(stream.seq),
                None => latched.is_some(),
            };
            match (&mut body, bound, showing) {
                (RowBody::Tool { finished, .. }, _, _) if tool_finished => *finished = Some(true),
                (RowBody::Assistant { streaming, .. }, _, Some((_, stream))) => {
                    *streaming = Some(!stream.settled)
                }
                _ => {}
            }
            return Some((body, showing));
        }
        let (_, stream) = self.unlisted_by_id(id)?;
        Some((
            RowBody::Assistant {
                streaming: Some(!stream.settled),
                model: None,
                meta: None,
                actions: None,
            },
            Some((TextLaneName::Text, stream)),
        ))
    }

    /// The kind a wanted row has (listed rows by their body, unlisted replies are assistant rows).
    fn desired_kind(&self, id: &str) -> FeedRowKind {
        self.listed
            .get(id)
            .map_or(FeedRowKind::Assistant, |listed| listed.body.kind())
    }

    fn unlisted_by_id(&self, id: &str) -> Option<(&StreamKey, &Stream)> {
        self.streams.iter().find(|(key, stream)| {
            key.1 == StreamLane::Text
                && live_row_id(&key.0) == id
                && self.unlisted_reply(key, stream)
        })
    }

    fn desired_lane(&self, id: &str, lane: TextLaneName) -> Option<(u64, &str)> {
        if let Some((stream, live)) = self.showing_stream(id)
            && live == lane
        {
            return Some((stream.text.base(), stream.text.as_str()));
        }
        if let Some(listed) = self.listed.get(id) {
            let committed = match lane {
                TextLaneName::Text => listed.text.as_ref(),
                TextLaneName::Output => listed.output.as_ref(),
            };
            return committed.map(|l| (l.base, l.value.as_str()));
        }
        let (_, stream) = self.unlisted_by_id(id)?;
        (lane == TextLaneName::Text).then(|| (stream.text.base(), stream.text.as_str()))
    }

    fn visible(&self, id: &str) -> bool {
        match self.listed.get(id) {
            Some(listed) if listed.hide_while_blank => match self.showing_stream(id) {
                Some((stream, TextLaneName::Text)) => stream.nonblank,
                _ => listed.committed_nonblank,
            },
            Some(_) => true,
            None => false,
        }
    }

    fn desired_row(&self, id: &str) -> FeedRow {
        let (body, _) = self.desired_body(id).expect("desired rows exist");
        let lane = |name: TextLaneName| {
            body.kind()
                .has_lane(name)
                .then(|| self.desired_lane(id, name))
                .flatten()
                .map(|(base, text)| TextLane::new(base, text))
        };
        FeedRow {
            id: id.to_owned(),
            text: lane(TextLaneName::Text),
            output: lane(TextLaneName::Output),
            body,
        }
    }

    fn desired_order(&self) -> Vec<String> {
        let mut order = Vec::with_capacity(self.listed.len());
        for segment in &self.segments {
            match segment {
                Segment::Row(id) => {
                    if self.visible(id) {
                        order.push(id.clone());
                    }
                }
                Segment::Children { rows, .. } | Segment::Follows { rows, .. } => {
                    order.extend(rows.iter().cloned())
                }
                Segment::Card { id, held, .. } => {
                    if *held {
                        order.push(id.clone());
                    }
                }
            }
        }
        if self.options.show_unlisted_replies {
            let mut live: Vec<(u64, String)> = self
                .streams
                .iter()
                .filter(|(key, stream)| self.unlisted_reply(key, stream))
                .map(|(key, stream)| (stream.seq, live_row_id(&key.0)))
                .collect();
            live.sort();
            order.extend(live.into_iter().map(|(_, id)| id));
        }
        order
    }

    /// Bring what is shown to what is wanted: a keyed diff of the order when the structure may have changed, then the
    /// fields and lanes of every row marked for a fresh look.
    fn flush(&mut self) {
        if self.structure {
            self.structure = false;
            self.diff_order();
        }
        let dirty = std::mem::take(&mut self.dirty);
        for id in dirty {
            if self.shown.contains_key(&id) {
                self.sync_row(&id);
            }
        }
        self.group += 1;
    }

    fn sync_row(&mut self, id: &str) {
        let Some((body, _)) = self.desired_body(id) else {
            return;
        };
        let shown = &self.shown[id];
        if shown.body.kind() != body.kind() {
            // Kinds never change in place: the next structural pass moves it.
            self.structure = true;
            self.diff_order();
            return;
        }
        let mut ops = Vec::new();
        if shown.body != body {
            ops.push(RowOp::UpdateItem {
                row: FeedRow {
                    id: id.to_owned(),
                    body: body.clone(),
                    text: None,
                    output: None,
                },
            });
        }
        for &lane in body.kind().lanes() {
            if let Some(op) = lane_op(id, lane, shown.lane(lane), self.desired_lane(id, lane)) {
                ops.push(op);
            }
        }
        for op in ops {
            self.emit(op);
        }
        self.record_mirrors(id);
    }

    /// Note which stream each lane of a just-synced row mirrors.
    fn record_mirrors(&mut self, id: &str) {
        let showing = self
            .showing_stream(id)
            .map(|(stream, lane)| (stream.seq, lane));
        let unlisted = self.unlisted_by_id(id).map(|(_, stream)| stream.seq);
        for lane in [TextLaneName::Text, TextLaneName::Output] {
            let seq = match (showing, unlisted) {
                (Some((seq, l)), _) if l == lane => Some(seq),
                (None, Some(seq))
                    if lane == TextLaneName::Text && !self.listed.contains_key(id) =>
                {
                    Some(seq)
                }
                _ => None,
            };
            match seq {
                Some(seq) => self.mirrors.insert((id.to_owned(), lane), seq),
                None => self.mirrors.remove(&(id.to_owned(), lane)),
            };
        }
    }

    fn diff_order(&mut self) {
        self.structure = false;
        self.order_diffs += 1;
        let next = self.desired_order();
        if next == self.order
            && next
                .iter()
                .all(|id| Some(self.desired_kind(id)) == self.shown.get(id).map(|s| s.body.kind()))
        {
            return;
        }
        let old_at: HashMap<&str, usize> = self
            .order
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        // Rows in both lists with the same kind can stay; of those, the longest run already in order does.
        let mut kept: Vec<(usize, usize)> = Vec::new();
        for (new_i, id) in next.iter().enumerate() {
            if let Some(&old_i) = old_at.get(id.as_str()) {
                let same_kind = self.desired_kind(id) == self.shown[id].body.kind();
                if same_kind {
                    kept.push((new_i, old_i));
                }
            }
        }
        let olds: Vec<usize> = kept.iter().map(|&(_, old)| old).collect();
        let stable: HashSet<usize> = longest_increasing(&olds)
            .into_iter()
            .map(|i| kept[i].0)
            .collect();
        let stable_ids: HashSet<&str> = stable.iter().map(|&i| next[i].as_str()).collect();
        let removed: Vec<String> = self
            .order
            .iter()
            .filter(|id| !stable_ids.contains(id.as_str()))
            .cloned()
            .collect();
        let mut ops = Vec::new();
        if !removed.is_empty() {
            ops.push(RowOp::Remove { ids: removed });
        }
        let mut after: Option<String> = None;
        let mut group: Vec<FeedRow> = Vec::new();
        let mut group_after: Option<String> = None;
        for (i, id) in next.iter().enumerate() {
            if stable.contains(&i) {
                if !group.is_empty() {
                    ops.push(RowOp::Insert {
                        after_id: group_after.take(),
                        rows: std::mem::take(&mut group),
                    });
                }
            } else {
                if group.is_empty() {
                    group_after = after.clone();
                }
                group.push(self.desired_row(id));
                self.dirty.remove(id);
            }
            after = Some(id.clone());
        }
        if !group.is_empty() {
            ops.push(RowOp::Insert {
                after_id: group_after,
                rows: group,
            });
        }
        let inserted: Vec<String> = ops
            .iter()
            .filter_map(|op| match op {
                RowOp::Insert { rows, .. } => {
                    Some(rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect();
        for op in ops {
            self.emit(op);
        }
        for id in inserted {
            self.record_mirrors(&id);
        }
        debug_assert_eq!(self.order, next);
    }

    // ----- ops -----

    /// Queue an op and apply it to what the native feed will hold.
    fn emit(&mut self, op: RowOp) {
        match &op {
            RowOp::Insert { after_id, rows } => {
                self.counts.insert += 1;
                let at = after_id
                    .as_ref()
                    .and_then(|after| self.order.iter().position(|id| id == after))
                    .map_or(0, |i| i + 1);
                let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
                self.order.splice(at..at, ids);
                for row in rows {
                    self.show_row(row);
                }
            }
            RowOp::ResetWindow { rows } => {
                self.counts.reset_window += 1;
                self.order = rows.iter().map(|row| row.id.clone()).collect();
                let keep: HashSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
                self.shown.retain(|id, _| keep.contains(id.as_str()));
                self.markdown.retain(|id, _| keep.contains(id.as_str()));
                self.mirrors.retain(|(id, _), _| keep.contains(id.as_str()));
                for row in rows {
                    self.show_row(row);
                }
            }
            RowOp::AppendText {
                id,
                lane,
                offset,
                text,
                base,
            } => {
                self.counts.append_text += 1;
                let mut pure_append_from = None;
                if let Some(shown) = self.shown.get_mut(id) {
                    let held = shown.lane_mut(*lane).get_or_insert_with(Utf16Text::default);
                    debug_assert_eq!(held.end(), *offset);
                    if held.base() == 0 && *base == 0 {
                        pure_append_from = Some(held.as_str().len());
                    }
                    held.push_str(text);
                    if *base > held.base() {
                        let keep = held.end() - base;
                        held.keep_tail(keep);
                    }
                }
                if *lane == TextLaneName::Text {
                    // A pure append from base 0 feeds Markdown just the new text (no whole-text compare per token).
                    match (pure_append_from, self.markdown.get_mut(id.as_str())) {
                        (Some(before), Some(md)) if md.source().len() == before => md.push(text),
                        _ => self.follow_markdown(id),
                    }
                }
            }
            RowOp::ReplaceText {
                id,
                lane,
                base,
                text,
            } => {
                self.counts.replace_text += 1;
                if let Some(shown) = self.shown.get_mut(id) {
                    *shown.lane_mut(*lane) = Some(Utf16Text::new(*base, text));
                }
                if *lane == TextLaneName::Text {
                    self.follow_markdown(id);
                }
            }
            RowOp::UpdateItem { row } => {
                self.counts.update_item += 1;
                if let Some(shown) = self.shown.get_mut(&row.id) {
                    shown.body = row.body.clone();
                }
            }
            RowOp::Remove { ids } => {
                self.counts.remove += 1;
                let gone: HashSet<&str> = ids.iter().map(String::as_str).collect();
                self.order.retain(|id| !gone.contains(id.as_str()));
                for id in ids {
                    self.shown.remove(id);
                    self.markdown.remove(id);
                    for lane in [TextLaneName::Text, TextLaneName::Output] {
                        self.mirrors.remove(&(id.clone(), lane));
                    }
                }
            }
        }
        self.queue.push(op, self.group);
    }

    fn show_row(&mut self, row: &FeedRow) {
        let lane = |l: &Option<TextLane>| l.as_ref().map(|l| Utf16Text::new(l.base, &l.value));
        self.shown.insert(
            row.id.clone(),
            Shown {
                body: row.body.clone(),
                text: lane(&row.text),
                output: lane(&row.output),
            },
        );
        self.follow_markdown(&row.id);
    }

    /// Keep the row's Markdown equal to its shown `text` lane: a pure append is pushed, anything else replaces it.
    fn follow_markdown(&mut self, id: &str) {
        if !self.options.markdown {
            return;
        }
        let Some(shown) = self.shown.get(id) else {
            return;
        };
        if !matches!(
            shown.body.kind(),
            FeedRowKind::Assistant | FeedRowKind::Reasoning
        ) {
            return;
        }
        let text = shown.text.as_ref().map_or("", Utf16Text::as_str);
        let md = self.markdown.entry(id.to_owned()).or_default();
        if md.source() == text {
            return;
        }
        if text.starts_with(md.source()) {
            let from = md.source().len();
            md.push(&text[from..]);
        } else {
            let _ = md.set_text(text);
        }
    }
}
