//! Content stream kinds, thread/inherited-history/card cursors, inbox and attention framing,
//! remote truncation, reset reasons, machine interest, browser tab owner, thread location and fork options.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{Epoch, ThreadId};
use crate::log::LogLine;

/// Kind of content streamed for an unfinished item (v1 RuntimeContentStreamKind).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContentStreamKind {
    AssistantText,
    ReasoningText,
    ReasoningSummaryText,
    PlanText,
    CommandOutput,
    FileChangeOutput,
    /// Path B: `html.render` tool argument `html` streaming fragment delta.
    WidgetHtml,
    Unknown,
}

/// Position in one thread's `goat.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCursor {
    pub epoch: Epoch,
    /// At most [crate::limits::MAX_SAFE_WIRE_INTEGER].
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
}

/// A page from one ancestor, retaining the source's identity and sequence space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InheritedHistorySegment {
    pub thread_id: ThreadId,
    pub epoch: Epoch,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub through: u64,
    pub context_lines: Vec<LogLine>,
    pub lines: Vec<LogLine>,
}

/// Inclusive position bound to the child generation and complete lineage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InheritedHistoryCursor {
    #[serde(with = "inherited_cursor_version")]
    #[ts(type = "1")]
    #[schemars(with = "u8", range(min = 1, max = 1))]
    pub v: u8,
    pub thread_id: ThreadId,
    pub epoch: Epoch,
    #[serde(with = "inherited_lineage_hash")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 64, max = 64),
        regex(pattern = r"^[0-9a-f]{64}$")
    )]
    pub lineage_hash: String,
    pub segment: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub through: u64,
}

mod inherited_cursor_version {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _, ser::Error as _};
    pub fn serialize<S: Serializer>(v: &u8, s: S) -> Result<S::Ok, S::Error> {
        if *v != 1 {
            return Err(S::Error::custom("invalid inherited cursor version"));
        }
        s.serialize_u8(*v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
        let v = u8::deserialize(d)?;
        if v != 1 {
            return Err(D::Error::custom("invalid inherited cursor version"));
        }
        Ok(v)
    }
}

mod inherited_lineage_hash {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _, ser::Error as _};
    fn valid(s: &str) -> bool {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        if !valid(v) {
            return Err(S::Error::custom("invalid lineage hash"));
        }
        s.serialize_str(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let v = String::deserialize(d)?;
        if !valid(&v) {
            return Err(D::Error::custom("invalid lineage hash"));
        }
        Ok(v)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InheritedHistoryStatus {
    Pending,
    Resolved,
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InheritedHistory {
    pub status: InheritedHistoryStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub detail: Option<String>,
    pub segments: Vec<InheritedHistorySegment>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "InheritedHistoryCursor")]
    pub next_cursor: Option<InheritedHistoryCursor>,
}

/// One settled turn that a `subscribe_thread` with `foldSettledTurns: true` replayed without its
/// intermediate lines (reasoning, tool calls and their output, commentary between them). The turn's
/// user input, run start and finish, checkpoint, approval and question pauses, file changes and its
/// answer still come as lines. The omitted lines all lie in `fromSeq..=toSeq`; `read_page` with
/// `before: toSeq + 1` and `limit: toSeq - fromSeq + 1` (paged by 500) returns that whole range,
/// including the lines the replay already sent, so a client merges by `seq`. The log is unchanged:
/// folding only chooses which replayed lines go out. The latest turn and any running turn are never
/// folded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FoldedTurnDigest {
    /// The turn's place among the turns this replay carried, oldest first, from 0.
    pub turn_index: u32,
    pub run_id: crate::RunId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub from_seq: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub to_seq: u64,
    /// Lines omitted from the range.
    pub omitted_items: u32,
    /// Their size as stored (JSONL bytes); the wire size of their frames is close to it.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub omitted_bytes: u64,
    /// `run.finished` minus `run.started` time; absent when either time does not parse.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub duration_ms: Option<u64>,
}

/// Boundary descriptor sent on `HostFrame::ThreadCaughtUp` when an over-budget thread replay
/// delivered the latest window first, omitting older sequence positions `from_seq..=to_seq`
/// (inclusive). Clients can request bounded slices inside this range on demand via
/// `ClientFrame::HistoryBackfill`. Sent by the host; newer hosts may add fields, which readers
/// ignore.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReplayGap {
    /// First omitted sequence number (inclusive, >= 1).
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(min = 1))]
    pub from_seq: u64,
    /// Last omitted sequence number (inclusive, >= `from_seq`).
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(min = 1))]
    pub to_seq: u64,
    /// Omitted sequence count (`1..=(to_seq - from_seq + 1)`).
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(min = 1))]
    pub omitted_count: u64,
    /// Cursor at the upper boundary (`cursor.seq == to_seq`) in this thread's epoch.
    pub cursor: ThreadCursor,
}

