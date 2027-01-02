//! Public data types, internal state structs, and pure helpers for [super::RowProjector].

use crate::cursor::{Utf16Text, byte_at_unit};
use crate::indexes::{
    ChildCard, FollowedThread, FollowedThreadKey, encode_remote_machine_thread_id, js_trim,
};
use crate::projection::row::{
    FeedRow, FeedRowKind, InvalidRowReason, RowBody, RowOp, TextLane, TextLaneName, WorkStatus,
};
use crate::scope::{ItemKey, StreamLane};
use crate::stream::StreamKind;
use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};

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

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct StreamKey(pub(super) ItemKey, pub(super) StreamLane);

/// Zero-allocation borrowed lookup key for `BTreeMap<StreamKey, _>`.
pub(super) trait StreamKeyLookup {
    fn key_parts(&self) -> (&str, Option<&str>, &str, StreamLane);
}

impl StreamKeyLookup for StreamKey {
    fn key_parts(&self) -> (&str, Option<&str>, &str, StreamLane) {
        (
            self.0.source_thread.as_str(),
            self.0.run_id.as_deref(),
            self.0.item_id.as_str(),
            self.1,
        )
    }
}

pub(super) struct StreamKeyBorrow<'a>(pub(super) &'a ItemKey, pub(super) StreamLane);

impl StreamKeyLookup for StreamKeyBorrow<'_> {
    fn key_parts(&self) -> (&str, Option<&str>, &str, StreamLane) {
        (
            self.0.source_thread.as_str(),
            self.0.run_id.as_deref(),
            self.0.item_id.as_str(),
            self.1,
        )
    }
}

impl PartialEq for dyn StreamKeyLookup + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.key_parts() == other.key_parts()
    }
}

impl Eq for dyn StreamKeyLookup + '_ {}

impl PartialOrd for dyn StreamKeyLookup + '_ {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for dyn StreamKeyLookup + '_ {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key_parts().cmp(&other.key_parts())
    }
}

impl<'a> Borrow<dyn StreamKeyLookup + 'a> for StreamKey {
    fn borrow(&self) -> &(dyn StreamKeyLookup + 'a) {
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ItemRef(pub(super) String, pub(super) String);

/// Zero-allocation borrowed lookup key for `HashMap<ItemRef, _>`.
pub(super) trait ItemRefLookup {
    fn pair(&self) -> (&str, &str);
}

impl ItemRefLookup for ItemRef {
    fn pair(&self) -> (&str, &str) {
        (self.0.as_str(), self.1.as_str())
    }
}

pub(super) struct ItemRefBorrow<'a>(pub(super) &'a str, pub(super) &'a str);

impl ItemRefLookup for ItemRefBorrow<'_> {
    fn pair(&self) -> (&str, &str) {
        (self.0, self.1)
    }
}

impl Hash for ItemRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pair().hash(state);
    }
}

impl PartialEq for dyn ItemRefLookup + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.pair() == other.pair()
    }
}

impl Eq for dyn ItemRefLookup + '_ {}

impl Hash for dyn ItemRefLookup + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pair().hash(state);
    }
}

impl<'a> Borrow<dyn ItemRefLookup + 'a> for ItemRef {
    fn borrow(&self) -> &(dyn ItemRefLookup + 'a) {
        self
    }
}

#[derive(Clone, Debug)]
pub(super) struct Stream {
    pub(super) kind: StreamKind,
    pub(super) text: Utf16Text,
    /// Order the stream first appeared in (newest wins a binding).
    pub(super) seq: u64,
    /// When its text last changed.
    pub(super) tick: u64,
    /// Cleared, or its source was reset: no more text is coming.
    pub(super) settled: bool,
    /// The tool output finished.
    pub(super) finished: bool,
    pub(super) nonblank: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Listed {
    pub(super) body: RowBody,
    pub(super) text: Option<TextLane>,
    pub(super) output: Option<TextLane>,
    pub(super) live: Option<LiveBinding>,
    pub(super) hide_while_blank: bool,
    /// When the committed lanes last changed.
    pub(super) committed_tick: u64,
    pub(super) committed_nonblank: bool,
    /// Child rows: the card and the Steer title the body was built with (compared by content: instance revisions
    /// restart with a new [CardIndexes], after a reconnect or an account switch).
    pub(super) card: Option<Box<(ChildCard, Option<String>)>>,
}

#[derive(Clone, Debug)]
pub(super) struct Shown {
    pub(super) body: RowBody,
    pub(super) text: Option<Utf16Text>,
    pub(super) output: Option<Utf16Text>,
}

impl Shown {
    pub(super) fn lane(&self, lane: TextLaneName) -> Option<&Utf16Text> {
        match lane {
            TextLaneName::Text => self.text.as_ref(),
            TextLaneName::Output => self.output.as_ref(),
        }
    }

    pub(super) fn lane_mut(&mut self, lane: TextLaneName) -> &mut Option<Utf16Text> {
        match lane {
            TextLaneName::Text => &mut self.text,
            TextLaneName::Output => &mut self.output,
        }
    }

    pub(super) fn to_row(&self, id: &str) -> FeedRow {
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
pub(super) enum Segment {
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
pub(super) fn live_lane(kind: FeedRowKind) -> Option<(TextLaneName, StreamLane)> {
    if kind.has_lane(TextLaneName::Text) {
        Some((TextLaneName::Text, StreamLane::Text))
    } else if kind.has_lane(TextLaneName::Output) {
        Some((TextLaneName::Output, StreamLane::ToolOutput))
    } else {
        None
    }
}

pub(super) fn row_lane(lane: StreamLane) -> TextLaneName {
    match lane {
        StreamLane::Text => TextLaneName::Text,
        StreamLane::ToolOutput => TextLaneName::Output,
    }
}

pub(super) fn nonblank(text: &str) -> bool {
    !js_trim(text).is_empty()
}

pub(super) fn binding_matches(binding: &LiveBinding, key: &StreamKey, lane: StreamLane) -> bool {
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
    let cleaned_excerpt =
        crate::internal_delivery::strip_citation_tags(&card.latest_answer_excerpt);
    let excerpt = js_trim(&cleaned_excerpt);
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

/// The op that turns the shown lane into `desired` (`None` when they are equal): an append when `desired` continues
/// what is shown, else a replace.
pub(super) fn lane_op(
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