impl ReplayGap {
    fn is_valid(&self) -> bool {
        let Some(span) = self
            .to_seq
            .checked_sub(self.from_seq)
            .and_then(|d| d.checked_add(1))
        else {
            return false;
        };
        self.from_seq >= 1
            && self.omitted_count >= 1
            && self.omitted_count <= span
            && self.cursor.seq == self.to_seq
    }
}

impl Serialize for ReplayGap {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Out<'a> {
            #[serde(with = "crate::serde_util::safe_u64")]
            from_seq: u64,
            #[serde(with = "crate::serde_util::safe_u64")]
            to_seq: u64,
            #[serde(with = "crate::serde_util::safe_u64")]
            omitted_count: u64,
            cursor: &'a ThreadCursor,
        }
        if !self.is_valid() {
            return Err(serde::ser::Error::custom("invalid replay gap"));
        }
        Out {
            from_seq: self.from_seq,
            to_seq: self.to_seq,
            omitted_count: self.omitted_count,
            cursor: &self.cursor,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for ReplayGap {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            #[serde(with = "crate::serde_util::safe_u64")]
            from_seq: u64,
            #[serde(with = "crate::serde_util::safe_u64")]
            to_seq: u64,
            #[serde(with = "crate::serde_util::safe_u64")]
            omitted_count: u64,
            cursor: ThreadCursor,
        }
        let r = Raw::deserialize(d)?;
        let gap = Self {
            from_seq: r.from_seq,
            to_seq: r.to_seq,
            omitted_count: r.omitted_count,
            cursor: r.cursor,
        };
        if !gap.is_valid() {
            return Err(serde::de::Error::custom("invalid replay gap"));
        }
        Ok(gap)
    }
}

/// Position in the card stream: the local card index, plus (R-D, owner option B 2026-11-30) one position per
/// remote machine whose cards this subscription receives.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardCursor {
    pub epoch: Epoch,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub card_seq: u64,
    /// Remote machines, sorted by `nodeId` with no repeats, at most [MAX_CURSOR_REMOTES]; absent when empty
    /// (null is invalid). The host writes the list; the client sends it back exactly as received, so equal
    /// cursors are byte-equal. A remote card never moves the local `epoch` / `cardSeq`, and a local card
    /// never moves an entry. A host older than this ignores the field and serves local cards only.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "remote_list::deserialize",
        serialize_with = "remote_list::serialize"
    )]
    #[ts(optional, as = "Option<Vec<RemoteCardCursor>>")]
    #[schemars(length(max = 256), extend("uniqueItems" = true))]
    pub remotes: Vec<RemoteCardCursor>,
}

impl CardCursor {
    /// A cursor in the local card index only.
    pub fn local(epoch: Epoch, card_seq: u64) -> Self {
        Self {
            epoch,
            card_seq,
            remotes: Vec::new(),
        }
    }
}

/// At most this many remote machines in one card cursor or one truncation list.
pub const MAX_CURSOR_REMOTES: usize = 256;

/// Where the client stands in one remote machine's cards (R-D). Opaque to the client: the host numbers each
/// machine's cards in its own projection, so `cardSeq` keeps rising when that machine's store changes epoch
/// (the host sends that as card_changed / card_removed), and `epoch` changes only when the host's
/// projection of the machine starts over (a host restart), which makes an older cursor unservable. So
/// after a host restart every `includeRemote` subscription gets one machine-scoped `cards_reset` per machine
/// on its next resubscribe (unless the host keeps its projection on disk): expected, not an error.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("additionalProperties" = false))]
pub struct RemoteCardCursor {
    /// The machine (`MachineRef.nodeId`, the same rule).
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: String,
    /// The generation of the host's projection of that machine.
    pub epoch: Epoch,
    /// The host's seq in that machine's cards; a remote card's `cardSeq` on the wire is the same number.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub card_seq: u64,
}

/// One frame of an `inbox` snapshot split over several frames (C5-20; see `HostFrame::Inbox`).
/// Sent by the host; a newer host may add fields, which readers ignore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxPart {
    /// Names one snapshot within its subscription: 1-64 characters of `[A-Za-z0-9._-]`, opaque to
    /// the client, never reused for another snapshot on the same subscription.
    #[serde(deserialize_with = "inbox_snapshot_id")]
    #[schemars(length(min = 1, max = 64), regex(pattern = r"^[A-Za-z0-9._-]+$"))]
    pub snapshot_id: String,
    /// The part's position in its snapshot, from 0, rising by 1.
    pub index: u32,
    /// `true` on the snapshot's final part: the client then replaces its whole list.
    pub last: bool,
}

fn inbox_snapshot_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let id = String::deserialize(d)?;
    if id.is_empty()
        || id.len() > crate::limits::INBOX_SNAPSHOT_ID_MAX_CHARS
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(serde::de::Error::custom("invalid inbox snapshot id"));
    }
    Ok(id)
}

/// Attention events a subscription will never get (C5-22, lane E; see `HostFrame::Attention`): no
/// event numbered `from` to `to`, inclusive, will arrive. The range may include numbers that never
/// had an event (the host skips unused reserved numbers after a restart). `from <= to` (checked on
/// read and on write, so a host can't send a gap its readers refuse). Sent by the host; a newer host
/// may add fields, which readers ignore.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttentionGap {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub from: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub to: u64,
}

impl Serialize for AttentionGap {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Out {
            #[serde(with = "crate::serde_util::safe_u64")]
            from: u64,
            #[serde(with = "crate::serde_util::safe_u64")]
            to: u64,
        }
        if self.from > self.to {
            return Err(serde::ser::Error::custom("invalid attention gap"));
        }
        Out {
            from: self.from,
            to: self.to,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for AttentionGap {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(with = "crate::serde_util::safe_u64")]
            from: u64,
            #[serde(with = "crate::serde_util::safe_u64")]
            to: u64,
        }
        let r = Raw::deserialize(d)?;
        if r.from > r.to {
            return Err(serde::de::Error::custom("invalid attention gap"));
        }
        Ok(Self {
            from: r.from,
            to: r.to,
        })
    }
}

/// A remote machine whose cards the host holds or sends only in part (R-D): its projection is capped, so the
/// client sees fewer of that machine's cards than the machine has.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("additionalProperties" = false))]
pub struct RemoteCardsTruncated {
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: String,
    /// Cards of that machine the client does not get.
    #[serde(with = "omitted")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(min = 1))]
    pub omitted_cards: u64,
}

/// Lists keyed by `nodeId`: strictly increasing (sorted, no repeats), at most [MAX_CURSOR_REMOTES].
pub(super) trait ByNode {
    fn node(&self) -> &str;
}
impl ByNode for RemoteCardCursor {
    fn node(&self) -> &str {
        &self.node_id
    }
}
impl ByNode for RemoteCardsTruncated {
    fn node(&self) -> &str {
        &self.node_id
    }
}

/// A safe wire integer of at least 1 (the schema says the same).
mod omitted {
    use serde::{Deserializer, de};

    pub(super) use crate::serde_util::safe_u64::serialize;

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        match crate::serde_util::safe_u64::deserialize(d)? {
            0 => Err(de::Error::custom("invalid omitted count")),
            n => Ok(n),
        }
    }
}

pub(super) mod remote_list {
    use serde::{Deserialize, Deserializer, de};

    pub(in crate::subscribe) fn deserialize<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de> + super::ByNode,
    {
        let list = Vec::<T>::deserialize(d)?;
        if !valid(&list) {
            return Err(de::Error::custom("invalid remote list"));
        }
        Ok(list)
    }

    /// The same rule on write, so a host bug can't send a list every client refuses (lane C review).
    pub(in crate::subscribe) fn serialize<S, T>(list: &[T], s: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
        T: serde::Serialize + super::ByNode,
    {
        if !valid(list) {
            return Err(serde::ser::Error::custom("invalid remote list"));
        }
        serde::Serialize::serialize(list, s)
    }

    fn valid<T: super::ByNode>(list: &[T]) -> bool {
        list.len() <= super::MAX_CURSOR_REMOTES
            && list.windows(2).all(|w| w[0].node() < w[1].node())
    }
}

/// Why the host discards the client's state and replays from a checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResetReason {
    /// The log or index was rebuilt under a new epoch.
    EpochChanged,
    /// The cursor points past the end or is malformed.
    InvalidCursor,
    /// The thread folder no longer exists.
    ThreadMissing,
    /// More than [crate::limits::REPLAY_MAX_EVENTS] events or
    /// [crate::limits::REPLAY_MAX_BYTES] behind; the host sends the latest checkpoint instead.
    TooFarBehind,
}

crate::open_enum! {
    /// Remote interest: focus streams everything live, visible sends cards and status at most
    /// once per second, and summary receives only room summaries. R-D manages the connection.
    pub enum MachineInterest { Focus => "focus", Visible => "visible", Summary => "summary", }
}

crate::open_enum! {
    /// Result of locating a thread across linked machines.
    pub enum ThreadLocationOutcome { Local => "local", Remote => "remote", NotFound => "not_found", Ambiguous => "ambiguous", }
}

crate::open_enum! {
    /// The host's live view of who controls a browser tab.
    pub enum BrowserTabOwner { Person => "person", Agent => "agent", Indeterminate => "unknown", }
}

/// Location of a thread, including peers that could not answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLocation {
    pub thread_id: ThreadId,
    pub outcome: ThreadLocationOutcome,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::MachineRef")]
    pub machine: Option<crate::MachineRef>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "location_machines"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<crate::MachineRef>", length(max = 16))]
    pub owners: Option<Vec<crate::MachineRef>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "location_machines"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<crate::MachineRef>", length(max = 16))]
    pub unreachable: Option<Vec<crate::MachineRef>>,
    /// Machines that did not answer beyond the ones listed in `unreachable` (its 16-machine cap):
    /// absent when every machine that did not answer is listed (null is invalid).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "positive_count"
    )]
    #[ts(optional)]
    #[schemars(with = "u32", range(min = 1))]
    pub unreachable_omitted: Option<u32>,
}

/// `unreachableOmitted`: present only when some machine was left out, so 0 (like null) is invalid.
fn positive_count<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    match u32::deserialize(d)? {
        0 => Err(serde::de::Error::custom(
            "unreachableOmitted is absent when 0",
        )),
        n => Ok(Some(n)),
    }
}

fn location_machines<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<crate::MachineRef>>, D::Error> {
    let machines = Vec::<crate::MachineRef>::deserialize(d)?;
    if machines.len() > 16 {
        return Err(serde::de::Error::custom("too many machines"));
    }
    Ok(Some(machines))
}

/// Worktree contents to carry into a fork. Omission includes uncommitted changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForkWorktreeOptions {
    /// Whether uncommitted files are carried. Defaults to true.
    #[serde(default = "default_include_uncommitted")]
    #[ts(optional, as = "Option<bool>")]
    pub include_uncommitted: bool,
}

fn default_include_uncommitted() -> bool {
    true
}

#[cfg(test)]
mod replay_gap_tests {
    use super::*;

    #[test]
    fn replay_gap_validates_bounds_in_both_directions_and_ignores_unknown_fields() {
        let valid = ReplayGap {
            from_seq: 5,
            to_seq: 12,
            omitted_count: 8,
            cursor: ThreadCursor {
                epoch: Epoch::new("ep-1"),
                seq: 12,
            },
        };
        let encoded = serde_json::to_value(&valid).unwrap();
        assert_eq!(encoded["fromSeq"], 5);
        assert_eq!(encoded["toSeq"], 12);
        assert_eq!(encoded["omittedCount"], 8);
        assert_eq!(encoded["cursor"]["seq"], 12);

        // Forward-compatible: unknown fields from newer hosts are ignored.
        let mut with_extra = encoded.clone();
        with_extra["futureHint"] = serde_json::json!("ignored");
        let decoded: ReplayGap = serde_json::from_value(with_extra).unwrap();
        assert_eq!(decoded, valid);

        // Invalid: fromSeq > toSeq, omittedCount == 0, omittedCount > span, or cursor.seq != toSeq.
        for bad in [
            serde_json::json!({"fromSeq": 10, "toSeq": 9, "omittedCount": 1, "cursor": {"epoch": "e", "seq": 9}}),
            serde_json::json!({"fromSeq": 0, "toSeq": 5, "omittedCount": 5, "cursor": {"epoch": "e", "seq": 5}}),
            serde_json::json!({"fromSeq": 5, "toSeq": 10, "omittedCount": 0, "cursor": {"epoch": "e", "seq": 10}}),
            serde_json::json!({"fromSeq": 5, "toSeq": 10, "omittedCount": 7, "cursor": {"epoch": "e", "seq": 10}}),
            serde_json::json!({"fromSeq": 5, "toSeq": 10, "omittedCount": 6, "cursor": {"epoch": "e", "seq": 9}}),
        ] {
            assert!(
                serde_json::from_value::<ReplayGap>(bad.clone()).is_err(),
                "expected invalid ReplayGap to be rejected: {bad}"
            );
        }

        let bad_ser = ReplayGap {
            from_seq: 11,
            to_seq: 10,
            omitted_count: 1,
            cursor: ThreadCursor {
                epoch: Epoch::new("ep-1"),
                seq: 10,
            },
        };
        assert!(serde_json::to_value(&bad_ser).is_err());
    }
}
