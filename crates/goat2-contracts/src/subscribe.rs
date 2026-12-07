//! Subscriptions between the host and UI clients (WebSocket JSON frames).
//!
//! Two subscriptions only: `subscribeCards(after)` on the card index cursor `(epoch, cardSeq)`
//! and `subscribeThread(threadId, after)` on the thread cursor `(epoch, seq)`. A thread
//! subscription replays finished events, sends `thread.caught_up` once, then goes live,
//! including append-only text for items still streaming.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[path = "subscribe_pr.rs"]
mod subscribe_pr;
pub use subscribe_pr::valid_pull_request_search_cursor;
use subscribe_pr::{
    closed_pr_check_log, closed_pr_diff, closed_pr_diff_file_contents, closed_pr_linked_threads,
    closed_pr_search, closed_pr_timeline, closed_pr_workflow_runs,
};

#[path = "subscribe_pr_write.rs"]
mod subscribe_pr_write;
use subscribe_pr_write::*;

use crate::bot::{BotFace, BotProfile};
use crate::card::{FollowUpMode, FollowUpModeKnown, ThreadCard, ThreadKind, ThreadKindKnown};
use crate::ids::{BotId, Epoch, InputId, ItemId, RequestId, RunId, ThreadId};
use crate::log::{InputMode, InputModeKnown, LogLine, RequestOutcome, RequestOutcomeKnown};
use crate::memory::{
    MemoryEffectivePromptPreview, MemoryHistoryRun, MemoryHistoryRunKind, MemoryRevertResult,
    MemorySemanticStatus,
};
use crate::model::{
    ModelSelection, ProviderInteractionMode, ProviderInteractionModeKnown, RuntimeMode,
    RuntimeModeKnown,
};
use crate::turn_item::{BlobRef, ChatAttachment, ChatAttachmentTypeKnown, TurnItem};
use crate::{
    AcpRegistryPrepareResult, AcpRegistrySearchResult, ChannelListBotNotesResult,
    ProviderAuthResponse, ProviderAuthState, ProviderConfigPatch, ProviderEnvironmentPatch,
    ProviderInstallState, ProviderInstanceId, ServerProviderEntry,
};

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

fn start_project_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::ProjectId>, D::Error> {
    crate::ProjectText::deserialize(d).map(|id| Some(crate::ProjectId::new(id.as_str())))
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
trait ByNode {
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

mod remote_list {
    use serde::{Deserialize, Deserializer, de};

    pub(super) fn deserialize<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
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
    pub(super) fn serialize<S, T>(list: &[T], s: S) -> Result<S::Ok, S::Error>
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

/// Frames a client sends: subscriptions, then commands. Every command carries `reqId` (matched by
/// `command_result`) and `clientRequestId` (idempotency: the host applies one id once and replays
/// its result, refusals included). One exception: a refusal that the host marks as a passing
/// condition where it raises it, and that applied nothing (`not_available` / `unavailable` before
/// any effect, the terminal UI hold and wait refusals, `child_budget`), is not replayed, so a
/// retry with the same id runs again. A retry with the same id and different arguments is still
/// `idempotency_conflict`. `start_thread` with `text` replays a refusal of its own first message,
/// because the thread already exists by then. `handoff_take_over` and reads such as `list_refs`
/// run again as their frames say. Client-sent `reqId`, `clientRequestId` and `subId` are
/// non-empty and at most 256 UTF-16 units. Command responses echo `reqId`, so this keeps reply
/// envelopes small. JSON Schema counts code points rather than UTF-16 units; serde is
/// authoritative.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ClientFrame {
    /// Fetch the remote machine's new-thread choices. This is a read and is retried afresh.
    #[serde(deserialize_with = "closed_open_machine")]
    #[schemars(extend("additionalProperties" = false))]
    GetMachineNewThreadOptions {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(with = "ClosedMachineRef")]
        machine: crate::MachineRef,
    },
    /// Locate a thread on this host or its bound peers.
    #[serde(deserialize_with = "closed_locate_thread")]
    #[schemars(extend("additionalProperties" = false))]
    LocateThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
    },
    /// Open a remote machine. R-D handles remote connections; until then it is unavailable.
    #[serde(deserialize_with = "closed_open_machine")]
    #[schemars(extend("additionalProperties" = false))]
    OpenMachine {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(with = "ClosedMachineRef")]
        machine: crate::MachineRef,
    },
    /// Set the remote machine stream interest; R-D applies the level and connection policy.
    #[serde(deserialize_with = "closed_set_machine_interest")]
    #[schemars(extend("additionalProperties" = false))]
    SetMachineInterest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(with = "ClosedMachineRef")]
        machine: crate::MachineRef,
        level: MachineInterest,
    },
    /// Switch a remote machine on or off. Supported when its status includes `enabled`.
    #[serde(deserialize_with = "closed_set_machine_enabled")]
    #[schemars(extend("additionalProperties" = false))]
    SetMachineEnabled {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(with = "ClosedMachineRef")]
        machine: crate::MachineRef,
        enabled: bool,
    },
    /// Retry a supported bound remote machine immediately; advertised by its link status.
    #[serde(deserialize_with = "closed_retry_machine")]
    #[schemars(extend("additionalProperties" = false))]
    RetryMachine {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(with = "ClosedMachineRef")]
        machine: crate::MachineRef,
    },
    /// Subscribe to the entire live fleet snapshot, on subscribe and on change.
    #[serde(deserialize_with = "closed_subscribe_fleet")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeFleet {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Subscribe to compact fleet summaries and incremental deltas (`fleet_summary` then `fleet_delta`).
    #[serde(deserialize_with = "closed_subscribe_fleet_summary")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeFleetSummary {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Subscribe to every machine's provider limits (lane goat2_p6_fleet_usage): `fleet_usage` with
    /// every machine that has a reading, then `fleet_usage_delta` with only the machines whose
    /// readings changed or that left. Served when `host_status.fleetUsage` is true.
    #[serde(deserialize_with = "closed_subscribe_fleet_usage")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeFleetUsage {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Subscribe to this machine's paired phones (R-D, docs/design/mesh-phones.md): `phones` with the whole list on
    /// subscribe and on every change, `phone_pairing` when a phone is waiting for the person, `phone_pairing_ended`
    /// for every pairing's outcome (answered here, answered in another window, expired, full). On every subscribe
    /// (a reconnect included) the host sends the whole list, then one phone_pairing for each pairing still waiting, so
    /// a client that drops its pending pairings when it subscribes and shows what follows neither loses nor repeats a
    /// code; a pairing that ended while the client was away is simply not replayed. Local UI socket
    /// only: refused on a Pen-delivered stream (peer or phone). A host that serves no phones answers
    /// `not_available`; host_status.phones says whether it does.
    #[serde(deserialize_with = "closed_subscribe_phones")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribePhones {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Subscribe to durable artifact changes on this host (capability [crate::ARTIFACTS_CAPABILITY],
    /// `host_status.artifacts`; GOAT Artifacts P1-B): one `artifact_updated` per committed create,
    /// update, promote or delete. Send it only to a host that advertises the capability; a host with
    /// the artifact store off answers `not_available`. A client that never subscribes never receives
    /// `artifact_updated`.
    #[serde(deserialize_with = "closed_subscribe_artifacts")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeArtifacts {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Subscribe to the latest whole cleanup report; absent report means none yet.
    #[serde(deserialize_with = "closed_subscribe_storage_cleanup")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeStorageCleanup {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        /// Another Pen-linked machine's cleanup feed (only sent when `host_status.remoteStorage`
        /// is true: an older host drops the unknown field and would answer with its own feed).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Run a cleanup now. One run at a time: a request while a run is active joins it. Without
    /// `background` the answer waits for that run and carries its report (or its error); with
    /// `background` (only to a host whose `host_status.storageCleanupBackground` is true; older
    /// hosts refuse the field) it answers once the run is accepted, with the latest finished report
    /// and `storageCleanupRun`, and progress follows on the storage cleanup subscription.
    #[serde(deserialize_with = "closed_run_storage_cleanup")]
    #[schemars(extend("additionalProperties" = false))]
    RunStorageCleanup {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        background: bool,
        /// Run the cleanup on another Pen-linked machine (only sent when
        /// `host_status.remoteStorage` is true: an older host drops the unknown field and would
        /// clean itself). Clients send `background` with it; the run is followed on that
        /// machine's cleanup feed.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Seen records that the notice was shown; confirm starts removal. A stale preview answers conflict / preview_changed.
    /// `background` as on `run_storage_cleanup`: answer once the run is accepted instead of after it.
    #[serde(deserialize_with = "closed_respond_worktree_cleanup_preview")]
    #[schemars(extend("additionalProperties" = false))]
    RespondWorktreeCleanupPreview {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        preview_id: crate::storage_cleanup::CleanupPreviewId,
        response: crate::storage_cleanup::CleanupPreviewResponse,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        background: bool,
    },
    /// Inventory is a read: identical requests rescan. Repo is an absolute path; absent scans all
    /// registered projects. An unknown or unregistered repo is invalid_request. Repo is capped at
    /// 4096 UTF-16 units; overlong paths are refused with a fixed invalid_request error.
    #[serde(deserialize_with = "closed_list_worktrees")]
    #[schemars(extend("additionalProperties" = false))]
    ListWorktrees {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::worktree_inventory::path::optional",
            serialize_with = "crate::worktree_inventory::path::serialize_optional"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::ProjectText", extend("maxLength" = 4096))]
        repo: Option<crate::ProjectText>,
    },
    /// Refusals: busy and in_use (conflict); main_checkout, project_folder and unsaved_work
    /// and default_branch (failed_precondition); not_a_worktree and thread_not_found (not_found). Force overrides
    /// unsaved_work. Changed contents kept in trash are returned in recoverablePath. Path is capped
    /// at 4096 UTF-16 units; overlong paths are refused with a fixed invalid_request error.
    /// Exactly one of path and threadId is required (also on write); TypeScript cannot express this constraint here.
    #[serde(
        deserialize_with = "closed_remove_worktree",
        serialize_with = "write_remove_worktree"
    )]
    #[schemars(extend("additionalProperties" = false, "oneOf" = [{"required":["path"],"not":{"anyOf":[{"required":["threadId"]},{"required":["machine"]}]}}, {"required":["threadId"],"not":{"required":["path"]}}]))]
    RemoveWorktree {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(
            default,
            deserialize_with = "crate::worktree_inventory::path::optional"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::ProjectText", extend("maxLength" = 4096))]
        path: Option<crate::ProjectText>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        /// The thread's machine (host status `remoteRemoveWorktree`); only valid with threadId.
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        force: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        delete_branch: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        delete_unsaved_branch: Option<bool>,
    },
    /// A read: the same key asks again, without replay.
    #[serde(deserialize_with = "closed_get_thread_workspace_status")]
    #[schemars(extend("additionalProperties" = false))]
    GetThreadWorkspaceStatus {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one (host status `remoteThreadWorkspace`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Refusals: busy and snapshot_conflict -> conflict; not_a_worktree_thread -> failed_precondition; project_unavailable and thread_not_found -> not_found; git_failed, setup_failed, verify_failed -> internal or unavailable.
    #[serde(deserialize_with = "closed_restore_thread_workspace")]
    #[schemars(extend("additionalProperties" = false))]
    RestoreThreadWorkspace {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one (host status `remoteThreadWorkspace`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        mode: crate::storage_cleanup::WorkspaceRestoreMode,
    },
    /// Revert a thread's workspace to a recorded turn checkpoint, or undo the previous revert
    /// (`undo: true`). Answered by `command_result` with `value.checkpointRevert`.
    #[serde(deserialize_with = "closed_revert_checkpoint")]
    #[schemars(extend("additionalProperties" = false))]
    RevertCheckpoint {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        turn: Option<u32>,
        restore_files: bool,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        undo: Option<bool>,
    },
    SubscribeProviders {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Start the inbox feed (docs/structure/71 I-1, v1 `DecisionFeed`): the host sends `inbox` with
    /// every open item and again on each change, whole or (with `acceptParts`) in parts.
    /// A read failure (the host could not read the open items after a bounded retry) sends an
    /// `error` frame for this `subId` with code `store_error`, and the subscription stays open (C5-30):
    /// the client keeps its previous list (dropping an unfinished snapshot, as on any `error` frame),
    /// the host keeps retrying while the subscription is open, and the next good list replaces the
    /// old one. v1 retried a failed read for as long as anyone watched (DecisionFeed.ts:126-136 @
    /// 916b5ccc1b2). The inbox is a whole-list feed, so it can recover in place; the attention feed
    /// is a cursor feed and ends on such a failure instead.
    /// Approval handoffs (`RequestKind::Handoff` open requests) are ordinary items in this list: GOAT 2
    /// has no separate `handoffs` list or `handoffsTotal` (v1 DecisionInbox.ts:618, capped at 200 by
    /// openApprovalHandoffs.ts:14); the list is bounded by parts instead.
    SubscribeInbox {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        /// `true`: this client understands `inbox` frames with `part` (C5-20; absent-only, null is
        /// invalid). Absent or `false`: the host sends every `inbox` frame whole, as before, and
        /// never a `part`; an inbox too large for one frame (the host chooses its outgoing message
        /// limit; goat2-host uses [crate::limits::WS_MAX_CLIENT_MESSAGE_BYTES]) is never sent and
        /// never cut: the subscription gets an `error` frame for this `subId` (code
        /// `not_available`, sent once until a list fits again) and stays open, the client keeps its
        /// previous list, and the host sends the whole list again once one fits. A client that
        /// wants the list anyway unsubscribes and subscribes again with a new `subId` and
        /// `acceptParts: true`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        accept_parts: Option<bool>,
    },
    /// Start the bot attention feed (docs/structure/71 I-2, v1 channel attention stream): `attention`
    /// frames carry events whose `sequence` is greater than `afterSequence` (all when absent).
    /// A sequence never repeats and only grows. Numbers may be skipped (after a restart the host
    /// skips unused reserved numbers), so a missing number alone is not a loss. Events the host no
    /// longer keeps (it keeps a bounded recent window) or dropped are reported as an `attention`
    /// frame's `gap` (C5-22); the host reports one only when an event was really lost past the
    /// subscription's position.
    SubscribeAttention {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_opt"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "Option<u64>")]
        after_sequence: Option<u64>,
    },
    /// Start the settings feed: `settings` at subscribe and after each change.
    SubscribeSettings {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Start the usage ledger feed: sends `usage` on subscribe and whenever aggregated usage changes.
    SubscribeUsage {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Subscribe to live preview frames for a thread's active desktop computer-use window or
    /// GOAT browser tab (port of v1 `DesktopFrames.ts` @ `916b5ccc1b2`). Captures only while
    /// subscribed and while the privacy/redaction gate is open; unsubscribing stops capture.
    SubscribePreviewFrames {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host subscribes there and relays
        /// its frames (host status `remotePreview`), latest-only, with that machine's Pause,
        /// Private and Stop applied before any queued picture. A host before it refuses the field.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        /// Which live surface to watch (`desktop` or `browser`); absent defaults to `desktop`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::PreviewFrameSurface")]
        surface: Option<crate::PreviewFrameSurface>,
        /// Optional browser tab id when `surface == browser`; absent watches the thread's active tab.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
        tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present_client_frame_id"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        bundle_id: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present_client_frame_id"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        target: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 16, max = 960))]
        max_width: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        // Browser live view allows down to PREVIEW_FRAME_BROWSER_MIN_INTERVAL_MS (100 ms);
        // desktop CUA clamps to PREVIEW_FRAME_MIN_INTERVAL_MS (500 ms) in ViewerAsk::clamped.
        #[schemars(with = "u32", range(min = 100, max = 60000))]
        frame_interval_ms: Option<u32>,
    },
    /// Explicitly take interactive control of a live-view surface (paired human UI/phone only;
    /// never reachable from MCP/agents). Auto-released on disconnect, revocation, or release.
    LiveViewTakeControl {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        surface: crate::PreviewFrameSurface,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
        tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
    },
    /// Release interactive control of a live-view surface ("Give back"), releasing held keys and
    /// mouse buttons and restoring agent access.
    LiveViewReleaseControl {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        surface: crate::PreviewFrameSurface,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
        tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
    },
    /// Dispatch one paired-person interactive input event while holding an active live-view
    /// takeover lease (`live_view_take_control`). Refused `not_in_control` otherwise.
    LiveViewInput {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        surface: crate::PreviewFrameSurface,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenRelayTabId")]
        tab_id: Option<crate::screen_relay::ScreenRelayTabId>,
        event: crate::LiveViewInputEvent,
    },
    /// One-shot read of the multi-window usage ledger snapshot. Answered by `command_result` with
    /// `value.usageLedger` (never deduped or stored).
    QueryUsage {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        refresh: Option<bool>,
    },
    #[serde(deserialize_with = "closed_keybindings_get")]
    #[schemars(extend("additionalProperties" = false))]
    ClientSettingsGet {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    #[serde(deserialize_with = "closed_client_settings_update")]
    #[schemars(extend("additionalProperties" = false))]
    ClientSettingsUpdate {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        patch: crate::ClientPreferencesPatch,
    },
    /// Read this machine's custom keyboard shortcuts (Settings > Shortcuts; `<dataDir>/keybindings.json`).
    /// Answered by `command_result` with `value.keybindings` (the custom rules in file order; `[]` when
    /// there are none) and `value.keybindingsConfigPath`. Local UI connections only; clients send it only
    /// when `host_status.keybindings` is true.
    #[serde(deserialize_with = "closed_keybindings_get")]
    #[schemars(extend("additionalProperties" = false))]
    KeybindingsGet {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Measure logical storage usage on this host when `storageMeasure` is advertised.
    #[serde(deserialize_with = "closed_measure_storage")]
    #[schemars(extend("additionalProperties" = false))]
    MeasureStorage {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Replace this machine's custom keyboard shortcuts with `rules`, in order (GOAT 1
    /// `server.upsertKeybinding` / `removeKeybinding` both end in one whole-file write). The host
    /// writes the file atomically, answers `command_result` with the saved `value.keybindings` and
    /// `value.keybindingsConfigPath`, and sends `keybindings_updated` to every local UI connection.
    /// Rules outside [crate::keybindings_bounds_error]'s bounds are refused `invalid_params`, and a
    /// file the host cannot safely overwrite (newer schema, unreadable) `not_available`; nothing is
    /// written then. With `ifAbsent: true` the host writes only when the file does not exist yet (a
    /// browser profile moving the shortcuts it kept before the host did) and otherwise answers the rules
    /// already in the file, unchanged. Local UI connections only, sent only when
    /// `host_status.keybindings` is true.
    #[serde(deserialize_with = "closed_keybindings_save")]
    #[schemars(extend("additionalProperties" = false))]
    KeybindingsSave {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(max = 256))]
        rules: Vec<crate::KeybindingEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        if_absent: Option<bool>,
    },
    /// Subscribe to the whole list of live projects in stored order. Sent on subscribe and change.
    #[serde(deserialize_with = "closed_subscribe_projects")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeProjects {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    #[serde(deserialize_with = "closed_subscribe_project_clones")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeProjectClones {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    #[serde(deserialize_with = "closed_clone_project")]
    #[schemars(extend("additionalProperties" = false))]
    CloneProject {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        remote_url: crate::ProjectText,
        destination_path: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::ProjectText")]
        title: Option<crate::ProjectText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::SourceControlCloneProtocol")]
        protocol: Option<crate::SourceControlCloneProtocol>,
    },
    #[serde(deserialize_with = "closed_cancel_project_clone")]
    #[schemars(extend("additionalProperties" = false))]
    CancelProjectClone {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        clone_id: String,
    },
    /// Create a project (the UI's add project; C5-15). The fields and rules of
    /// [crate::ProjectCreateInput] (v1 `project.create`, `apps/server/src/mcp/toolkits/project/tools.ts:96-101`,
    /// `ProjectCreatePayload` `packages/contracts/src/project.ts:194-200` @ 916b5ccc1b2) laid flat in the
    /// frame, decoded by the same decoder: the same field types and bounds, `defaultModelSelection`
    /// absent or null for none, the other optional fields absent-only (the real host refuses a
    /// non-null `defaultModelSelection` here with `invalid_request` / `project_invalid`, as v1
    /// records none at create: set it with `update_project`). The input's own retry key is
    /// this frame's `clientRequestId`. Without `workspaceRoot` GOAT creates a Git repository from the
    /// title in its own projects folder; a folder that another live project has is refused.
    ///
    /// Answered by `command_result` with `value.projectCreated`; the new project then arrives on
    /// `subscribe_projects`. The four project frames refuse with v1's `ProjectServiceError` tags
    /// (`ProjectService.ts:64-103`) in snake case: `not_found` / `project_not_found`, `conflict` /
    /// `project_conflict` (another live project has the folder), `failed_precondition` /
    /// `project_not_empty` (`delete_project` of a project with threads, without `force`),
    /// `invalid_request` / `project_invalid`, and `unavailable` / `project_operation` (v1
    /// `ProjectOperationError`, mapped to unavailable: a missing or non-directory folder, or the
    /// projects store could not be read or written). The codes are GOAT 2's choice; v1's MCP layer
    /// maps `ProjectOperationError` to `unavailable` and the other four to `invalid_request` (`apps/server/src/mcp/toolkits/project/handlers.ts:23-34`).
    /// The real host serves all four (P5-P, goat2 0b589a78fec). Two cases still answer
    /// `unavailable` / `not_available` through normal deduplication until P5-P's next slices: a
    /// `create_project` without `workspaceRoot` (v1 starts a title-only project in its managed
    /// projects folder) and a forced `delete_project` of a project that still has threads (the
    /// cascade through thread delete).
    /// A host whose `projects.json` could not be opened at start answers every project frame
    /// `unavailable` / `not_available` until it restarts; `project_operation` is a store failure
    /// after the store opened.
    #[serde(deserialize_with = "closed_create_project")]
    #[schemars(extend("additionalProperties" = false))]
    CreateProject {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        title: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::ProjectText")]
        workspace_root: Option<crate::ProjectText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        create_workspace_root_if_missing: Option<bool>,
        /// Absent or null: no default model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable, as = "Option<crate::project_ops::ClosedModelSelection>")]
        #[schemars(with = "Option<crate::project_ops::ClosedModelSelection>")]
        default_model_selection: Option<ModelSelection>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Vec<crate::project_ops::ClosedProjectScript>")]
        scripts: Option<Vec<crate::ProjectScript>>,
        /// Another machine of this fleet does the add (lane RP, mesh capability
        /// `ui_remote_panels.add_project/1`); absent or this machine: this host. Phones never send it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Change a project (project settings; C5-15). The fields of [crate::ProjectUpdateInput] (v1
    /// `project.update`, tools.ts:108, `ProjectUpdatePayload` project.ts:203-222) laid flat and decoded by
    /// its decoder, with its nullability: an absent field stays as it is; `defaultModelSelection`,
    /// `projectIcon`, `faviconPath` and `defaultThreadEnvMode` take null to clear; the others are
    /// absent-only. `archived: false` brings an archived project back. Answered by `value.project`, the
    /// updated project, which then arrives on `subscribe_projects`. Refusals as `create_project`.
    #[serde(deserialize_with = "closed_update_project")]
    #[schemars(extend("additionalProperties" = false))]
    UpdateProject {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        project_id: crate::ProjectId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::ProjectText")]
        title: Option<crate::ProjectText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::ProjectText")]
        workspace_root: Option<crate::ProjectText>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(
            optional,
            as = "Option<Option<crate::project_ops::ClosedModelSelection>>"
        )]
        #[schemars(with = "Option<crate::project_ops::ClosedModelSelection>")]
        default_model_selection: Option<Option<ModelSelection>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        auto_pull: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        repository_actions_enabled: Option<bool>,
        /// Only the known icon kinds (v1 `ProjectIconOverride`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Option<crate::project_ops::ClosedProjectIcon>")]
        project_icon: Option<Option<crate::KnownProjectIcon>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Option<crate::ProjectText>")]
        favicon_path: Option<Option<crate::ProjectText>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Option<crate::card::ThreadEnvModeKnown>")]
        default_thread_env_mode: Option<Option<crate::card::ThreadEnvModeKnown>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Vec<crate::project_ops::ClosedProjectScript>")]
        scripts: Option<Vec<crate::ProjectScript>>,
        /// Pinned projects lead project pickers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        pinned: Option<bool>,
        /// Archived projects leave pickers; threads and files are kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        archived: Option<bool>,
    },
    /// Delete a project (C5-15) with the rules of [crate::ProjectDeleteInput] (v1 `project.delete`,
    /// tools.ts:113-117): a project with threads needs `force: true`, which deletes its threads first
    /// (card subscribers receive `card_removed` for each); the repository directory stays. Answered by
    /// `value.project`, the deleted project (`deletedAt` set); `subscribe_projects` then no longer lists
    /// it. Refusals as `create_project`.
    #[serde(deserialize_with = "closed_delete_project")]
    #[schemars(extend("additionalProperties" = false))]
    DeleteProject {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        project_id: crate::ProjectId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        force: Option<bool>,
    },
    /// Open a folder as a project (a folder dropped on the sidebar, `goat <dir>`; C5-15): GOAT 2's host
    /// step for v1's `open-workspace` activation (v1 `apps/web/src/components/sidebar/SidebarFolderDrop.tsx:60-86`
    /// -> `apps/web/src/hooks/useOpenLocalWorkspace.ts:25` -> `apps/web/src/desktopAppActivation.ts:57-91`;
    /// `goat <dir>` builds the same request in `apps/server/src/cli/app.ts:253-258` @ 916b5ccc1b2).
    ///
    /// v1's client looks the folder up among its projects (`findProjectByPath`,
    /// `packages/client-runtime/src/state/projects.ts:124-136`: whitespace and trailing separators
    /// trimmed, Windows drive and UNC paths compared without case) and creates a project when none has
    /// it. GOAT 2's host does it in one step, as v1's server `ProjectService.bootstrap` does
    /// (`ProjectService.ts:531-537`): the folder is normalized as `create_project` normalizes a root
    /// (`getByWorkspaceRoot`, `ProjectService.ts:392-410`: trimmed, a leading `~` expanded, made absolute,
    /// it must exist, symlinks resolved) and a project that is not deleted and names the same folder is
    /// answered with `created: false`. An archived one is unarchived first, as v1's open does
    /// (`useOpenLocalWorkspace.ts:80-86`). Otherwise a project is created with v1's values
    /// (`useOpenLocalWorkspace.ts:55-64`): the title is the folder's last path segment after trimming
    /// whitespace and trailing separators (`inferProjectTitleFromPath`, `projects.ts:149-157`; the
    /// whole path when it has none, as `/`), `createWorkspaceRootIfMissing` false, no default model,
    /// no scripts; it is answered with `created: true`. A missing folder is refused as `create_project`
    /// refuses it. Opening a thread in the project is the client's next step (v1
    /// `desktopAppActivation.ts:93-111`).
    ///
    /// Answered by `value.projectOpened`; a created or unarchived project then arrives on
    /// `subscribe_projects`. Refusals as `create_project`.
    #[serde(deserialize_with = "closed_open_project_folder")]
    #[schemars(extend("additionalProperties" = false))]
    OpenProjectFolder {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        workspace_root: crate::ProjectText,
        /// Another machine of this fleet does the add (lane RP, mesh capability
        /// `ui_remote_panels.add_project/1`); absent or this machine: this host. Phones never send it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Subscribe to whole live host pressure, disk and admission snapshots on subscribe and change.
    /// This feed is never stored; unsubscribe ends it. A queued thread in waitingThreadIds shows
    /// "This Mac is busy" and the pressure reasons.
    #[serde(deserialize_with = "closed_subscribe_host_status")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeHostStatus {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Change host settings; absent fields stay as they are. Answered by `command_result`.
    UpdateSettings {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        goat_bot_alerts: Option<crate::attention::GoatBotAlertsKnown>,
        /// Absent leaves cleanup settings unchanged.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "cleanup_patch_present"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::storage_cleanup::StorageCleanupSettingsPatch")]
        storage_cleanup: Option<crate::storage_cleanup::StorageCleanupSettingsPatch>,
        /// Null clears the override; absent leaves it unchanged.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "cleanup_patch_nullable"
        )]
        #[ts(optional)]
        #[schemars(with = "Option<crate::storage_cleanup::WorktreeCleanupPatch>")]
        worktree_cleanup: Option<Option<crate::storage_cleanup::WorktreeCleanupPatch>>,
        /// Replaces [crate::HostSettings::snooze_presets] (C5-32; at most
        /// [crate::limits::MAX_SNOOZE_PRESETS], known days only; `[]` empties the menu as in v1).
        /// Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::snooze::list::deserialize_input"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<crate::SnoozePresetInput>", length(max = 8))]
        snooze_presets: Option<Vec<crate::SnoozePresetInput>>,
        /// Sets [crate::HostSettings::snooze_limited_threads]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        snooze_limited_threads: Option<bool>,
        /// Sets [crate::HostSettings::auto_resume_limited_threads]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        auto_resume_limited_threads: Option<bool>,
        /// Sets [crate::HostSettings::keep_awake_while_agents_work] (C5-35). Absent leaves it; null is
        /// invalid. A person's setting: this frame is the only way to change it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        keep_awake_while_agents_work: Option<bool>,
        /// Sets [crate::HostSettings::lan_connections] (docs/design/pen-lan-off.md). Absent leaves it; null is
        /// invalid. A person's setting: this frame is the only way to change it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        lan_connections: Option<bool>,
        /// Sets [crate::HostSettings::automatic_runtime_updates]. Absent leaves it; null is invalid.
        /// A person's setting: this frame is the only way to change it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        automatic_runtime_updates: Option<bool>,
        /// Sets [crate::HostSettings::automatic_server_updates]. Absent leaves it; null is invalid.
        /// A person's setting: this frame is the only way to change it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        automatic_server_updates: Option<bool>,
        /// Sets [crate::HostSettings::computer_use_enabled]. Absent leaves it; null is invalid.
        /// A person's setting: when false, computer use fails closed on the host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        computer_use_enabled: Option<bool>,
        /// Sets [crate::HostSettings::cua_strict_input_guards]. Absent leaves it; null is invalid.
        /// A person's setting (`DF-411`): controls whether strict input guards restrict agents.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        cua_strict_input_guards: Option<bool>,
        /// Sets [crate::HostSettings::show_agent_cursor]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        show_agent_cursor: Option<bool>,
        /// Sets [crate::HostSettings::cursor_name_label]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::settings::CursorNameLabel")]
        cursor_name_label: Option<crate::settings::CursorNameLabel>,
        /// Sets [crate::HostSettings::cursor_window_border]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        cursor_window_border: Option<bool>,
        /// Sets [crate::HostSettings::memory_enabled]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        memory_enabled: Option<bool>,
        /// Sets [crate::HostSettings::memory_sync_enabled]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        memory_sync_enabled: Option<bool>,
        /// Sets [crate::HostSettings::memory_episodic_retention]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::memory::MemoryEpisodicRetention")]
        memory_episodic_retention: Option<crate::memory::MemoryEpisodicRetention>,
        /// Sets [crate::HostSettings::memory_dream_enabled]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        memory_dream_enabled: Option<bool>,
        /// Sets [crate::HostSettings::memory_dream_require_l1_approval]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        memory_dream_require_l1_approval: Option<bool>,
        /// Sets [crate::HostSettings::memory_semantic_enabled]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        memory_semantic_enabled: Option<bool>,
        /// Sets [crate::HostSettings::automatic_git_fetch_interval] (milliseconds; 0 = off).
        /// Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::settings::automatic_git_fetch_interval::deserialize_present"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(max = 86_400_000))]
        automatic_git_fetch_interval: Option<u32>,
        /// Sets [crate::HostSettings::sidebar_auto_settle_on_merge]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        sidebar_auto_settle_on_merge: Option<bool>,
        /// Sets [crate::HostSettings::sidebar_auto_settle_keep_pull_requests]. Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        sidebar_auto_settle_keep_pull_requests: Option<bool>,
        /// Sets [crate::HostSettings::new_worktrees_start_from_origin]. Absent leaves it as it is;
        /// null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        new_worktrees_start_from_origin: Option<bool>,
        /// Sets [crate::HostSettings::text_generation_model_selection]. Absent leaves it; null is
        /// invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::ModelSelection")]
        text_generation_model_selection: Option<crate::ModelSelection>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::SourceControlWritingStyle")]
        source_control_writing_style: Option<crate::SourceControlWritingStyle>,
        /// Replaces the host-to-login GitHub account choices; an empty map clears them.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "std::collections::BTreeMap<String, String>")]
        github_account_choices: Option<std::collections::BTreeMap<String, String>>,
        /// Atomically set or clear one host's GitHub account choice.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "std::collections::BTreeMap<String, Option<String>>")]
        github_account_choice_patch: Option<std::collections::BTreeMap<String, Option<String>>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::settings::source_control_instructions::deserialize_present"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        source_control_custom_instructions: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        follow_change_request_templates: Option<bool>,
        /// Sets [crate::HostSettings::thread_title_instructions] (trimmed, bounded the same way; ""
        /// clears it). Absent leaves it; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::settings::title_instructions::deserialize_present"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(max = 4096))]
        thread_title_instructions: Option<String>,
        /// Sets [crate::HostSettings::disabled_global_skills]. Absent leaves it as it is; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<String>")]
        disabled_global_skills: Option<Vec<String>>,
        /// Sets [crate::HostSettings::agent_tool_listing]. Absent leaves it as it is; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::skills_mcp::AgentToolListing")]
        agent_tool_listing: Option<crate::skills_mcp::AgentToolListing>,
        /// Sets [crate::HostSettings::enable_agent_theme_writes]. Absent leaves it as it is; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        enable_agent_theme_writes: Option<bool>,
        /// Sets [crate::HostSettings::disabled_built_in_skills]. Absent leaves it as it is; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<String>")]
        disabled_built_in_skills: Option<Vec<String>>,
        /// Sets [crate::HostSettings::provider_order] (goat-si/goat#4257): at most
        /// [crate::MAX_PROVIDER_ORDER] provider instance ids, each listed once; `[]` returns to the
        /// built-in order. Absent leaves it; null is invalid. A person's setting: this frame is the
        /// only way to change it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::settings::provider_order::deserialize_present"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(max = 128))]
        provider_order: Option<Vec<String>>,
        /// Replace the pull request watch policy; absent leaves it unchanged.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::PullRequestWatchPolicy")]
        pull_request_watch_policy: Option<crate::PullRequestWatchPolicy>,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Create or update an external MCP server (W4-3). Secret `env`/`headers` values are write-only,
    /// persisted in `FileSecretStore` only, digested in the command dedupe cache, and never stored in
    /// `settings.json` or echoed on `HostFrame::Settings`. This host only: its command, arguments,
    /// URL and secret values can hold credentials, which never cross Pen 2 (another machine's
    /// servers change through `patch_mcp_server`).
    UpsertMcpServer {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        name: String,
        server: crate::skills_mcp::McpServerInput,
        /// Add or change this MCP server on another Pen-linked machine (only sent when
        /// `host_status.remoteMcpEdit` is true): that machine stores it; the secret values travel
        /// once, are written only into that machine's secret store and are never echoed back.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Turn an existing external MCP server on or off and drop stored keys (`env` names or header
    /// names), keeping everything else as stored. Carries no command, argument, URL or secret text,
    /// so it is the one MCP server edit that may target another machine (`machine`, host status
    /// `remoteSkillsMcp`). Answered with an empty value; the settings feed shows the result.
    PatchMcpServer {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        name: String,
        /// New `enabled` value. Absent leaves it as it is; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        enabled: Option<bool>,
        /// Stored keys to delete with their secrets. A name the server does not have is ignored.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        #[schemars(length(max = 64))]
        remove_keys: Vec<String>,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSkillsMcp` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Remove an external MCP server and delete all of its stored secrets from `FileSecretStore`.
    RemoveMcpServer {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        name: String,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSkillsMcp` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Rescan skills across workspace (when `threadId` or `cwd` is provided), `<dataDir>/skills`,
    /// and user-global skill roots (`~/.gemini/config/skills`, `~/.codex/skills`, `~/.claude/skills`,
    /// `~/.agents/skills`), deduplicated in exact send-path precedence order.
    RescanGlobalSkills {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        /// Optional active thread whose workspace (`cwd`) skill roots are included ahead of global
        /// skill roots. Absent-only.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        /// The thread's machine when it runs on another one: this host asks that machine for the
        /// thread's skills (its global and workspace skill roots; `cwd` is not sent) (host status
        /// `remoteSkills`). A host before it refuses the field. Without `threadId`: that machine's
        /// own global skill inventory (Settings > Skills & MCP, host status `remoteSkillsMcp`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        /// Optional absolute workspace directory whose local skill roots are included ahead of
        /// global skill roots when `threadId` is omitted or has no cwd. Absent-only.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 4096))]
        cwd: Option<String>,
        /// When `true`, also append named built-in skills (`goat-discipline`, `goat-docs`) at
        /// lowest precedence after disk roots. Absent-only.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_built_in: Option<bool>,
    },
    /// Remove a global skill (`goat:<folder>`) from `<dataDir>/skills` without following symlinks
    /// and return the updated inventory.
    RemoveGlobalSkill {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        name: String,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSkillsMcp` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// The person's answer to a `secret` request (docs/structure/71 I-3). The value is never logged,
    /// stored in goat.jsonl, kept in the dedupe cache or echoed; the host hands it to the asking
    /// thread without writing it to the log. Answered by `command_result`: ok, or an error whose
    /// `reason` is a [crate::secret::SecretRequestFailureReason] value when the answer itself failed
    /// (v1 `secretRequest.ts:53-84`), or one of the generic command reasons every command can return
    /// (`not_available`, `invalid_request`, `thread_not_found`, `request_not_found`). Until lanes E
    /// and P2-E deliver answers, the host refuses every answer with `not_available`.
    AnswerSecretRequest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host sends the answer to that
        /// machine only, over the direct peer link, before any cache (host status
        /// `remoteSecretAnswers`). A host before it refuses the field.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        request_id: crate::ids::RequestId,
        answer: crate::secret::SecretRequestAnswer,
    },
    /// List metadata-only descriptors for host-managed secrets. Never returns raw secret values.
    ListSecrets {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Create a host-managed secret in the owner-only local vault and return its metadata entry.
    /// Raw secret bytes are never logged, cached in the dedupe store, or echoed in any reply or error.
    CreateSecret {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        name: String,
        scope: crate::secret::SecretScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        domain: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
        value: crate::secret::SecretPlaintext,
    },
    /// Rotate the stored value of an existing host-managed secret and return its updated metadata.
    /// Raw secret bytes are never logged, cached in the dedupe store, or echoed in any reply or error.
    RotateSecret {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        id: String,
        value: crate::secret::SecretPlaintext,
    },
    /// Revoke and delete a host-managed secret by id.
    RevokeSecret {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        id: String,
    },
    /// Slack channel settings (Settings > Channels > Slack); served when `host_status.slackChannel`.
    /// A `configure` op carries write-only tokens: never log or persist this frame.
    SlackChannel {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        request: crate::slack::SlackChannelOp,
    },
    UpdateBot {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        purpose: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        face: Option<BotFace>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        default_model_selection: Option<ModelSelection>,
        /// v1 `BotInstructions`: at most 16384 characters (as `BotProfile.instructions`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::instructions"
        )]
        #[ts(optional, as = "Option<String>")]
        #[schemars(with = "Option<String>", length(max = 16384))]
        instructions: Option<String>,
        /// Bidirectional shared-memory isolation (`BotProfile.exclude_shared_memory`): when true the
        /// bot reads and writes only `bots/<botId>/` memory.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        exclude_shared_memory: Option<bool>,
        /// Replaces this bot's session capability selection when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        capabilities: Option<crate::bot::BotSessionCapabilities>,
        /// `BotProfile.tools` (v1 `ChannelUpdateBotInput.tools`): absent leaves them unchanged.
        /// Narrowing them ends the bot's running work (`run.finished` `stoppedBy:
        /// "tools_changed"`) and replaces its session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        tools: Option<crate::bot::BotTools>,
        /// Replaces `BotProfile.approvedFallbacks` (an empty list clears it); absent keeps it.
        /// Checked against the bot's model after this change ([crate::validate_approved_fallbacks]):
        /// `invalid_request` names the entry that fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        approved_fallbacks: Option<Vec<crate::ApprovedFallback>>,
    },
    /// Archive a member bot: stops active runs, pauses bound scheduled tasks, and keeps its
    /// session thread read-only. The main bot cannot be archived. Reversible via `restore_bot`.
    #[serde(deserialize_with = "closed_archive_bot")]
    #[schemars(extend("additionalProperties" = false))]
    ArchiveBot {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        bot_id: BotId,
    },
    /// Restore an archived member bot and resume scheduled tasks paused when it was archived.
    #[serde(deserialize_with = "closed_restore_bot")]
    #[schemars(extend("additionalProperties" = false))]
    RestoreBot {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        bot_id: BotId,
    },
    /// Permanently delete an archived member bot, its notes, its bound scheduled tasks, and its
    /// session thread. Requires the bot to be archived first; the main bot cannot be deleted.
    #[serde(deserialize_with = "closed_delete_bot")]
    #[schemars(extend("additionalProperties" = false))]
    DeleteBot {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        bot_id: BotId,
    },
    ListBotProposals {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    ResolveBotProposal {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        proposal_id: String,
        accept: bool,
    },
    ListBotNotes {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        bot_id: BotId,
    },
    /// The bot's work rows from the host's work ledger (`CommandValue.botWork`); live changes
    /// come as `bot_work_changed` on the cards subscription. Empty while the ledger does not run
    /// (`host_status.botWorkLedger` false).
    ListBotWork {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        bot_id: BotId,
    },
    /// Wait on a stalled worker (the person's Wait next to Stop on the watchdog's notice): its
    /// work row leaves "no progress" and that quiet stretch is not reported again. Answers
    /// `not_found` when the host tracks no such worker run.
    WorkStallWait {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        run_id: RunId,
        /// The notice's `stall.lastActivityAt`: a Wait from an older quiet stretch of the same run
        /// answers `not_found` instead of quieting a newer stall.
        last_activity_at: String,
    },
    /// Stop only the worker run and quiet stretch named by a watchdog notice.
    WorkStallStop {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        run_id: RunId,
        last_activity_at: String,
    },
    WriteBotNotes {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        bot_id: BotId,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        expected_revision: Option<String>,
    },
    /// Records the person's read position: the host keeps `lastReadSeq` per thread in
    /// `~/.goat2/ui-state.json` (batched writes), never in the thread log. Cards then derive
    /// `unread` from it.
    MarkRead {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// Machine that owns the thread; omitted for this host. A remote thread's read state lives on its
        /// own machine, so the person's desktop, phone and reloads all see the same read state.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        seq: u64,
    },
    /// Rereads detail every time, never cached; a readable subagent transcript may add reply-only subagentActivity.
    GetTurnItem {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        item_id: ItemId,
        /// The run whose `item.completed` to return (C5-27). Item ids can repeat across runs in
        /// older logs (ACP before P2-B's fix); pass `runId` to address one turn's item. Absent:
        /// the newest `item.completed` with that `itemId`, as before. Absent-only (null invalid),
        /// 1..=256 UTF-16 units like the other client frame ids (serde; the schema's `maxLength`
        /// counts code points, so it admits up to 256 supplementary characters that serde refuses).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "optional_client_run_id"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        run_id: Option<RunId>,
    },
    /// Mint a URL for one of the thread's attachments (html-render and McpApp frames load it).
    /// Answer: `command_result` with `assetUrl`; code `not_found` with reason `thread_not_found` for a
    /// missing thread or `attachment_not_found` for a missing or gone attachment.
    #[serde(deserialize_with = "closed_create_asset_url")]
    #[schemars(extend("additionalProperties" = false))]
    CreateAssetUrl {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host asks that machine for the URL
        /// and serves its bytes itself (host status `remoteAssets`). A host before it refuses the field.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        attachment_id: String,
    },
    /// Render one version of a durable artifact in a frame (GOAT Artifacts P1-C, capability
    /// [crate::ARTIFACTS_CAPABILITY]): the host mints `/api/artifacts/render/{token}/index.html`,
    /// served with `frame-ancestors` set to `shell`'s exact origin, and, when `capabilities` asks
    /// for a bridge the artifact declared, a bridge handle for `/api/artifacts/storage/{op}` bound to
    /// this connection, the artifact, the version, the granted bridges and a new frame generation.
    /// Answer: `command_result` with `artifactRender`; `not_available` with the store off. With
    /// `machine` the artifact lives on that machine and is read over Pen 2 and verified against its
    /// SHA-256 before anything is served. Local UI connections only. Never replayed: every open is a
    /// new frame generation.
    #[serde(deserialize_with = "closed_artifact_render_open")]
    #[schemars(extend("additionalProperties" = false))]
    ArtifactRenderOpen {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        artifact_id: crate::ArtifactId,
        /// The version to render; none = the latest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        version: Option<u32>,
        shell: crate::ArtifactRenderShell,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        capabilities: Option<crate::ArtifactRenderCapabilities>,
        /// The machine that owns the artifact when it is another one.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Ask for a URL to upload one attachment's bytes to (C5-36; v1 `attachment.createUploadUrl`,
    /// assets.ts:110-148 @916b5ccc1b2). Answer: `command_result` with `attachmentUpload`
    /// ({attachmentId, relativeUrl, expiresAt}); `not_found` / `thread_not_found` for a missing
    /// thread (when one is named); `not_available` (passing) on a host that does not serve uploads
    /// yet. The same
    /// `clientRequestId` replays the same answer, also after the URL expired (its PUT then fails);
    /// a client that needs a fresh URL sends a new `clientRequestId` and gets a new attachment id.
    /// The upload itself is host HTTP, not a frame: `POST <relativeUrl>` (v1's method,
    /// attachmentUploadQueue.ts:166, `Content-Type` the attachment's MIME type; the host also takes
    /// `PUT` the same way) on the host's HTTP origin (same CORS as `/api/assets`), the body exactly
    /// `sizeBytes` raw bytes, before `expiresAt`.
    /// Answers: 200 with the [crate::ChatAttachment] to name in `send_input` (its `blob` set by the
    /// host); 400 when the body is not exactly `sizeBytes`; 401 or 404 for a bad or expired token;
    /// 409 when other bytes were already uploaded under it (the same bytes again answer the same);
    /// 413 when a declared `Content-Length` passes `sizeBytes` (answered before reading the body; v1
    /// answered 400), and when a streamed body passes it (the host stops reading there); 503 with `Retry-After: 1` while the host is busy with 4 uploads (the
    /// client retries) (v1 AttachmentUpload.ts:141-248). The bytes land in the thread's
    /// blobs (for a draft upload, once an input binds it to a thread); an upload no input names is
    /// removed after
    /// [crate::limits::PENDING_ATTACHMENT_MAX_AGE_MS]. Local UI only until the phone router serves
    /// the PUT route (R-D). Closed; bad input gets one fixed error that never echoes it.
    #[serde(deserialize_with = "closed_create_attachment_upload_url")]
    #[schemars(extend("additionalProperties" = false))]
    CreateAttachmentUploadUrl {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        /// The thread the bytes are for. Absent for a new-thread draft (v1 minted per environment,
        /// attachmentUploadQueue.ts:287): the upload is then bound to the thread of the first
        /// `send_input` or `start_thread` that names its id, atomically with accepting that input; any other thread
        /// naming it later, or an upload minted for a different thread, gets `not_found` /
        /// `attachment_not_uploaded`; the host reveals nothing about other threads. An unbound upload's token covers only the
        /// attachment's own id, type, name, MIME type and size. Absent-only; null is invalid.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        attachment: crate::AttachmentUploadRequest,
    },
    /// One request from the McpApp of a finished tool call (`itemId`). Answer: `command_result`
    /// with `mcpCallTool`, `mcpToolInfo` or `mcpReadResource` (ok for `update_model_context`); a
    /// refusal's `error.reason` is a [crate::McpAppRequestErrorReason] value.
    #[serde(deserialize_with = "closed_mcp_app_request")]
    #[schemars(extend("additionalProperties" = false))]
    McpAppRequest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        item_id: ItemId,
        request: crate::mcp_app::McpAppRequestBody,
    },
    #[serde(deserialize_with = "closed_refresh_providers")]
    #[schemars(extend("additionalProperties" = false))]
    RefreshProviders {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        instance_id: Option<ProviderInstanceId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "provider_cwd"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 4096), regex(pattern = r"\S"))]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        refresh_models: Option<bool>,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    ProviderInstallStart {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    ProviderInstallCancel {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        operation_id: String,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    ProviderAuthStart {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        method_id: Option<String>,
        /// Run this step on another Pen-linked machine (only sent when
        /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
        /// credential store and install folder; this host only relays the frame.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Contains secrets: never log or persist this frame, including goat.jsonl and tracing.
    ProviderAuthRespond {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        #[serde(with = "crate::serde_util::auth_operation_id")]
        #[ts(as = "String")]
        #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
        flow_id: String,
        #[serde(with = "crate::serde_util::auth_operation_id")]
        #[ts(as = "String")]
        #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
        interaction_id: String,
        response: ProviderAuthResponse,
        /// Run this step on another Pen-linked machine (only sent when
        /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
        /// credential store and install folder; this host only relays the frame.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    ProviderAuthCancel {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        flow_id: String,
        /// Run this step on another Pen-linked machine (only sent when
        /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
        /// credential store and install folder; this host only relays the frame.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    ProviderAuthLogout {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    AcceptAcpRegistryUrlAuth {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        elicitation_id: String,
        /// Run this step on another Pen-linked machine (only sent when
        /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
        /// credential store and install folder; this host only relays the frame.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    SearchAcpRegistry {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        limit: Option<u32>,
        /// Run this step on another Pen-linked machine (only sent when
        /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
        /// credential store and install folder; this host only relays the frame.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    PrepareAcpRegistryAgent {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        agent_id: String,
        /// Run this step on another Pen-linked machine (only sent when
        /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
        /// credential store and install folder; this host only relays the frame.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    SetProviderInstance {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        driver: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        acp_agent_id: Option<String>,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        display_name: Option<String>,
        /// v1 `ProviderUpdateInput.config`: driver settings merged key by key, `null` removes one.
        #[serde(default, skip_serializing_if = "ProviderConfigPatch::is_empty")]
        #[ts(optional, as = "Option<ProviderConfigPatch>")]
        config: ProviderConfigPatch,
        /// v1 `EnvironmentPatch`: variables set or removed by name. Values are secrets: never
        /// log or persist this frame (goat.jsonl, tracing), never echo the values.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            with = "crate::serde_util::provider_env_patch"
        )]
        #[ts(optional, as = "Option<Vec<ProviderEnvironmentPatch>>")]
        #[schemars(with = "Vec<ProviderEnvironmentPatch>", length(max = 32))]
        environment: Vec<ProviderEnvironmentPatch>,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Remove a user-added provider instance (extra account or ACP agent), its stored settings
    /// and its per-instance credentials. Refused for built-in default instances.
    DeleteProviderInstance {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        instance_id: ProviderInstanceId,
        /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },

    /// Start `subscribeCards`. No cursor means "from the start".
    SubscribeCards {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        after: Option<CardCursor>,
        /// `true`: also send remote machines' cards (R-D; absent-only, null is invalid). Absent or `false`: local
        /// cards only, as before; such a subscription never sees a remote card or a machine-scoped reset, and
        /// `after.remotes` is ignored.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_remote: Option<bool>,
        /// Push budget opt-ins (capability [crate::PUSH_CAPABILITY]; [crate::CardsOptions]). Absent-only
        /// (null is invalid); a host without the capability ignores it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::CardsOptions")]
        options: Option<crate::CardsOptions>,
    },
    /// This connection's push policy (capability [crate::PUSH_CAPABILITY]): `coalesceMs` 0 (off,
    /// the default) or [crate::PUSH_COALESCE_MIN_MS]..=[crate::PUSH_COALESCE_MAX_MS]. While on, every
    /// cards subscription of the connection holds a card frame for at most `coalesceMs` and sends
    /// only the newest version of each card (machine, thread), several of them as one `cards_changed`;
    /// any other frame of that subscription sends what it holds first, so frames keep their order
    /// across types (card frames of different cards may go out in either order). A card of a thread this
    /// connection has a `subscribe_thread` for is never held: it goes out at once, possibly before
    /// other cards' held versions.
    /// The fleet, fleet summary, host status and usage feeds send at most one frame per `coalesceMs`,
    /// the latest (a fleet delta then covers every change since the previous one). No `command_result`; a bad value or a host without the capability answers `error`.
    SetPush {
        coalesce_ms: u32,
    },
    /// The launch groups and launched threads the client shows open on a `foldLaunched` cards
    /// subscription (capability [crate::PUSH_CAPABILITY]); replaces the set (at most
    /// [crate::CARDS_OPEN_MAX]). A launched thread whose launcher or itself is open is not folded; on
    /// opening, the host sends the newest card of each such thread whose newest version this
    /// subscription has not sent, or whose version the client holds it does not know (a card an answer
    /// for the client's cursor did not send). No `command_result`; an unknown `subId` or a host without the capability answers `error`.
    SetCardsOpen {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        #[schemars(length(max = 256))]
        open: Vec<crate::CardKey>,
    },
    /// Start `subscribeThread`. No cursor means "from the latest checkpoint".
    SubscribeThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        thread_id: ThreadId,
        /// Destination machine; omitted for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        after: Option<ThreadCursor>,
        /// `true`: request a compact mobile tail (default [crate::limits::COMPACT_REPLAY_MAX_TURNS]
        /// turns and [crate::limits::COMPACT_REPLAY_MAX_BYTES] raw bytes, including the latest
        /// turn; always admits at least one line so cursors never deadlock). Absent-only (null is
        /// invalid).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        compact_window: Option<bool>,
        /// Optional override for max turns on fresh replay (host clamps to safe bounds, 1..=50).
        /// Absent-only (null is invalid).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        max_turns: Option<u32>,
        /// Optional override for max raw bytes on fresh replay (host clamps to safe bounds,
        /// 4096..=REPLAY_MAX_BYTES). Absent-only (null is invalid).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        max_bytes: Option<u32>,
        /// `true`: host may chunk replay `LogLine`s into `thread_event_batch` frames (up to
        /// [crate::limits::REPLAY_BATCH_MAX_EVENTS] lines and
        /// [crate::limits::REPLAY_BATCH_MAX_BYTES] bytes per frame, always at least one line)
        /// instead of individual `thread_event` frames. Absent or `false` keeps individual
        /// `thread_event` frames. Absent-only (null is invalid).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        accept_batches: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_inherited: Option<bool>,
    },
    Unsubscribe {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Older lines for scroll-back: up to `limit` lines with `seq < before`.
    /// A page also stops before [crate::limits::REPLAY_MAX_BYTES] of encoded lines (v1
    /// threadHistoryPaging.ts:16-21 @ 916b5ccc1b2), except that its first line always goes, so a
    /// page is at most that budget plus one line. Item text above the blob threshold is kept in a
    /// blob, so a line near [crate::limits::HOST_FRAME_MAX_BYTES] is not expected. If a page's first
    /// line would still put the page over the cap, the request gets an `error` frame with its
    /// `reqId` and code `payload_too_large` (C5-28 rule 3). Known limit: scroll-back cannot pass that
    /// line; nothing is cut or skipped silently.
    ReadPage {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        thread_id: ThreadId,
        /// Destination machine; omitted for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        before: u64,
        limit: u32,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_inherited: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "InheritedHistoryCursor")]
        inherited_cursor: Option<InheritedHistoryCursor>,
    },
    /// The client's text offset did not match; resend this item's text from offset 0.
    ResyncItem {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        item_id: ItemId,
    },
    /// List local commits issued for a thread, optionally scoped to a turn.
    #[serde(deserialize_with = "closed_vcs_commits")]
    #[schemars(extend("additionalProperties" = false))]
    VcsCommits {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "RunId")]
        run_id: Option<RunId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// A thread's changed files for one Changes tab scope, without patches (lane P3-D). Answer:
    /// `vcs_diff` with the same `reqId`, or `error` naming it. `runId` picks a turn for the `turn`
    /// scope (the latest when absent). `ignoreWhitespace` defaults to true (v1 `getTurnDiff`).
    VcsDiff {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        thread_id: ThreadId,
        scope: crate::vcs::DiffScope,
        /// Full raw object ID for the commit scope; the host also checks issued membership.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "optional_commit_sha"
        )]
        #[ts(optional)]
        #[schemars(
            with = "String",
            regex(pattern = "^([0-9a-fA-F]{40}|[0-9a-fA-F]{64})$")
        )]
        commit_sha: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        run_id: Option<RunId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        ignore_whitespace: Option<bool>,
        /// `branch` scope: the base to compare with (a branch name such as `main` or
        /// `origin/main`, or a full `refs/heads/` / `refs/remotes/` ref; v1 `baseRef`). Absent:
        /// the host picks it as v1 does (configured base, upstream, remote default, main/master).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::GitRefName")]
        base_ref: Option<crate::GitRefName>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// The patch of some files between two commits a `vcs_diff` answer named (`from`, `to`);
    /// `paths` are repository-relative, a renamed file lists its old and new path. Answer:
    /// `vcs_patch` with the same `reqId`, or `error` naming it.
    VcsPatch {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        thread_id: ThreadId,
        from: String,
        to: String,
        #[schemars(length(max = 2000))]
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        ignore_whitespace: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Full old and new file contents between two commits a `vcs_diff` answer named (`from`, `to`)
    /// so DiffPanel can expand unchanged context lines (v1 `review.getDiffFileContents`,
    /// `packages/contracts/src/review.ts:79-94` @ 064e2b2814d). Answer: `vcs_diff_file_contents`
    /// with the same `reqId`, or `error` naming it.
    #[serde(deserialize_with = "closed_vcs_diff_file_contents")]
    #[schemars(extend("additionalProperties" = false))]
    VcsDiffFileContents {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        thread_id: ThreadId,
        #[schemars(length(min = 1, max = 128))]
        from: String,
        #[schemars(length(min = 1, max = 128))]
        to: String,
        #[schemars(length(min = 1, max = 4096))]
        old_path: String,
        #[schemars(length(min = 1, max = 4096))]
        new_path: String,
        change_type: crate::vcs::DiffFileChangeType,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Start a terminal for a thread (lane P3-T). `cwd` defaults to the thread's folder, `shell`
    /// (program and arguments) to the machine's shell. Answer: `command_result` with `terminal`.
    TerminalOpen {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        shell: Option<Vec<String>>,
        cols: u16,
        rows: u16,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Hand an idle thread's engine session to its interactive CLI in a terminal.
    /// Answer: `command_result` with `terminal`.
    TerminalOpenTui {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        cols: u16,
        rows: u16,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// A thread's terminals, live and ended. Answer: `command_result` with `terminals`. Reading and
    /// `terminal_close` are idempotent by nature; the open commands dedupe their `clientRequestId`.
    TerminalList {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// End a terminal this GOAT owns.
    TerminalClose {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        terminal_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Clear a terminal this GOAT owns (v1 `terminal.clear`): its buffered output is dropped and every
    /// view starts again from empty (`terminal_output` with `reset`); nothing is sent to the program.
    /// Answer: `command_result` with `accepted`. Idempotent like `terminal_close`.
    TerminalClear {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        terminal_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Restart a terminal this GOAT owns (v1 `terminal.restart`): its program ends and starts again in
    /// the same folder with the same arguments at `cols`x`rows`, with empty history. herdr-core never
    /// reuses a terminal id, so the restarted terminal has a new `terminalId`; views of the old one get
    /// `terminal_exited` `killed`. Answer: `command_result` with `terminal`. Deduped by
    /// `clientRequestId` like `terminal_open`. A session's terminal hand-off is refused.
    TerminalRestart {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        terminal_id: String,
        cols: u16,
        rows: u16,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// List a folder's Git branches and remote-tracking refs (v1 `vcs.listRefs`; the fields after
    /// the ids are v1 `VcsListRefsInput`, git.ts:146-157 @ 916b5ccc1b2). Answer: `command_result`
    /// with `listRefs`. A folder outside any Git repository, or one that does not exist, answers
    /// `isRepo: false` with no refs. A read: every frame is answered afresh, never replayed.
    #[serde(deserialize_with = "closed_list_refs")]
    #[schemars(extend("additionalProperties" = false))]
    ListRefs {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        /// Case-insensitive substring of the ref name (v1 `filterBranchesForListQuery`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::VcsListRefsQuery")]
        query: Option<crate::VcsListRefsQuery>,
        /// Index of the first ref to return: a previous answer's `nextCursor`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "u32")]
        cursor: Option<u32>,
        /// Keep `origin/x` next to a local `x` (v1 drops it by default).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_matching_remote_refs: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::VcsRefKind")]
        ref_kind: Option<crate::VcsRefKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        refresh: Option<bool>,
        /// 1..=200 (v1 `GIT_LIST_BRANCHES_MAX_LIMIT`); 100 when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 200))]
        limit: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        /// Target peer machine; omit (or name this machine) to list refs locally.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Read a folder's local Git status and optional linked PR summary (P3-G; v1 `vcs.status`,
    /// `packages/contracts/src/git.ts:109-112,216-265` @ 916b5ccc1b2). Answer: `command_result`
    /// with `gitStatus`. A read outside the command lock: key reserved with its arguments, every
    /// identical repeat reads afresh.
    #[serde(deserialize_with = "closed_git_status")]
    #[schemars(extend("additionalProperties" = false))]
    GitStatus {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        /// When true, also consult the linked/open PR for the current branch (default false: zero
        /// forge I/O on passive status reads).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_pr: Option<bool>,
        /// When true, compute branch-vs-base diff totals (`branchChanges`) in addition to
        /// working-tree totals (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_branch_changes: Option<bool>,
        /// When true, run an isolated non-interactive upstream fetch before reading local status
        /// so `behindCount` reflects recent remote pushes (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        refresh_upstream: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Fast-forward the current branch from its upstream.
    #[serde(deserialize_with = "closed_git_pull")]
    #[schemars(extend("additionalProperties" = false))]
    GitPull {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::GitCwdOnlyIntent")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Run a local Git commit / push / create-PR stacked action (P3-G; v1 `git.runStackedAction`,
    /// `packages/contracts/src/git.ts:126-136,314-341` @ 916b5ccc1b2). Answer: `command_result`
    /// with `gitAction`. Deduped by `clientRequestId`, serialized per repository outside the
    /// global command lock.
    #[serde(deserialize_with = "closed_git_run_action")]
    #[schemars(extend("additionalProperties" = false))]
    GitRunAction {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        action: crate::GitStackedAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 10000))]
        commit_message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        feature_branch: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        branch_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(min = 1, max = 4096))]
        file_paths: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 512))]
        pr_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(max = 65536))]
        pr_body: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        pr_base_branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        pr_draft: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::GitCwdOnlyIntent")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Create a local Git branch from an optional start point (default `HEAD`), optionally checking
    /// it out (default `true`; v1 `vcs.createRef`, `packages/contracts/src/git.ts:189-199`).
    /// Answer: `command_result` with `gitCreateBranch`. Deduped by `clientRequestId`, serialized
    /// per repository outside the global command lock.
    #[serde(deserialize_with = "closed_git_create_branch")]
    #[schemars(extend("additionalProperties" = false))]
    GitCreateBranch {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[schemars(length(min = 1, max = 256))]
        branch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        start_point: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        checkout: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::GitCwdOnlyIntent")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Switch to an existing local Git branch or materialize & track a remote-tracking branch
    /// (v1 `vcs.switchRef`, `packages/contracts/src/git.ts:201-205,324-327`). Answer:
    /// `command_result` with `gitCheckoutBranch`. Deduped by `clientRequestId`, serialized per
    /// repository outside the global command lock.
    #[serde(deserialize_with = "closed_git_checkout_branch")]
    #[schemars(extend("additionalProperties" = false))]
    GitCheckoutBranch {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[schemars(length(min = 1, max = 256))]
        branch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::GitCwdOnlyIntent")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Publish a local Git repository to a source control provider.
    #[serde(deserialize_with = "closed_publish_repository")]
    #[schemars(extend("additionalProperties" = false))]
    PublishRepository {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[schemars(length(min = 1, max = 32))]
        provider: String,
        #[schemars(length(min = 1, max = 256))]
        repository: String,
        #[schemars(length(min = 1, max = 100))]
        expected_account: String,
        visibility: crate::PublishVisibility,
        #[schemars(length(min = 1, max = 256))]
        remote_name: String,
        protocol: crate::PublishProtocol,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::GitCwdOnlyIntent")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Initialize Git in a workspace folder.
    #[serde(deserialize_with = "closed_git_init")]
    #[schemars(extend("additionalProperties" = false))]
    GitInit {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::GitCwdOnlyIntent")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Delete a local Git branch (`-d` by default, `-D` when `force: true`), refusing current,
    /// default, and worktree-checked-out branches. Answer: `command_result` with
    /// `gitDeleteBranch`. Deduped by `clientRequestId`, serialized per repository outside the
    /// global command lock.
    #[serde(deserialize_with = "closed_git_delete_branch")]
    #[schemars(extend("additionalProperties" = false))]
    GitDeleteBranch {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[schemars(length(min = 1, max = 256))]
        branch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        force: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::GitCwdOnlyIntent")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Probe forge providers and authentication status on this host (P3-G; `forge.providers`).
    /// Answer: `command_result` with `forgeProviders`. Read outside the command lock.
    #[serde(deserialize_with = "closed_forge_providers")]
    #[schemars(extend("additionalProperties" = false))]
    ForgeProviders {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::ProjectText")]
        cwd: Option<crate::ProjectText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// GitHub App device sign-in on this host (forge lane L2): `status`, or `start` / `cancel` /
    /// `signOut` for one allowed `host`. Answer: `command_result` with `forgeGithubApp`. With `machine`
    /// (only when `host_status.remoteSourceControl`) it runs on that Pen-linked machine, which keeps
    /// the token; only the user code and verification URL GitHub shows a person come back. Refused
    /// on the phone router.
    #[serde(deserialize_with = "closed_forge_github_app")]
    #[schemars(extend("additionalProperties" = false))]
    ForgeGithubApp {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        action: crate::ForgeGithubAppAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 253))]
        host: Option<String>,
        /// Sign in on another Pen-linked machine (Settings > Source Control for that machine).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pull_request_list")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestList {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 512))]
        host: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(max = 2048), regex(pattern = r"^[^/]+/[^/]+$"))]
        repository: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(
            with = "String",
            regex(pattern = r"^\s*(?:\S(?:[\s\S]{0,198}\S)?)?\s*$")
        )]
        query: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(
            with = "String",
            regex(pattern = "^[a-zA-Z0-9]+(?:-[a-zA-Z0-9]+)*$"),
            length(min = 1, max = 39)
        )]
        author: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        draft: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(
            with = "String",
            regex(pattern = "^(approved|changes-requested|review-required|none)$")
        )]
        review: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", regex(pattern = "^(passing|failing|pending)$"))]
        checks: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(min = 1, max = 10), extend("items" = {"type":"string", "minLength":1, "maxLength":100, "pattern":r#"^[^"\\\x00-\x1f\x7f-\x9f\u2028\u2029]+$"#}))]
        labels: Option<Vec<String>>,
        state: crate::PullRequestListState,
        involvement: crate::PullRequestInvolvement,
        #[schemars(range(min = 1, max = 50))]
        limit: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::PullRequestListCursor")]
        cursor: Option<crate::PullRequestListCursor>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        refresh: Option<bool>,
    },
    /// Search pull requests across repositories on one forge host (GitHub search, lane L5).
    /// Answer: `command_result` with `pullRequestSearch`. Read outside the command lock.
    #[serde(deserialize_with = "closed_pr_search")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestSearch {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 512))]
        host: Option<String>,
        relation: crate::PullRequestSearchRelation,
        state: crate::PullRequestListState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(min = 1, max = 25))]
        repositories: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(min = 1, max = 10))]
        organizations: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(
            with = "String",
            regex(pattern = r"^\s*(?:\S(?:[\s\S]{0,198}\S)?)?\s*$")
        )]
        query: Option<String>,
        #[schemars(range(min = 1, max = 50))]
        limit: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::PullRequestSearchCursor")]
        cursor: Option<crate::PullRequestSearchCursor>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        refresh: Option<bool>,
    },
    /// Read one pull request summary or full detail + checks through the host forge service
    /// (P3-G). Answer: `command_result` with `pullRequest` (and `pullRequestDetail` when
    /// `includeDetail: true`). Read outside the command lock.
    #[serde(deserialize_with = "closed_pull_request_get")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestGet {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_detail: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        refresh: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Read a thread's linked pull request summary (and optional detail), refreshing when asked
    /// (P3-G; PR chip in thread header). Answer: `command_result` with `threadPullRequest`.
    /// Read outside the command lock.
    #[serde(deserialize_with = "closed_thread_pull_request")]
    #[schemars(extend("additionalProperties" = false))]
    ThreadPullRequest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        refresh: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Link a pull request to a thread without replacing sibling linked pull requests.
    /// Answer: `command_result` with `threadPullRequest`.
    #[serde(deserialize_with = "closed_link_thread_pull_request")]
    #[schemars(extend("additionalProperties" = false))]
    LinkThreadPullRequest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: crate::PullRequestRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 2048))]
        url: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Unlink one pull request from a thread, preserving any other linked pull requests.
    /// Answer: `command_result` with `threadPullRequest`.
    #[serde(deserialize_with = "closed_unlink_thread_pull_request")]
    #[schemars(extend("additionalProperties" = false))]
    UnlinkThreadPullRequest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Toggle explicit host watch on a pull request for a thread (v1 `thread.pull-request.watch`,
    /// `apps/server/src/pullRequest/PullRequestWatchService.ts:105-178` @ `064e2b2814d`).
    /// Answer: `command_result` with `threadPullRequest`.
    #[serde(deserialize_with = "closed_watch_thread_pull_request")]
    #[schemars(extend("additionalProperties" = false))]
    WatchThreadPullRequest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: crate::PullRequestRef,
        watching: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 2048))]
        url: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Subscribe to host-wide pull request refresh epochs (`HostFrame::PullRequestRefreshes`),
    /// emitted on subscribe and whenever PR links, watches, or forge caches invalidate.
    #[serde(deserialize_with = "closed_subscribe_pull_request_refreshes")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribePullRequestRefreshes {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// Open a visibility lease on a pull request surface (P3-G): emits `pull_request_changed` on
    /// initial read, on push/PR-create invalidation, and on the v1 check/detail polling cadence
    /// while subscribed. Zero forge requests run once unsubscribed.
    #[serde(deserialize_with = "closed_subscribe_pull_request")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribePullRequest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Open a live VCS status subscription for a folder (v1 `vcs.status` / `VcsStatusBroadcaster`,
    /// `apps/server/src/vcs/VcsStatusBroadcaster.ts` @ 9a305e95e5b). Emits `vcs_status_changed` on
    /// initial read, on local `.git/` or worktree edits, and on periodic isolated upstream fetches
    /// when `automaticGitFetchInterval > 0`. Stops watching and fetching once unsubscribed.
    #[serde(deserialize_with = "closed_subscribe_vcs_status")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeVcsStatus {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        cwd: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        /// When true, also consult the linked/open PR for the current branch (default false: zero
        /// forge I/O on passive status reads).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_pr: Option<bool>,
        /// When true, compute branch-vs-base diff totals (`branchChanges`) on each update
        /// (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_branch_changes: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Open a lightweight live current-branch subscription for a folder (v1 `vcs.watchBranch` /
    /// `headWatchers.ts` @ 9a305e95e5b). Emits `vcs_branch_changed` on initial read and whenever
    /// HEAD switches branches, detaches, or enters/leaves a Git repository.
    #[serde(deserialize_with = "closed_subscribe_vcs_branch")]
    #[schemars(extend("additionalProperties" = false))]
    SubscribeVcsBranch {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        cwd: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Run an explicit non-interactive isolated upstream fetch for a folder, broadcast any fresh
    /// snapshot to active `subscribe_vcs_status` subscribers, and answer `command_result` with
    /// `gitStatus`. A read outside the command lock: key reserved with its arguments, every
    /// identical repeat refreshes afresh.
    #[serde(deserialize_with = "closed_vcs_refresh_upstream")]
    #[schemars(extend("additionalProperties" = false))]
    VcsRefreshUpstream {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        /// When true, also consult the linked/open PR for the current branch (default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_pr: Option<bool>,
        /// When true, compute branch-vs-base diff totals (`branchChanges`, default false).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_branch_changes: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Search thread titles and finished messages (P5-S; v1 `orchestration.searchThreads`,
    /// threadSearch.ts:15-53 @ 916b5ccc1b2). Answer: `command_result` with `searchThreads`,
    /// a read outside the command lock: its `clientRequestId` is reserved with its arguments
    /// (another command or other arguments under it: `idempotency_conflict`), an identical repeat
    /// searches again and nothing is replayed. The bounds are the frame's own (a bad frame
    /// otherwise): `query` trimmed to 2..=200 UTF-16 units (MCP `thread.search`'s `SearchQuery`),
    /// `limit` 1..=50, at most 200 `projectIds`, every option absent-only (null invalid). A host
    /// without a search index answers `not_available`; more than 2 running and 8 waiting searches on
    /// one connection answer `search_busy` (resource_exhausted, retryable).
    SearchThreads {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        /// Trimmed, then 2..=200 UTF-16 units (the MCP `thread.search` query type).
        query: crate::SearchQuery,
        /// Only threads in these projects (v1 `projectIds`); absent searches every project.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::thread_search::search_project_ids"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(max = 200))]
        project_ids: Option<Vec<crate::ProjectId>>,
        /// Archived threads too (default false).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_archived: Option<bool>,
        /// Titles only, no message search (v1 `titlesOnly`, for pickers).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        titles_only: Option<bool>,
        /// Only threads of these kinds; absent searches every kind (filters in SQL before `limit`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::thread_search::search_kinds"
        )]
        #[ts(optional, as = "Option<Vec<ThreadKindKnown>>")]
        #[schemars(with = "Vec<ThreadKindKnown>", length(max = 10))]
        kinds: Option<Vec<ThreadKind>>,
        /// When `true`, exclude side-chat threads in SQL before `limit` (absent = include).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        exclude_side_chats: Option<bool>,
        /// Page size, 1..=50 (v1 `limit`); 50 when absent.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::thread_search::search_limit"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 50))]
        limit: Option<u32>,
        /// Matches to skip: a previous answer's `nextOffset`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        offset: Option<u32>,
        /// Retry only these remote peer host ids (skipping local and other peers); absent searches local + all connected peers.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::thread_search::search_hosts"
        )]
        #[ts(optional)]
        #[schemars(
            with = "Vec<crate::thread_search::SearchHostIdSchema>",
            length(min = 1, max = 32)
        )]
        hosts: Option<Vec<String>>,
    },
    /// Stream a terminal's output: the buffer from `after` (the start when absent or from another
    /// attach), then live `terminal_output`. `cols`/`rows` size the terminal if this is the first view.
    SubscribeTerminal {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        terminal_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        after: Option<crate::terminal::TerminalCursor>,
        cols: u16,
        rows: u16,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        /// Ask for `terminal_resized` frames: the terminal's grid now, then each time it changes
        /// (another viewer or another client of the core resized it). A host that predates this
        /// field ignores it and never sends them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        resize_notifications: Option<bool>,
    },
    /// Keys or pasted text, terminal-encoded. No `command_result` (keystrokes are high-rate); a
    /// failure comes back as an `error` frame naming the terminal.
    /// Non-empty, at most [crate::limits::TERMINAL_INPUT_MAX_UTF16] UTF-16 units; clients split
    /// longer pastes across frames.
    /// Contains secrets: never log or persist this frame (typed passwords reach the shell here).
    TerminalInput {
        terminal_id: String,
        data: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// The view's size in cells (cols 1..=1000, rows 1..=500). No `command_result`, as
    /// `terminal_input`.
    TerminalResize {
        terminal_id: String,
        cols: u16,
        rows: u16,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// List one folder of a workspace (lane P3-F; v1 `projects.listEntries` with `directoryPath`).
    /// `cwd` is the workspace root (absolute, `~` allowed); `directoryPath` is relative to it, `""`
    /// for the root. Answer: `command_result` with `workspaceListing`. Reading is idempotent.
    #[serde(deserialize_with = "closed_workspace_list_entries")]
    #[schemars(extend("additionalProperties" = false))]
    WorkspaceListEntries {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: String,
        directory_path: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Browse the host's folders by a typed path (C5-23, P5-U's Add project; v1 `filesystem.browse`,
    /// `FilesystemBrowseInput` filesystem.ts:29-33 @ 916b5ccc1b2). Closed. `partialPath` and `cwd`
    /// are trimmed (ECMAScript whitespace, as v1 `TrimmedNonEmptyString`), non-empty and at most
    /// [crate::limits::BROWSE_PATH_MAX_UTF16] UTF-16 units (serde is authoritative; the schema's
    /// `maxLength` counts code points before trimming). Answer: `command_result` with
    /// `directoryBrowse`.
    ///
    /// The host follows v1 `WorkspaceEntries.ts` (`resolveBrowseTarget` :131-155, `browse`
    /// :245-310): `~`, `~/` and `~\` expand to the host's home, in `partialPath` and in `cwd`
    /// (not `~user`); `/` and `\` are both separators on every host. A relative `partialPath`
    /// (`.`, `..`, or starting with `./`, `../`, `.\`, `..\`) resolves against `cwd`; without
    /// `cwd` it is refused. GOAT 2: so is a bare name such as `foo` without `cwd` (v1 resolved it
    /// against the server process's folder); with `cwd` it resolves against `cwd`. A `partialPath`
    /// that ends in a separator, or is `~`, lists that folder; any other lists its parent, keeping
    /// names that start with the last segment of the resolved path, compared case-insensitively
    /// (no Unicode normalization: a client filters its own results too). Entries starting with `.`
    /// are listed only when a folder is listed (separator or `~`) or the prefix starts with `.`.
    /// Only folders and symlinks to folders are listed: a symlink's target is checked with a 1 s
    /// timeout, at most 2 checks at once on the whole host, and a link past that limit or that does
    /// not answer is left out. Entries are sorted by name in natural order (case-insensitive, runs
    /// of digits compared as numbers; GOAT 2's fixed stand-in for v1's `localeCompare` with
    /// `numeric: true`). A folder the host may not read (EACCES, EPERM) answers an empty list. At
    /// most [crate::limits::BROWSE_ENTRIES_MAX] entries are kept, the first in that order, with
    /// `truncated` set; a client that sees `truncated` while it filters a listed folder itself sends
    /// the typed name without the trailing separator, so the host does the filtering.
    ///
    /// Refusals (`code` / `reason`; v1 `FilesystemBrowseFailure`): `invalid_request` /
    /// `windows_path_unsupported` (a Windows `partialPath` on a host that is not Windows; `cwd` is
    /// not checked), `failed_precondition` / `current_project_required` (a relative or bare
    /// `partialPath` without `cwd`), `not_found` / `path_missing` (the folder does not exist; v1's
    /// `pathMissing` flag on `read_directory_failed`), `failed_precondition` /
    /// `read_directory_failed` (any other read failure, as the files module refuses an unreadable
    /// folder). A message never carries the path. It is a read: the `clientRequestId` is reserved
    /// with its arguments (another command or other arguments on it are an `idempotency_conflict`),
    /// but each identical frame reads afresh and is never replayed. A host build that does not
    /// serve it yet answers `unavailable` / `not_available` (passing: a resend runs again once it
    /// does).
    #[serde(deserialize_with = "closed_browse_directory")]
    #[schemars(extend("additionalProperties" = false))]
    BrowseDirectory {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(min = 1, max = 512), regex(pattern = r"\S"))]
        partial_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 512), regex(pattern = r"\S"))]
        cwd: Option<String>,
        /// Another machine of this fleet does the add (lane RP, mesh capability
        /// `ui_remote_panels.add_project/1`); absent or this machine: this host. Phones never send it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Read a file of a workspace (lane P3-F; v1 `projects.readFile`, `ProjectReadFileInput`
    /// project.ts:454-460 @ 916b5ccc1b2). `relativePath` is relative to `cwd`, or an absolute host
    /// path as v1 allows for reads (only workspace-relative paths are writable); non-empty, at most
    /// [crate::limits::WORKSPACE_FILE_PATH_MAX_UTF16] UTF-16 units (serde is authoritative: the JSON
    /// Schema's `maxLength` counts code points, an accepted residual). `range` (new) reads one page.
    /// Answer: `command_result` with `workspaceFile`; a refusal's `error.reason` is a v1
    /// `ProjectFileFailure` tag (see [CommandError]). As v1: a binary file (a NUL byte) is refused
    /// with `binary_file`; text that is not UTF-8 is answered, decoded lossily, with
    /// `textFormat.encoding` `unsupported`. The answer always fits one frame: the host ends
    /// `contents` early (`truncated`, `nextOffset` = the next unread byte) rather than exceed it, and
    /// refuses with `payload_too_large` when the request id leaves no room for any text. The
    /// `clientRequestId` is reserved with these arguments (another command or other arguments on it
    /// are an `idempotency_conflict`), but each identical frame reads the file afresh: never replayed.
    #[serde(deserialize_with = "closed_workspace_read_file")]
    #[schemars(extend("additionalProperties" = false))]
    WorkspaceReadFile {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[schemars(length(min = 1, max = 512), regex(pattern = r"^[^\x00]*$"))]
        relative_path: String,
        /// An absent file answers `exists: false` with empty contents instead of a refusal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        allow_missing: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::workspace_files::WorkspaceFileRange")]
        range: Option<crate::workspace_files::WorkspaceFileRange>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Save a file of a workspace (lane P3-F; v1 `projects.writeFile`, `ProjectWriteFileInput`
    /// project.ts:542-549). The host resolves `threadId` to its workspace; `cwd` does not select
    /// the destination. `relativePath` must be inside that workspace (no absolute path). `contents` is at
    /// most [crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES] UTF-8 bytes. With `expectedVersion`
    /// the host saves only if the file still has that version, else refuses with
    /// `changed_on_disk` (or `deleted_on_disk`) and writes nothing. `textFormat` keeps the BOM and
    /// line endings the file was read with; a `textFormat` the host cannot write back (encoding
    /// `unsupported`, or `mixed` line endings) is refused with `unsupported_text_format`, as v1.
    /// `expectedVersion` is at most [crate::limits::WORKSPACE_FILE_VERSION_MAX_BYTES] UTF-8 bytes
    /// (serde is authoritative; the schema counts code points). Answer: `command_result` with
    /// `workspaceFileWritten`.
    /// On Unix the host walks from `/` to the parent folder without following links and makes
    /// folders, stages and publishes relative to it (`openat`/`linkat`/`renameat`), so a folder
    /// swapped for a link cannot redirect the save. The folder is checked to still be in place just
    /// before and after publishing: if it moved out, a save over a file is undone by an atomic
    /// exchange (the old bytes return; filesystems that cannot exchange keep the new bytes) and a
    /// new file is removed while it is still the host's. Residual on Windows, as v1
    /// (atomicWorkspaceWrite.ts:284-296 @ 916b5ccc1b2): the staged file is checked, then published
    /// by name, so a folder swapped for a link in between can move the person's own save elsewhere.
    #[serde(deserialize_with = "closed_workspace_write_file")]
    #[schemars(extend("additionalProperties" = false))]
    WorkspaceWriteFile {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        /// Resolve this thread's workspace instead of trusting the supplied cwd.
        thread_id: ThreadId,
        /// The thread's machine; omitted for the current host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[schemars(length(min = 1, max = 512), regex(pattern = r"^[^\x00]*$"))]
        relative_path: String,
        contents: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 128))]
        expected_version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::workspace_files::WorkspaceTextFormat")]
        text_format: Option<crate::workspace_files::WorkspaceTextFormat>,
    },
    /// Mint a capability URL for a native desktop application icon PNG (GOAT 1 `native-app-icon`
    /// parity). Resolves `.app` bundle icons without triggering OS permission prompts, caches
    /// bounded 64x64 PNGs under `<dataDir>/cache/native-app-icons/`, and serves them through the
    /// host's `/api/assets/{token}/native-app-icon.png` route. Answer: `command_result` with
    /// `assetUrl`, or `not_found` / `not_available` when unavailable. A read: answered afresh,
    /// never replayed.
    #[serde(deserialize_with = "closed_native_app_icon_url")]
    #[schemars(extend("additionalProperties" = false))]
    NativeAppIconUrl {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        app: crate::desktop_apps::NativeAppIconRef,
    },
    /// Mint a URL for a workspace file (images, PDF, media; v1 FilePreviewPanel.tsx:1015 minted one
    /// with `assetEnvironment.createUrl`). Paths as `workspace_read_file`. Answer: `command_result`
    /// with `assetUrl`, the same shape and rules as `create_asset_url` (the host's one asset service,
    /// shared with P3-R). A read: answered afresh, never replayed. A refused file carries its v1
    /// `ProjectFileFailure` reason; a host without an asset service answers `not_available`.
    #[serde(deserialize_with = "closed_workspace_asset_url")]
    #[schemars(extend("additionalProperties" = false))]
    WorkspaceAssetUrl {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[schemars(length(min = 1, max = 512), regex(pattern = r"^[^\x00]*$"))]
        relative_path: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// The workspace's git status for the Files tree's colours (lane P3-F, PRD part3/files.md "git
    /// status colours"; GOAT 1's tree dimmed only ignored files). `cwd` as `workspace_read_file`.
    /// Answer: `command_result` with `workspaceGitStatus`: the changed paths under `cwd` (git's
    /// `status --porcelain=v2`, read without taking git's index lock), no entries when `cwd` is not in
    /// a git work tree (not in a repository, inside `.git`, or a bare repository). A read: the
    /// `clientRequestId` is reserved with these arguments, but each identical frame asks git afresh,
    /// never replayed. Refused with the listing's root reasons, or `git_status_failed` when git cannot
    /// answer within its bounds.
    #[serde(deserialize_with = "closed_workspace_git_status")]
    #[schemars(extend("additionalProperties" = false))]
    WorkspaceGitStatus {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Search a workspace's file and folder names (lane P3-F; GOAT 1 `projects.searchEntries`,
    /// `WorkspaceEntries.search` @ 916b5ccc1b2): for the composer's `@` mentions and the Files tab's
    /// search. `input` is GOAT 1's `ProjectSearchEntriesInput` unchanged: `cwd` as
    /// `workspace_read_file`, `query` trimmed and at most 256 UTF-16 units (empty lists the first
    /// entries), `limit` 1..=200, optional `kind` and `imageOnly`. Answer: `command_result` with
    /// `workspaceSearchEntries`, best match first. The host walks the workspace as the Files tree
    /// lists it (git-ignored entries left out, links only to targets inside the workspace) up to
    /// 25,000 entries and keeps that index per workspace: reused for 2 s and after the host's own file
    /// writes walked again, dropped after 15 idle minutes, at most 16 workspaces. `truncated` when
    /// the walk stopped at its bound, more entries matched than `limit`, or the answer reached
    /// [crate::limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES]. A read: the `clientRequestId` is reserved
    /// with these arguments, but each identical frame searches afresh, never replayed. Refused with
    /// GOAT 1's `ProjectEntriesFailure` reasons (`workspace_root_not_found`,
    /// `search_index_scan_timed_out`, ...).
    #[serde(deserialize_with = "closed_workspace_search_entries")]
    #[schemars(extend("additionalProperties" = false))]
    WorkspaceSearchEntries {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        input: crate::project_search::ProjectSearchEntriesInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Search the text inside a workspace's files (lane P3-F; GOAT 1 `projects.searchContents`,
    /// `WorkspaceSearchIndex.searchContents` @ 916b5ccc1b2): for the find-in-files dialog. `input` is
    /// GOAT 1's `ProjectSearchContentsInput` unchanged: `query` 1..=256 UTF-16 units, `limit`
    /// 1..=500, `caseSensitive`, `wholeWord`, `useRegex` (an invalid pattern is searched as text and
    /// its error returned in `regexFallbackError`). Answer: `command_result` with
    /// `workspaceSearchContents`: matching lines, ranges in UTF-16 units of `lineContent`. Files are
    /// read from the walked workspace (not cached: every frame walks again), GOAT 1's bounds: 250 ms of
    /// searching, 100 matches per file, files up to 1 MiB. `truncated` when a bound or
    /// [crate::limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES] stopped it, or a file could not be read. A
    /// read like `workspace_search_entries`, with the same refusals.
    #[serde(deserialize_with = "closed_workspace_search_contents")]
    #[schemars(extend("additionalProperties" = false))]
    WorkspaceSearchContents {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        input: crate::project_search::ProjectSearchContentsInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Watch exactly these open folders of a workspace (lane P3-F). Sending it again with the same
    /// `subId` replaces the set; `unsubscribe` (or closing the connection) drops every watch. At most
    /// [crate::limits::WORKSPACE_WATCH_DIRS_MAX] folders. The host answers `workspace_watching` once
    /// the new folders are watched, then `workspace_changed` when a folder's listing may differ or a
    /// file directly in it was written (its contents and git status; metadata-only changes are not
    /// reported). A repeated `subscribe_workspace` with the same `subId` changes the set of the same
    /// subscription (`workspace_watching` confirms only the newly added folders), so frames already
    /// queued for the earlier set can still arrive after the change, for example a
    /// `workspace_changed` for a folder no longer in the set; the client ignores a
    /// `workspace_changed` for a folder it no longer watches (C5-33).
    SubscribeWorkspace {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
        cwd: String,
        directories: Vec<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    Pong {
        at: String,
    },
    /// Put an input in a thread's mailbox. `mode` is the sender's request; `interrupt` only from
    /// the explicit "stop and send" button.
    SendInput {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        text: String,
        #[serde(deserialize_with = "known_input_mode")]
        #[ts(as = "InputModeKnown")]
        #[schemars(with = "InputModeKnown")]
        mode: InputMode,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "known_attachments"
        )]
        /// Attachments to send with the text. One uploaded through `create_attachment_upload_url`
        /// (C5-36) is named by `{type, id: attachmentId, name, mimeType, sizeBytes}`; `blob` may be
        /// left out (the upload's answer carries it, and it must match if sent). The host resolves the bytes and metadata from its own
        /// record of that thread's upload by `id`, and refuses with `invalid_request` (fixed text): an
        /// attachment whose `type`, `name`, `mimeType`, `sizeBytes` or `blob` differ from what the
        /// upload answered; the same id twice in one input; more than
        /// [crate::limits::ATTACHMENTS_PER_INPUT_MAX] attachments; more than
        /// [crate::limits::ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX] image bytes (images and files whose MIME
        /// type is a supported image type, from the stored sizes). An id with no finished upload for that thread is
        /// `not_found` / `attachment_not_uploaded`. A client never picks a blob path, and checks the same
        /// limits before it sends.
        #[ts(optional, as = "Option<Vec<ChatAttachmentInput>>")]
        #[schemars(with = "Option<Vec<ChatAttachmentInput>>")]
        attachments: Option<Vec<ChatAttachment>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "workspace_strategy_input"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::WorkspaceStrategy")]
        workspace_strategy: Option<crate::WorkspaceStrategy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        context_records: Option<Vec<crate::ComposerContextRecord>>,
        /// This one reply runs on another model ([crate::ReplyModelOverride]); send it only to a
        /// host whose `host_status.botModelPolicy` (or hello capability
        /// [crate::BOT_MODEL_POLICY_CAPABILITY]) is on. A host with the policy off refuses it with
        /// `not_available`; one that cannot run it refuses with `CommandError.details` a
        /// [crate::ModelUnavailable]. The input never steers a running turn: it starts its own run.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[ts(as = "Option<crate::ReplyModelOverride>")]
        #[schemars(with = "Option<crate::ReplyModelOverride>")]
        model_override: Option<Box<crate::ReplyModelOverride>>,
    },
    /// Fork an existing thread. An absent runId selects the latest stable boundary. The
    /// command_result returns the target in CommandValue.threadId. clientRequestId makes retries
    /// idempotent; changed arguments with the same key yield idempotency_conflict. Refusals include
    /// not_available, not_allowed and unknown_outcome.
    /// When parent is set, the fork is created as that thread's child with the same admission as
    /// thread.start children. This can also refuse with thread_not_found, child_budget or
    /// not_allowed (including the worker/depth limit). Reusing clientRequestId with a different,
    /// added or removed parent yields idempotency_conflict. Absent parent creates a top-level fork.
    /// A missing source also yields thread_not_found, including for a top-level fork.
    /// After the 30-second native fork deadline, unknown_outcome means the engine may still create
    /// a native thread late. No GOAT thread exists in that case; a same-key retry forks natively
    /// again, leaving the earlier engine-side thread orphaned.
    #[serde(deserialize_with = "closed_fork_thread")]
    #[schemars(extend("additionalProperties" = false))]
    ForkThread {
        /// Optional ceiling captured on the new fork.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::bot::BotSessionCapabilities")]
        capabilities: Option<crate::bot::BotSessionCapabilities>,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "fork_parent"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        parent: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "RunId")]
        run_id: Option<RunId>,
        /// At most 200 Unicode scalars; whitespace-only uses the default, otherwise preserved.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "fork_title"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(max = 200))]
        title: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ForkWorktreeOptions")]
        worktree: Option<ForkWorktreeOptions>,
        /// The source thread's machine when it runs on another one: this host forwards the fork there
        /// and the fork is created on that machine (host status `remoteSideChatFork`; a host before it
        /// refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Submit a fork's selected completed run to its direct origin as a system followup.
    /// An absent runId selects the latest stable run. Retries use clientRequestId;
    /// changing source, target or requested run with the same key conflicts.
    /// A clientRequestId is honoured for 7 days; after that it is a new request.
    /// Refusals include `not_allowed` for a source that is not a direct fork, a missing or
    /// mismatched origin epoch, different projects when both have one, or an archived target.
    /// Older forks without an epoch in `ForkedFrom` cannot merge back. A selected source run
    /// that is not completed yields `failed_precondition` / `run_not_completed`; a missing
    /// requested run yields `failed_precondition` / `run_not_found`, and a source that moved past
    /// the selection yields `conflict` / `stale_run`. Other reasons include `thread_not_found`,
    /// `idempotency_conflict`, `unknown_outcome` when durable keys or reservation fail, and
    /// `not_available` for a transient preparation failure after its reservation is released.
    /// MCP callers receive `failed_precondition` / `no_active_run` if their calling run is no
    /// longer active; this refusal is not stored and a retry may run again.
    /// Stored rejections (missing source or target, lineage, archived target, invalid run) replay
    /// for seven days with the same `clientRequestId`; after fixing the cause, such as unarchiving
    /// the target, use a fresh ID. Pass-through refusals (`run_not_completed`, `not_found`,
    /// `invalid_request`, `permission_denied`) are not stored and re-evaluate on retry.
    /// The summary can also yield `payload_too_large` or `invalid_request`.
    #[serde(deserialize_with = "closed_merge_back")]
    #[schemars(extend("additionalProperties" = false))]
    MergeBack {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(with = "String", length(min = 1, max = 256))]
        thread_id: ThreadId,
        #[schemars(with = "String", length(min = 1, max = 256))]
        target_thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        run_id: Option<RunId>,
        /// Route to the thread owner when remoteMergeAndReceipts is advertised.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Create a thread, optionally with its first input.
    StartThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(deserialize_with = "known_thread_kind")]
        #[ts(as = "ThreadKindKnown")]
        #[schemars(with = "ThreadKindKnown")]
        kind: ThreadKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        bot_id: Option<BotId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        parent: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        side_chat_of: Option<ThreadId>,
        /// Destination machine; omitted for the local host. If offline, the UI keeps the send
        /// queued. It never automatically resends; `clientRequestId` makes execution at most once.
        /// With `sideChatOf`, the parent's machine: the side chat starts there (host status
        /// `remoteSideChatFork`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        /// Required for ordinary threads. A side chat can inherit its parent's selection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        model_selection: Option<ModelSelection>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "known_runtime_mode"
        )]
        #[ts(optional, as = "Option<RuntimeModeKnown>")]
        #[schemars(with = "Option<RuntimeModeKnown>")]
        runtime_mode: Option<RuntimeMode>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "known_interaction_mode"
        )]
        #[ts(optional, as = "Option<ProviderInteractionModeKnown>")]
        #[schemars(with = "ProviderInteractionModeKnown")]
        interaction_mode: Option<ProviderInteractionMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        text: Option<String>,
        /// Attachments for the first message, with `text` (C5-36): the same shape and rules as
        /// `send_input`'s `attachments`, including draft uploads minted without a thread, which
        /// this start binds to the new thread. `null` reads as absent, as for `send_input`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "known_attachments"
        )]
        #[ts(optional, as = "Option<Vec<ChatAttachmentInput>>")]
        #[schemars(with = "Option<Vec<ChatAttachmentInput>>")]
        attachments: Option<Vec<ChatAttachment>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        mode: Option<StartMode>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "workspace_strategy_input"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::WorkspaceStrategy")]
        workspace_strategy: Option<crate::WorkspaceStrategy>,
        /// The project the thread belongs to (C5-22, P5-W; v1 `thread.create` `projectId`).
        /// Absent-only (null is invalid), same id rule as the MCP inputs' `projectId`. The host
        /// refuses an unknown project with `not_found` / `project_not_found` (the reason the
        /// project frames use) and an archived one with `failed_precondition` /
        /// `project_archived` (a GOAT 2 reason, new with this field); when `cwd` is absent the
        /// thread starts in the project's `workspaceRoot`. The thread records it as
        /// `thread.created` `projectId`. A host
        /// build without that wiring answers a frame carrying it with `unavailable` /
        /// `not_available` (passing: a resend with the same `clientRequestId` runs again),
        /// never by starting a thread without its project.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "start_project_id"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::ProjectText")]
        project_id: Option<crate::ProjectId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        context_records: Option<Vec<crate::ComposerContextRecord>>,
    },
    /// Stop the thread's current run (the explicit Stop button).
    StopThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Stop a specific unowned native Codex turn that holds this thread's next start (GOAT 1
    /// `orchestration.stopHeldTurn`, `CodexHeldTurnStop.ts`). Names the exact `nativeTurnId`
    /// shown in `ThreadCard.startHold`, so an owned turn or replacement turn is never stopped;
    /// the pending start waits for that foreign turn to end and then starts automatically.
    #[serde(deserialize_with = "closed_stop_held_turn")]
    #[schemars(extend("additionalProperties" = false))]
    StopHeldTurn {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        native_turn_id: String,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteMoreThreadCommands`; a host before it refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Direct non-chat 1-click control of a thread's native provider goal (ChatGPT.app parity:
    /// `thread/goal/set { origin: "user", status: "active" | "paused" }` and
    /// `thread/goal/clear { origin: "user" }`). Never injects a user chat message, never sends
    /// an empty `turn/start`, and never writes a synthetic assistant turn.
    #[serde(deserialize_with = "closed_goal_control")]
    #[schemars(extend("additionalProperties" = false))]
    GoalControl {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        action: crate::GoalControlAction,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteMoreThreadCommands`; a host before it refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Stop chosen agents of `threadId` (the parent): app-owned child threads and provider-native
    /// subagents, each fenced by the run the client saw (P3-A agents view). Closed like the other
    /// closed frames, with 1..=256 `targets`, each agent named once (a repeat refuses the frame).
    /// Answer: `command_result` with `value.stopAgents`, one [crate::StopAgentResult] per target
    /// in request order; a `threadId` that does not exist answers `thread_not_found` and stops
    /// nothing. The real host refuses with
    /// `not_available` (through normal deduplication) until lane E2 builds it; the host it builds
    /// must follow these rules:
    ///
    /// - Fence: stop only the run `expectedRunId` names: for a thread target, that child's active
    ///   run; for a native target, the subagent while the parent's active run is `expectedRunId`.
    ///   Any other active run, or none, answers `not_running` and stops nothing, so a run started
    ///   after the client's snapshot is never stopped.
    /// - A thread target interrupts that one run and then always holds that child's queue, the
    ///   same hold `stop_thread` sets and released the same way: queued follow-ups stay queued
    ///   (not cancelled) until `resume_queue` or the next send that releases a `stop_thread` hold
    ///   (a person's input to the child, or the parent's `thread.send` to it). A stop never
    ///   releases it. Cascades to active descendants: when `expectedRunId` matches the child's
    ///   active run, wait-mode children and active app-owned descendant threads under that child
    ///   also receive a stop (`hold: true`), while the response still reports only the requested
    ///   target thread; when `expectedRunId` does not match (`not_running`), neither the child nor
    ///   any descendant is touched. A thread target that is not a child of `threadId` answers
    ///   `failed` and stops nothing.
    /// - `stopped` only after the terminal outcome: for a thread target that run's `run.finished`,
    ///   for a native target the subagent item's terminal status. The host waits at most 10 s per
    ///   command, for all targets in parallel; a target not terminal by then answers `stopping`,
    ///   and the client follows the card / item stream (it never infers the outcome from coalesced
    ///   cards). `runId` names the run stopped or stopping.
    /// - `unsupported`: the driver has no single-subagent stop. The planned engine capability is
    ///   `EngineSession::stop_subagent(subagent_id) -> Stopped | NotRunning | Unsupported`
    ///   (default `Unsupported`) in lane E's engine-api crate; it does not exist yet.
    /// - `failed`: the stop could not be delivered (engine error) or the target is not this
    ///   thread's agent.
    /// - Idempotency: `clientRequestId` reserves its arguments (other arguments with the same key
    ///   answer `idempotency_conflict`), but the result is not replayed: a retry with the same key
    ///   and arguments runs again and reports the current state, and the run fence means it never
    ///   stops a later run.
    #[serde(deserialize_with = "closed_stop_agents")]
    #[schemars(extend("additionalProperties" = false))]
    StopAgents {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[schemars(length(min = 1, max = 256))]
        targets: Vec<crate::StopAgentTarget>,
    },
    /// Release a queue held after a stop.
    ResumeQueue {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Answer an open request. For kind `resend` the outcome is `resend` or `dropped`.
    ResolveRequest {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        request_id: RequestId,
        #[serde(deserialize_with = "known_request_outcome")]
        #[ts(as = "RequestOutcomeKnown")]
        #[schemars(with = "RequestOutcomeKnown")]
        outcome: RequestOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        answers: Option<serde_json::Map<String, serde_json::Value>>,
        /// Kind `decision`: the chosen option id (with outcome `decided`). A typed answer is
        /// outcome `answered` with `text` and no `optionId` (host status `decisionFreeText`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        option_id: Option<String>,
    },
    /// Retry without typing a new message: a workspace_preparation failure, or a run the host
    /// stopped because its provider did not recover (the card's providerWait is exhausted): that
    /// run's messages are sent again as follow-ups (once per run and message, so a repeated Retry
    /// sends nothing more) and the wait leaves the card. When supported, a thread outside those
    /// states is refused as failed_precondition / not_retryable.
    #[serde(deserialize_with = "closed_retry_thread")]
    #[schemars(extend("additionalProperties" = false))]
    RetryThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        /// Skip project setup for this retry only.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        skip_setup: Option<bool>,
        /// Run ID of the observed setup refusal; required by the host when skipping.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "RunId")]
        expected_run_id: Option<RunId>,
    },
    /// A person approves the setup script or `post-checkout` hook a refused workspace preparation
    /// showed (its `workspace_preparation` item's `setupScriptApproval`, reason `setup_script` or
    /// `worktree_hook`), then the preparation is retried (Approve & Run). The host records the
    /// approval only when `expectedRunId` is that refusal's run, `expectedDigest` is the digest
    /// it showed, and the script or hook still hashes to it; anything else is refused and nothing
    /// is approved. Local threads only (no `machine`): never forwarded to a peer, offered to a
    /// phone, or reachable from an agent's MCP tools.
    #[serde(deserialize_with = "closed_approve_worktree_script")]
    #[schemars(extend("additionalProperties" = false))]
    ApproveWorktreeScript {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// Run ID of the refusal item the person saw.
        expected_run_id: RunId,
        /// Lowercase SHA-256 hex the refusal showed.
        #[schemars(length(min = 64, max = 64), regex(pattern = r"^[0-9a-f]{64}$"))]
        expected_digest: String,
    },
    /// Thread actions are answered by command_result; their effects arrive as thread.changed.
    #[serde(deserialize_with = "closed_settle_thread")]
    #[schemars(extend("additionalProperties" = false))]
    SettleThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "RunId")]
        expected_latest_run_id: Option<RunId>,
    },
    #[serde(deserialize_with = "closed_unsettle_thread")]
    #[schemars(extend("additionalProperties" = false))]
    UnsettleThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// A person takes over the tab or desktop an open `handoff` request holds (v1
    /// `PreviewHandoffs.ts` opening transition, :341-355). Repeatable and state-free: it writes
    /// no log line, never replays a cached reply (each call is checked afresh), and yields active
    /// agent screen/device control for the thread while keeping the handoff request open; its
    /// `clientRequestId` is reserved with its arguments, so another command reusing it is
    /// `idempotency_conflict`. Handing the screen back is `resolve_request {outcome: accept}`.
    /// Answered by `command_result` with `value.handoffTakeOver`, or the existing command reasons:
    /// `thread_not_found`, `request_not_found`, `invalid_request`, or `not_available` (disconnected
    /// remote machine).
    #[serde(deserialize_with = "closed_handoff_take_over")]
    #[schemars(extend("additionalProperties" = false))]
    HandoffTakeOver {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        request_id: crate::ids::RequestId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_snooze_thread")]
    #[schemars(extend("additionalProperties" = false))]
    SnoozeThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(deserialize_with = "valid_snooze_timestamp")]
        #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
        snoozed_until: String,
    },
    #[serde(deserialize_with = "closed_unsnooze_thread")]
    #[schemars(extend("additionalProperties" = false))]
    UnsnoozeThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_set_auto_settle")]
    #[schemars(extend("additionalProperties" = false))]
    SetAutoSettle {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        enabled: bool,
    },
    /// Pin a thread (v1 `thread.pin`, orchestrationV2.ts:2994-2999; Orchestrator.ts:3126-3140):
    /// written as `thread.changed {pinnedAt, pinOrderKey}`. Pinning a pinned thread changes nothing
    /// (it keeps its time and key). `orderKey` is the client's sort key (v1 fractional index); the
    /// host never invents one.
    PinThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(
            default,
            with = "crate::serde_util::pin_order_key_opt",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional, as = "Option<String>")]
        #[schemars(
            with = "Option<String>",
            length(min = 1, max = 128),
            regex(pattern = r"\S")
        )]
        order_key: Option<String>,
    },
    /// Unpin a thread (v1 `thread.unpin`, orchestrationV2.ts:3000-3004): clears `pinnedAt` and
    /// `pinOrderKey`; unpinning an unpinned thread changes nothing.
    UnpinThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Move a pinned thread (v1 `thread.pin.reorder`, orchestrationV2.ts:3005-3010): sets
    /// `pinOrderKey`.
    ReorderPinnedThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(with = "crate::serde_util::pin_order_key")]
        #[ts(as = "String")]
        #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
        order_key: String,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteMoreThreadCommands`; a host before it refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Delete a thread: cancel its active runs and background subagents, then remove its folder
    /// and card-index row; card subscribers receive `card_removed`. Running work, children,
    /// bots and unarchived state do not prevent a person's deletion. A missing thread is
    /// `thread_not_found`. MCP agent deletion has its own restrictions. When 7-day soft-delete
    /// receipts are enabled (the default), `command_result.value.deleteReceipt` carries the
    /// recovery receipt so the UI can offer immediate Undo.
    ///
    /// With `machine` naming another machine, the host forwards the delete to that machine (a host
    /// that sends `host_status.remoteDeleteArchive`; the machine must advertise
    /// `ui_thread_control.delete_archive/1`, otherwise `remote_outdated`), which deletes under its
    /// own soft-delete setting. The answer then carries no `deleteReceipt`: the receipt lives on
    /// that machine and only that machine can restore it.
    #[serde(deserialize_with = "closed_delete_thread")]
    #[schemars(extend("additionalProperties" = false))]
    DeleteThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// Machine that owns the thread; omitted for this host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// List non-expired, unrestored 7-day soft-delete recovery receipts on this host (owner
    /// scope `orchestration:read` per v1 RpcAuthorization.ts; allowed on local UI and
    /// owner-paired devices, refused for MCP agents and mesh peers). Answered by
    /// `command_result.value.deleteReceipts`.
    #[serde(deserialize_with = "closed_list_delete_receipts")]
    #[schemars(extend("additionalProperties" = false))]
    ListDeleteReceipts {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Restore a soft-deleted thread from its 7-day recovery receipt (owner scope
    /// `orchestration:operate` per v1 RpcAuthorization.ts; allowed on local UI and
    /// owner-paired devices, refused for MCP agents and mesh peers). Answered by
    /// `command_result.value.threadId`; the restored card arrives on `subscribe_cards`.
    #[serde(deserialize_with = "closed_restore_deleted_thread")]
    #[schemars(extend("additionalProperties" = false))]
    RestoreDeletedThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        receipt_id: String,
    },
    /// Permanently remove a soft-delete recovery receipt and its on-disk snapshot before the
    /// 7-day retention window expires (owner scope `orchestration:operate` per v1
    /// RpcAuthorization.ts; allowed on local UI and owner-paired devices, refused for MCP
    /// agents and mesh peers). Answered by `command_result.value.purgedDeleteReceiptId`.
    #[serde(deserialize_with = "closed_purge_delete_receipt")]
    #[schemars(extend("additionalProperties" = false))]
    PurgeDeleteReceipt {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        receipt_id: String,
    },
    /// Forget a remote machine's identity binding (R-D; R-E's Machines "Forget device"). `nodeId` is a machine row's
    /// MachineRef.nodeId (its R-E device id); forget never moves a device id to another node (that is trust_machine).
    /// Its binding and cached entry (last card, last seen) are dropped, its link closes and its cards go with one
    /// machine-scoped reset; for five minutes only the Pen node that held it may bind it again, so its own next hello
    /// re-binds it and a refused node still dialing cannot take it in the gap. Forgetting an honest, currently linked
    /// device is allowed. Answered by command_result with an empty value; `not_available` on a host without the mesh
    /// (passing: a resend with the same clientRequestId runs again); code `not_found`, reason `machine_not_found` when
    /// no device id `nodeId` is bound (a refused Pen node id included), replayed like a success.
    #[serde(deserialize_with = "closed_forget_machine")]
    #[schemars(extend("additionalProperties" = false))]
    ForgetMachine {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(
            length(min = 1, max = 256),
            regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
        )]
        node_id: String,
    },
    /// Trust a refused machine (R-D; R-E shows the identity alert's holder row and asks for an explicit confirmation
    /// first): bind `deviceId`, the bound device the person saw on the alert (its `holder`), to the refused Pen node
    /// `penNodeId`. The former holder loses its link and cards (one machine-scoped reset) and is refused, with an
    /// identity alert, on its next hello; the trusted node's alert clears and its next hello links it under that
    /// device id. The host answers code `conflict`, reason `identity_changed` when the node no longer claims that
    /// device id or the binding is no longer the one shown (a transfer never runs on stale information); code
    /// `not_found`, reason `machine_not_found` when no identity alert exists for `penNodeId`. `deviceId` must currently
    /// be bound to another Pen node (the alert's `holder`); otherwise (the device id is unbound, or the alert has no
    /// holder: a node that switched device ids, or a full table) the answer is `conflict` / `identity_changed`: such an
    /// alert cannot be trusted, and the recovery is forget_machine on that machine's own device row; `not_available` (passing)
    /// on a host without the mesh. Success: command_result with an empty value. Deduplicated by clientRequestId.
    #[serde(deserialize_with = "closed_trust_machine")]
    #[schemars(extend("additionalProperties" = false))]
    TrustMachine {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
        pen_node_id: String,
        #[schemars(
            length(min = 1, max = 256),
            regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
        )]
        device_id: String,
    },
    /// Read this host's computer-use permissions for Settings > Permissions (C5-38; P3-U serves
    /// it, macOS first). Answer: `command_result` with `computerUsePermissions`, or `not_available`
    /// (passing) where `host_status.computerUsePermissions` is not true. A read: the host asks the
    /// driver each time, a repeat with the same `clientRequestId` asks again and is never replayed.
    /// Closed, with one fixed error that never echoes input. With `machine` (only when
    /// `host_status.remoteComputerUse`) it reads that Pen-linked machine's permissions instead;
    /// granting them still happens at that machine's screen.
    #[serde(deserialize_with = "closed_computer_use_permissions")]
    #[schemars(extend("additionalProperties" = false))]
    ComputerUsePermissions {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        /// Settings > Computer use for another Pen-linked machine.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Reserved read: identical repeats rerun, never replay. Other commands or arguments under
    /// the key yield idempotency_conflict. Answer: computerUseApps, or not_available.
    #[serde(deserialize_with = "closed_list_computer_use_apps")]
    #[schemars(extend("additionalProperties" = false))]
    ListComputerUseApps {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another Pen-linked machine (Settings > Computer use
        /// for that machine; `host_status.remoteComputerUse`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Reserved read for the composer `@` picker: lists running GUI apps (plus visible window
    /// titles only when already permitted without triggering any OS TCC prompt) and installed
    /// desktop apps, annotated with `alwaysAllowed` for the optional `threadId` and
    /// `computerUseEnabled`. Identical repeats rerun, never replay. Answer: `desktopApps`, or
    /// `not_available` where `host_status.desktopApps` is not true.
    #[serde(deserialize_with = "closed_list_desktop_apps")]
    #[schemars(extend("additionalProperties" = false))]
    ListDesktopApps {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
    },
    /// Keyed write for UI clients only: never exposed to MCP or agents; the phone router's
    /// R-D slice 4 allow list must deny it unless the owner widens it. Revoking an absent grant
    /// succeeds. Answer computerUseApps contains the list after revoke. An unknown thread returns
    /// not_found / thread_not_found; malformed or out-of-bounds frames are bad_frame without echoing input.
    /// Always allow has no expiry and only person-started runs inherit it. P3-U records an engine-origin
    /// approval opened and resolved Withdrawn in one append, audit row "Always allow revoked: <app>".
    /// Both approval and revoke request.opened records carry the exact card name in computerUseApp.app;
    /// scans use that structured identity, never the clamped summary, and a Withdrawn revoke supersedes
    /// earlier AcceptForSession for that app. A running engine drops the app immediately.
    #[serde(deserialize_with = "closed_revoke_computer_use_app")]
    #[schemars(extend("additionalProperties" = false))]
    RevokeComputerUseApp {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[schemars(
            length(min = 1, max = 256),
            regex(
                pattern = r"^[^\s\x00-\x1f\x7f-\x9f\u2028\u2029]([^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029])?$"
            )
        )]
        app: String,
        /// The thread's machine when it runs on another Pen-linked machine (Settings > Computer use
        /// for that machine; `host_status.remoteComputerUse`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Person-only UI command: immediately halts all active computer-use sessions and leases on
    /// this host (or on `machine`, when forwarded by an owner-trusted full peer) until a person
    /// explicitly resumes computer use. Refused on agent, MCP, and non-full-peer surfaces.
    #[serde(deserialize_with = "closed_stop_computer_use")]
    #[schemars(extend("additionalProperties" = false))]
    StopComputerUse {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::computer_use_permissions::read_control_reason_opt"
        )]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 512),
            regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
        )]
        reason: Option<String>,
        /// Target machine when stopping computer use on another linked peer instead of this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Person-only UI command: explicitly resumes computer use on this host (or on `machine`,
    /// when forwarded by an owner-trusted full peer) after an emergency stop. Refused on agent,
    /// MCP, phone, and non-full-peer surfaces.
    #[serde(deserialize_with = "closed_resume_computer_use")]
    #[schemars(extend("additionalProperties" = false))]
    ResumeComputerUse {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        /// Target machine when resuming computer use on another linked peer instead of this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// "Pair a device" (R-D; R-E's Settings > Machines): a new Pen service invite for this machine, answered by
    /// command_result with value.phoneInvite {inviteId, qr, expiresAt}. It replaces this machine's live invite (one
    /// at a time; the old QR stops pairing). Code `resource_exhausted`, reason `phones_full` when MAX_PHONES (8)
    /// phones are listed. The QR text carries the invite secret: local UI socket only (refused on a Pen-delivered
    /// stream, not an MCP entry), never logged and never echoed. `not_available` (passing) on a host that serves no
    /// phones. Authority: the person at this machine's local UI (never a Pen-delivered stream or an MCP caller); the host
    /// logs it as the local UI's, without the QR. Deduplicated by clientRequestId without keeping the secret for a
    /// replay: a resend with the same clientRequestId is refused with code `conflict`, reason
    /// `invite_already_created` (fixed text, never the QR) and makes no second invite, so the QR already shown stays
    /// valid until it expires or a later call replaces it; a client that lost the answer sends a new clientRequestId
    /// to get a fresh invite (lane C P1). That refusal holds only while the host's dedupe entry for the key lives
    /// (the cache is bounded and in memory): once it is gone (evicted, or the host restarted) a same-key resend makes
    /// a fresh invite that replaces the earlier one, so the earlier QR stops pairing. The QR is never replayed. A
    /// client uses a new clientRequestId for every "Pair a device". `invite_already_created` means an invite was made,
    /// or is being made, by the first request with that key: when that first request then fails, its own refusal
    /// replaces the reservation and a resend runs again.
    #[serde(deserialize_with = "closed_create_phone_invite")]
    #[schemars(extend("additionalProperties" = false))]
    CreatePhoneInvite {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// The person's answer to a phone_pairing after comparing the six-digit code with the phone (R-D). Accept lists
    /// the phone (the Pen client list changes and the phone's pairing gets its answer); decline refuses it. Local UI
    /// socket only, and only for a pairing still waiting on the current invite. Code `conflict`, reason
    /// `already_answered` when it was answered (here or in another window); code `not_found`, reason
    /// `pairing_not_found` when no such pairing waits (expired or replaced); code `resource_exhausted`, reason
    /// `phones_full` when accepting would list a ninth phone. Every outcome also ends the pairing with
    /// phone_pairing_ended. Success: command_result with an empty value; deduplicated by clientRequestId.
    #[serde(deserialize_with = "closed_answer_phone_pairing")]
    #[schemars(extend("additionalProperties" = false))]
    AnswerPhonePairing {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(serialize_with = "crate::phone::write_phone_id")]
        #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
        pairing_id: String,
        accept: bool,
    },
    /// Revoke this machine's live invite (R-D slice 4; R-E's Cancel, and leaving the pairing dialog): the QR stops
    /// pairing at once (Pen service.invite.cancel) and every pairing still waiting on it ends with phone_pairing_ended,
    /// outcome `expired`. An inviteId that is not the live invite (expired, replaced or cancelled already) changes
    /// nothing and succeeds (cancelling is idempotent); a phone already listed stays listed (remove_phones removes it).
    /// Local UI socket only. `not_available` (passing) on a host that serves no phones. Success: command_result with an
    /// empty value; deduplicated by clientRequestId.
    #[serde(deserialize_with = "closed_cancel_phone_invite")]
    #[schemars(extend("additionalProperties" = false))]
    CancelPhoneInvite {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(serialize_with = "crate::phone::write_invite_id")]
        #[schemars(regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
        invite_id: String,
    },
    /// Remove phones from this machine (R-D; R-E's row "Remove" and "Revoke all others" send one frame): each listed
    /// phone's key leaves the Pen client list in one change and its open streams close at once. A lost phone's revoke
    /// is this command, and it never fails toward keeping access: the phones are dropped and their streams closed even
    /// when the list cannot be saved, and the save failure is reported after (code `internal`, reason
    /// `phones_not_saved`). When the Pen node does not take the smaller list (unreachable or refused), the phones are
    /// still dropped here and refused by this host's phone router, the host keeps sending the list until the node takes
    /// it, and the command answers code `unavailable`, reason `phones_not_revoked_at_node`, retryable, passing (a
    /// resend runs again and reports the node's state then). When the node does not take the list and the save fails
    /// too, the answer is `phones_not_revoked_at_node` (access before the file; the next list change saves the whole
    /// list). Ids not listed are ignored (removing is idempotent).
    /// Local UI socket only. Success: command_result with an empty value; deduplicated by clientRequestId.
    #[serde(deserialize_with = "closed_remove_phones")]
    #[schemars(extend("additionalProperties" = false))]
    RemovePhones {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(
            length(min = 1, max = 8),
            extend("uniqueItems" = true, "items" = {"type": "string", "pattern": "^[a-z2-7]{26}$"})
        )]
        #[serde(serialize_with = "crate::phone::write_phone_ids")]
        phone_ids: Vec<String>,
    },
    ArchiveThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        archived: bool,
        /// Machine that owns the thread; omitted for this host. Forwarded like `delete_thread`'s.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_regenerate_thread_title")]
    #[schemars(extend("additionalProperties" = false))]
    RegenerateThreadTitle {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    RenameThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        title: String,
    },
    /// Change engine settings or follow-up mode; written as `thread.changed`, applies from the
    /// next run.
    /// On a started thread, a `modelSelection` on another instance is a provider move (G16): the
    /// host writes `provider.switched` and hands the context off (see [crate::ProviderSwitched]),
    /// only when `providers.providerHandoff` is true and both instances support it. A move asked
    /// for during a run waits until the run ends; a second move while one is pending is refused
    /// with `conflict` / `handoff_pending`.
    ChangeThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        model_selection: Option<ModelSelection>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "known_runtime_mode"
        )]
        #[ts(optional, as = "Option<RuntimeModeKnown>")]
        #[schemars(with = "Option<RuntimeModeKnown>")]
        runtime_mode: Option<RuntimeMode>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "known_interaction_mode"
        )]
        #[ts(optional, as = "Option<ProviderInteractionModeKnown>")]
        #[schemars(with = "ProviderInteractionModeKnown")]
        interaction_mode: Option<ProviderInteractionMode>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "known_followup_mode"
        )]
        #[ts(optional, as = "Option<FollowUpModeKnown>")]
        #[schemars(with = "Option<FollowUpModeKnown>")]
        follow_up_mode: Option<FollowUpMode>,
    },
    /// Workspace-specific change from v1 thread.metadata.update; stale guards refuse with
    /// conflict / stale_workspace. Kept separate so the existing change_thread remains unchanged.
    #[serde(deserialize_with = "closed_change_thread_workspace")]
    #[schemars(extend("additionalProperties" = false))]
    ChangeThreadWorkspace {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        workspace_strategy: crate::WorkspaceStrategy,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nullable"
        )]
        #[ts(optional)]
        #[schemars(with = "Option<crate::AbsoluteWorktreePath>")]
        expected_worktree_path: Option<Option<crate::AbsoluteWorktreePath>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nullable"
        )]
        #[ts(optional)]
        #[schemars(with = "Option<crate::GitRefName>")]
        expected_branch: Option<Option<crate::GitRefName>>,
    },
    /// Move a thread into a worktree; result is worktreeHandoff.
    #[serde(deserialize_with = "closed_handoff_worktree")]
    #[schemars(extend("additionalProperties" = false))]
    HandoffWorktree {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one (host status `remoteThreadWorkspace`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        branch: crate::GitRefName,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::GitRefName")]
        base_ref: Option<crate::GitRefName>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        start_from_origin: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        run_setup_script: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::ContinuationPrompt")]
        continuation_prompt: Option<crate::ContinuationPrompt>,
    },
    /// Replace the text of a queued input (`input.changed {text}`).
    EditQueued {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        input_id: InputId,
        text: String,
    },
    /// Remove a queued input (`input.changed {cancelled: true}`).
    CancelQueued {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        input_id: InputId,
    },
    /// Set the queue order; `inputIds` lists every queued input in the new order.
    ReorderQueued {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        input_ids: Vec<InputId>,
    },
    /// Steer a queued input into the running turn (`input.changed {mode: steer}`).
    PromoteToSteer {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: ThreadId,
        /// The thread's machine when it runs on another one: this host forwards the command there
        /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        input_id: InputId,
    },
    /// Create a member bot and its `bot` thread.
    CreateBot {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        name: String,
        purpose: String,
        face: BotFace,
        model_selection: ModelSelection,
        /// `BotProfile.approvedFallbacks`, checked as on `update_bot`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        approved_fallbacks: Option<Vec<crate::ApprovedFallback>>,
    },
    /// Contains secrets: never log or persist this frame, including goat.jsonl and tracing.
    /// Electron main attaches as this host's desktop screen relay (P3-S; see
    /// [crate::screen_relay]). Live only. relayCredential is the separate credential the host
    /// minted and wrote only to host.json. The host answers with a command_result for reqId:
    /// ok, or an error whose reason is not_authorized (no or wrong credential, including a
    /// connection that only holds the UI token) or version_unsupported (version other than 2;
    /// any number is read so the host can say so; a client writes exactly 2). The frame is
    /// never echoed and never kept in the idempotency cache. One attachment per host: a newer
    /// one replaces the older, whose in-flight requests end unknown lost_channel.
    /// The desktop lists `permission_guide` when it can show the guide (packaged macOS);
    /// host_status.computerUsePermissionGuide turns true while such a desktop is attached.
    /// Capabilities are printable ASCII without spaces. Null is invalid.
    #[serde(deserialize_with = "closed_desktop_screen_attach")]
    #[schemars(extend("additionalProperties" = false))]
    DesktopScreenAttach {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(serialize_with = "screen_relay_version_out")]
        version: u8,
        epoch: crate::screen_relay::ScreenRelayEpoch,
        relay_credential: crate::screen_relay::ScreenRelayCredential,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenRelayMachine")]
        machine: Option<crate::screen_relay::ScreenRelayMachine>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenRelayCapabilities")]
        capabilities: Option<crate::screen_relay::ScreenRelayCapabilities>,
    },
    /// The desktop relay's answer to a [HostFrame::ScreenTabRequest] with the same id. Live
    /// only. outcome refused = nothing sent; unknown or a newer kind = possibly landed, never
    /// replayed.
    #[serde(deserialize_with = "closed_screen_tab_reply")]
    #[schemars(extend("additionalProperties" = false))]
    ScreenTabReply {
        id: crate::screen_relay::ScreenRelayRequestId,
        outcome: crate::screen_relay::ScreenTabOutcome,
    },
    /// Live only, never logged or replayed. Repeated ids after a reply receive the same reply.
    /// Shown says the prompt ran and the guide is open, never that the grant exists.
    /// already_granted is not sent today: the desktop cannot read the helper's grant.
    /// Refused proves nothing
    /// was sent; a newer outcome kind makes no such claim.
    #[serde(deserialize_with = "closed_permission_guide_reply")]
    #[schemars(extend("additionalProperties" = false))]
    PermissionGuideReply {
        id: crate::screen_relay::ScreenRelayRequestId,
        outcome: crate::screen_relay::PermissionGuideOutcome,
    },
    /// A desktop tab's state changed (P3-B's port state events), for the thread named by
    /// threadKey. Live only. The host drops an event whose tabRef.threadId is not threadKey's
    /// thread. Optional fields are absent-only (null is invalid).
    #[serde(deserialize_with = "closed_screen_tab_event")]
    #[schemars(extend("additionalProperties" = false))]
    ScreenTabEvent {
        thread_key: crate::screen_relay::ScreenRelayThreadKey,
        tab_ref: crate::screen_relay::ScreenTabRef,
        kind: crate::screen_relay::ScreenTabEventKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenTabController")]
        controller: Option<crate::screen_relay::ScreenTabController>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String")]
        #[schemars(length(max = 4096))]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "String")]
        #[schemars(length(max = 4096))]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenTabReset")]
        reset: Option<crate::screen_relay::ScreenTabReset>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "crate::screen_relay::ScreenTabNavPhase")]
        nav_phase: Option<crate::screen_relay::ScreenTabNavPhase>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        can_go_back: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "bool")]
        can_go_forward: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_opt"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64")]
        surface_generation: Option<u64>,
    },
    /// Subscribe to live memory subsystem and Pen memory sync status snapshots.
    SubscribeMemory {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        sub_id: String,
    },
    /// List memory files in the local memory store.
    MemoryListFiles {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        include_conflicts: Option<bool>,
    },
    /// Read one memory file document, optionally with revision history.
    MemoryReadFile {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        include_history: Option<bool>,
    },
    /// Write or update a memory file with optimistic concurrency and shrink protection.
    MemoryWriteFile {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        path: String,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        base_revision: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        allow_shrink: Option<bool>,
    },
    /// Search memory files with optional scope, project, thread, and result limit filters.
    MemorySearch {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        scope: Option<crate::MemoryScope>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        project_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        thread_id: Option<crate::ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        limit: Option<u32>,
    },
    /// Forget matching memory entries and emit a replicated tombstone.
    MemoryForget {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        memory_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        sentence: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        source_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        path: Option<String>,
    },
    /// Trigger an immediate Pen memory sync round with all peers or one target device.
    MemorySyncNow {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        device_id: Option<String>,
    },
    /// Compact the memory history, sync journal, and inbox storage.
    MemoryCompact {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Rebuild the derived memory FTS search index from disk.
    MemoryRebuildIndex {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Trigger an immediate memory consolidation (dreaming) run, optionally as a dry run.
    MemoryDreamNow {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        dry_run: Option<bool>,
    },
    /// Cancel an in-flight memory consolidation (dreaming) run.
    MemoryCancelDream {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Read the staged MEMORY.md dreaming proposal awaiting review.
    MemoryDreamPending {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Approve or dismiss the staged MEMORY.md dreaming proposal.
    MemoryDreamResolve {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        approve: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        expected_run_id: Option<String>,
    },
    /// Read one turn's structured memory receipt.
    #[serde(deserialize_with = "closed_memory_turn_receipt")]
    #[schemars(extend("additionalProperties" = false))]
    MemoryTurnReceipt {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        thread_id: crate::ThreadId,
        #[schemars(length(min = 1, max = 256))]
        turn_id: String,
        /// Route to the thread owner when remoteMergeAndReceipts is advertised.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// Approve and commit the staged `MEMORY.md` dreaming proposal.
    MemoryApprovePendingL1 {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        run_id: Option<String>,
    },
    /// Reject and discard the staged `MEMORY.md` dreaming proposal without modifying `MEMORY.md`.
    MemoryRejectPendingL1 {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        run_id: Option<String>,
    },
    /// List recorded memory mutation history runs, optionally filtered by limit and kind.
    MemoryListHistoryRuns {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        kind: Option<MemoryHistoryRunKind>,
    },
    /// Revert a recorded memory history run, optionally scoped to a single file path.
    MemoryRevertRun {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        run_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        path: Option<String>,
    },
    /// Remove a memory page revertibly: its pre-image is pinned in `.history/` and a revertible
    /// `remove` run is recorded (Permanent Forget is `memory_forget`). `baseRevision`, when given,
    /// must match the current revision.
    MemoryRemoveFile {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        base_revision: Option<String>,
    },
    /// Run a local semantic memory lifecycle action.
    MemorySemanticAction {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        action: String,
    },
    /// Preview the effective memory prompt assembled for the host or a specific bot.
    MemoryEffectivePrompt {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        bot_id: Option<String>,
    },
    /// List scheduled tasks on this host, optionally filtered by `projectId`.
    #[serde(deserialize_with = "closed_list_scheduled_tasks")]
    #[schemars(extend("additionalProperties" = false))]
    ListScheduledTasks {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 256))]
        project_id: Option<String>,
    },
    /// Create a persistent scheduled task on this host.
    #[serde(deserialize_with = "closed_create_scheduled_task")]
    #[schemars(extend("additionalProperties" = false))]
    CreateScheduledTask {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 256))]
        project_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 200))]
        title: Option<String>,
        #[schemars(length(min = 1, max = 120_000))]
        prompt: String,
        schedule: crate::ScheduledTaskSchedule,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        notification_policy: Option<crate::ScheduledTaskNotificationPolicy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 256))]
        bound_thread_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        fresh_session: Option<bool>,
    },
    /// Partially update an existing scheduled task on this host.
    #[serde(deserialize_with = "closed_update_scheduled_task")]
    #[schemars(extend("additionalProperties" = false))]
    UpdateScheduledTask {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(min = 1, max = 256))]
        scheduled_task_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 200))]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 120_000))]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        schedule: Option<crate::ScheduledTaskSchedule>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        notification_policy: Option<crate::ScheduledTaskNotificationPolicy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        enabled: Option<bool>,
        #[serde(
            default,
            deserialize_with = "crate::serde_util::present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::serde_util::Nullable<String>")]
        bound_thread_id: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        fresh_session: Option<bool>,
    },
    /// Permanently delete a scheduled task on this host.
    #[serde(deserialize_with = "closed_delete_scheduled_task")]
    #[schemars(extend("additionalProperties" = false))]
    DeleteScheduledTask {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(min = 1, max = 256))]
        scheduled_task_id: String,
    },
    /// Trigger an immediate manual run of a scheduled task on this host.
    #[serde(deserialize_with = "closed_run_scheduled_task")]
    #[schemars(extend("additionalProperties" = false))]
    RunScheduledTask {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(min = 1, max = 256))]
        scheduled_task_id: String,
    },
    /// Auto-bootstrap or upgrade a remote headless `goat2-host` server over key-only SSH and
    /// diagnose its provider CLIs.
    #[serde(deserialize_with = "closed_ssh_host_prepare")]
    #[schemars(extend("additionalProperties" = false))]
    SshHostPrepare {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(min = 1, max = 256))]
        host: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 1024))]
        archive: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 1024))]
        binary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 64, max = 64))]
        sha256: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 1024))]
        base_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 128))]
        version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 512))]
        data_dir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 512))]
        join_code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(range(min = 1, max = 65535))]
        port: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        force_upgrade: Option<bool>,
    },
    /// The SSH hosts a person can pick in Add a machine: literal `Host` names from `~/.ssh/config` and the files it
    /// includes (Pen's aliases among them), GOAT's own aliases and `known_hosts` entries no config names. Names
    /// only: never a host name, user, port or identity file. Local UI socket only.
    #[serde(deserialize_with = "closed_ssh_hosts_list")]
    #[schemars(extend("additionalProperties" = false))]
    SshHostsList {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Connect a machine over SSH (Add a machine): check the host and its key, install GOAT there and join it to
    /// this fleet. `target` is a ssh alias or an address (`user@host`, `host:port`, `[v6]:port`); `user` and
    /// `port` are for an address only. A key nobody approved answers `needs_trust` with its fingerprint and a
    /// single-use `trustToken` the host bound to the resolved endpoint and that key; the person connects again
    /// with the same target and the token, and the host pins the key only when it re-resolves the same endpoint
    /// and re-collects the same key. Each call takes a fresh `clientRequestId`. Local UI socket only.
    #[serde(deserialize_with = "closed_ssh_connect")]
    #[schemars(extend("additionalProperties" = false))]
    SshConnect {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(
            length(min = 1, max = 256),
            regex(pattern = r"^[^\x00-\x1f\x7f-\x9f]+$")
        )]
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 64),
            regex(pattern = r"^[^\x00-\x1f\x7f-\x9f]+$")
        )]
        user: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(with = "u16", range(min = 1, max = 65535))]
        port: Option<u16>,
        /// The `trustToken` of the `needs_trust` result whose key the person approved.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 16, max = 128),
            regex(pattern = r"^[A-Za-z0-9_-]+$")
        )]
        trust_token: Option<String>,
    },
    /// Forget an SSH host GOAT added for an address: remove its alias and pinned key (`~/.ssh/goat2-hosts`). The
    /// machine stays in the fleet until it is forgotten there. Local UI socket only.
    #[serde(deserialize_with = "closed_ssh_forget")]
    #[schemars(extend("additionalProperties" = false))]
    SshForget {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(
            length(min = 1, max = 256),
            regex(pattern = r"^[^\x00-\x1f\x7f-\x9f]+$")
        )]
        alias: String,
    },
    /// The online devices on this machine's tailnet that are not in this fleet yet, each with whether GOAT 2 answers
    /// there (Add a machine, first run J2). Never replayed: a repeat reads Tailscale and asks the devices again. Local
    /// UI socket only.
    #[serde(deserialize_with = "closed_tailnet_peers_list")]
    #[schemars(extend("additionalProperties" = false))]
    TailnetPeersList {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Join the fleet of the GOAT machine at a tailnet or LAN address with a six-digit code (first run J2 -> J3, Pen
    /// v1.10 Code join): this machine's Pen reaches that machine's directly, both show the same code, and the answer
    /// carries it. The join waits until `code_join_finish`. Refused when this machine is in a fleet with others.
    /// Never replayed. Local UI socket only.
    #[serde(deserialize_with = "closed_code_join_start")]
    #[schemars(extend("additionalProperties" = false))]
    CodeJoinStart {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        /// The other machine's address, as `tailnet_peers_list` gives it (an IP literal).
        #[schemars(length(min = 2, max = 45), regex(pattern = r"^[0-9A-Fa-f:.]+$"))]
        address: String,
        /// This machine's name in the joined fleet; absent keeps its Pen name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 32),
            regex(pattern = r"^[a-z0-9][a-z0-9._-]*$")
        )]
        name: Option<String>,
    },
    /// End a code join this machine started: `confirm` true when its person saw the same code on both screens
    /// (then waits until the other machine's person accepts, at most 10 minutes), false when the codes differ or the
    /// person cancels. Never replayed. Local UI socket only.
    #[serde(deserialize_with = "closed_code_join_finish")]
    #[schemars(extend("additionalProperties" = false))]
    CodeJoinFinish {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(min = 16, max = 16), regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
        join_id: String,
        confirm: bool,
    },
    /// Keep connections on this network open while an Add a machine dialog is open (docs/design/pen-lan-off.md rule 4
    /// B), so a new machine can join with a code: the dialog takes lease `leaseId` when it opens and renews it every
    /// minute, and ends it with `release` when it closes; a lease not renewed ends after 10 minutes. Refused on Windows
    /// (relay only) and on a host without `host_status.lanConnections`. The answer carries `lanConnections`. Never
    /// replayed. Local UI socket only.
    #[serde(deserialize_with = "closed_lan_lease")]
    #[schemars(extend("additionalProperties" = false))]
    LanLease {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(min = 1, max = 64), regex(pattern = r"^[A-Za-z0-9_-]{1,64}$"))]
        lease_id: String,
        release: bool,
    },
    /// Accept or decline a machine waiting in `host_status.codeJoins` (the Home's dock, J4). Accepting admits it
    /// once its own person confirmed the code too. Local UI socket only.
    #[serde(deserialize_with = "closed_code_join_answer")]
    #[schemars(extend("additionalProperties" = false))]
    CodeJoinAnswer {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[schemars(length(min = 16, max = 16), regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
        id: String,
        accept: bool,
    },
    /// Read this machine's owner name, machine name and how it reaches its other machines (first run, account
    /// menu). Never replayed: a repeat reads Pen and Tailscale again. Local UI socket only.
    #[serde(deserialize_with = "closed_identity_read")]
    #[schemars(extend("additionalProperties" = false))]
    IdentityRead {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Confirm or change the owner name (Pen's signed, mesh-wide owner record) and this machine's name (its Pen
    /// name), and mark both confirmed on this machine. An absent field keeps its value. Local UI socket only.
    #[serde(deserialize_with = "closed_identity_set")]
    #[schemars(extend("additionalProperties" = false))]
    IdentitySet {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 64))]
        owner_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(
            length(min = 1, max = 32),
            regex(pattern = r"^[a-z0-9][a-z0-9._-]{0,31}$")
        )]
        machine_name: Option<String>,
    },
    /// Check local and remote fleet machines for `goat2-host`, provider CLI, and OpenCodex updates.
    #[serde(deserialize_with = "closed_fleet_update_check")]
    #[schemars(extend("additionalProperties" = false))]
    FleetUpdateCheck {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        include_runtimes: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        force: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        hosts: Option<Vec<String>>,
    },
    /// Apply selected server and runtime updates across the fleet (OpenCodex Home before Children).
    #[serde(deserialize_with = "closed_fleet_update_apply")]
    #[schemars(extend("additionalProperties" = false))]
    FleetUpdateApply {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default)]
        server_ids: Vec<String>,
        #[serde(default)]
        runtime_ids: Vec<String>,
    },
    /// Sync OpenCodex's current models into Codex config on the Home machine and each Child.
    #[serde(deserialize_with = "closed_opencodex_sync")]
    #[schemars(extend("additionalProperties" = false))]
    OpencodexSync {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        hosts: Option<Vec<String>>,
    },
    /// Owner session (local UI or owner-paired Pen device; v1 `AuthStandardClientScopes` ->
    /// `settings:write`, plus `providers:manage` for provider-instance writes; refused for MCP
    /// agents and below-owner trust levels): import non-secret settings, provider instances,
    /// re-registered projects, and approved setup scripts from a local GOAT 2 (Dev) data dir
    /// without touching the source or overwriting existing files.
    #[serde(deserialize_with = "closed_import_from_dev")]
    #[schemars(extend("additionalProperties" = false))]
    ImportFromDev {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    /// Owner session (local UI or owner-paired Pen device; v1 `AuthStandardClientScopes` ->
    /// `settings:write`; refused for MCP agents and below-owner trust levels): dismiss the
    /// one-time first-run offer to import settings from GOAT 2 (Dev).
    #[serde(deserialize_with = "closed_dismiss_dev_import_offer")]
    #[schemars(extend("additionalProperties" = false))]
    DismissDevImportOffer {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
    },
    #[serde(deserialize_with = "closed_pr_run_action")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestRunAction {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestActionWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_update")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestUpdate {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestUpdateWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_comment")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestComment {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestCommentWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_update_comment")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestUpdateComment {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestCommentUpdateWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_submit_review")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestSubmitReview {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestSubmitReviewWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_reply_thread")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestReplyThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestThreadReplyWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_set_thread_resolution")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestSetThreadResolution {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestThreadResolutionWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_set_reaction")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestSetReaction {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestReactionWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_set_file_viewed")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestSetFileViewed {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestFileViewedWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_request_reviewers")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestRequestReviewers {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestReviewerRequestWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_set_labels")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestSetLabels {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestLabelChangeWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_reviewer_candidates")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestReviewerCandidates {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestReviewerCandidatesWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_label_candidates")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestLabelCandidates {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestLabelCandidatesWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_label_candidates")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestBaseCandidates {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestLabelCandidatesWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_capabilities")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestCapabilities {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        expected_account_id: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_workflow_runs")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestWorkflowRuns {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional, type = "number")]
        run_id: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        include_workflows: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_check_log")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestCheckLog {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        check_url: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_timeline")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestTimeline {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_timeline")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestViewedFiles {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_diff")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestDiff {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1))]
        cursor: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1))]
        commit: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 4096))]
        path: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::PullRequestDiffRevision")]
        revision: Option<crate::PullRequestDiffRevision>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_diff_file_contents")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestDiffFileContents {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1))]
        commit: Option<String>,
        change_type: crate::PullRequestChangeType,
        #[schemars(length(min = 1))]
        old_path: String,
        #[schemars(length(min = 1))]
        new_path: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_linked_threads")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestLinkedThreads {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_checkout")]
    #[schemars(extend("additionalProperties" = false))]
    GitPreparePullRequestThread {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        reference: crate::GitPullRequestReference,
        mode: crate::GitPreparePullRequestThreadMode,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_set_assignees")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestSetAssignees {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestAssigneeChangeWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_assignee_candidates")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestAssigneeCandidates {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestAssigneeCandidatesWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_set_milestone")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestSetMilestone {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestMilestoneChangeWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
    #[serde(deserialize_with = "closed_pr_milestone_candidates")]
    #[schemars(extend("additionalProperties" = false))]
    PullRequestMilestoneCandidates {
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        input: crate::PullRequestMilestoneCandidatesWireInput,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ThreadId")]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
    },
}

impl ClientFrame {
    /// The command's `clientRequestId`, the idempotency key. `None` for subscription frames.
    pub fn client_request_id(&self) -> Option<&str> {
        match self {
            Self::GetMachineNewThreadOptions {
                client_request_id, ..
            }
            | Self::LocateThread {
                client_request_id, ..
            }
            | Self::OpenMachine {
                client_request_id, ..
            }
            | Self::SetMachineInterest {
                client_request_id, ..
            }
            | Self::RetryMachine {
                client_request_id, ..
            }
            | Self::SetMachineEnabled {
                client_request_id, ..
            }
            | Self::SendInput {
                client_request_id, ..
            }
            | Self::RunStorageCleanup {
                client_request_id, ..
            }
            | Self::RespondWorktreeCleanupPreview {
                client_request_id, ..
            }
            | Self::GetThreadWorkspaceStatus {
                client_request_id, ..
            }
            | Self::ListWorktrees {
                client_request_id, ..
            }
            | Self::RemoveWorktree {
                client_request_id, ..
            }
            | Self::RestoreThreadWorkspace {
                client_request_id, ..
            }
            | Self::RevertCheckpoint {
                client_request_id, ..
            }
            | Self::UpdateSettings {
                client_request_id, ..
            }
            | Self::ClientSettingsUpdate {
                client_request_id, ..
            }
            | Self::UpsertMcpServer {
                client_request_id, ..
            }
            | Self::RemoveMcpServer {
                client_request_id, ..
            }
            | Self::PatchMcpServer {
                client_request_id, ..
            }
            | Self::RescanGlobalSkills {
                client_request_id, ..
            }
            | Self::RemoveGlobalSkill {
                client_request_id, ..
            }
            | Self::CloneProject {
                client_request_id, ..
            }
            | Self::CancelProjectClone {
                client_request_id, ..
            }
            | Self::CreateProject {
                client_request_id, ..
            }
            | Self::UpdateProject {
                client_request_id, ..
            }
            | Self::DeleteProject {
                client_request_id, ..
            }
            | Self::OpenProjectFolder {
                client_request_id, ..
            }
            | Self::AnswerSecretRequest {
                client_request_id, ..
            }
            | Self::ListSecrets {
                client_request_id, ..
            }
            | Self::CreateSecret {
                client_request_id, ..
            }
            | Self::RotateSecret {
                client_request_id, ..
            }
            | Self::RevokeSecret {
                client_request_id, ..
            }
            | Self::SlackChannel {
                client_request_id, ..
            }
            | Self::StartThread {
                client_request_id, ..
            }
            | Self::ForkThread {
                client_request_id, ..
            }
            | Self::MergeBack {
                client_request_id, ..
            }
            | Self::RetryThread {
                client_request_id, ..
            }
            | Self::ApproveWorktreeScript {
                client_request_id, ..
            }
            | Self::StopThread {
                client_request_id, ..
            }
            | Self::StopHeldTurn {
                client_request_id, ..
            }
            | Self::GoalControl {
                client_request_id, ..
            }
            | Self::StopAgents {
                client_request_id, ..
            }
            | Self::ResumeQueue {
                client_request_id, ..
            }
            | Self::ResolveRequest {
                client_request_id, ..
            }
            | Self::ArchiveThread {
                client_request_id, ..
            }
            | Self::SettleThread {
                client_request_id, ..
            }
            | Self::UnsettleThread {
                client_request_id, ..
            }
            | Self::HandoffTakeOver {
                client_request_id, ..
            }
            | Self::SnoozeThread {
                client_request_id, ..
            }
            | Self::UnsnoozeThread {
                client_request_id, ..
            }
            | Self::SetAutoSettle {
                client_request_id, ..
            }
            | Self::PinThread {
                client_request_id, ..
            }
            | Self::UnpinThread {
                client_request_id, ..
            }
            | Self::ReorderPinnedThread {
                client_request_id, ..
            }
            | Self::DeleteThread {
                client_request_id, ..
            }
            | Self::ListDeleteReceipts {
                client_request_id, ..
            }
            | Self::RestoreDeletedThread {
                client_request_id, ..
            }
            | Self::PurgeDeleteReceipt {
                client_request_id, ..
            }
            | Self::ForgetMachine {
                client_request_id, ..
            }
            | Self::TrustMachine {
                client_request_id, ..
            }
            | Self::CreatePhoneInvite {
                client_request_id, ..
            }
            | Self::ListComputerUseApps {
                client_request_id, ..
            }
            | Self::ListDesktopApps {
                client_request_id, ..
            }
            | Self::RevokeComputerUseApp {
                client_request_id, ..
            }
            | Self::StopComputerUse {
                client_request_id, ..
            }
            | Self::ResumeComputerUse {
                client_request_id, ..
            }
            | Self::ComputerUsePermissions {
                client_request_id, ..
            }
            | Self::AnswerPhonePairing {
                client_request_id, ..
            }
            | Self::CancelPhoneInvite {
                client_request_id, ..
            }
            | Self::CreateAttachmentUploadUrl {
                client_request_id, ..
            }
            | Self::RemovePhones {
                client_request_id, ..
            }
            | Self::RenameThread {
                client_request_id, ..
            }
            | Self::RegenerateThreadTitle {
                client_request_id, ..
            }
            | Self::ChangeThread {
                client_request_id, ..
            }
            | Self::ChangeThreadWorkspace {
                client_request_id, ..
            }
            | Self::HandoffWorktree {
                client_request_id, ..
            }
            | Self::EditQueued {
                client_request_id, ..
            }
            | Self::CancelQueued {
                client_request_id, ..
            }
            | Self::ReorderQueued {
                client_request_id, ..
            }
            | Self::PromoteToSteer {
                client_request_id, ..
            }
            | Self::CreateBot {
                client_request_id, ..
            }
            | Self::UpdateBot {
                client_request_id, ..
            }
            | Self::ArchiveBot {
                client_request_id, ..
            }
            | Self::RestoreBot {
                client_request_id, ..
            }
            | Self::DeleteBot {
                client_request_id, ..
            }
            | Self::ListBotNotes {
                client_request_id, ..
            }
            | Self::ListBotProposals {
                client_request_id, ..
            }
            | Self::ResolveBotProposal {
                client_request_id, ..
            }
            | Self::ListBotWork {
                client_request_id, ..
            }
            | Self::WorkStallWait {
                client_request_id, ..
            }
            | Self::WorkStallStop {
                client_request_id, ..
            }
            | Self::WriteBotNotes {
                client_request_id, ..
            }
            | Self::MarkRead {
                client_request_id, ..
            }
            | Self::GetTurnItem {
                client_request_id, ..
            }
            | Self::CreateAssetUrl {
                client_request_id, ..
            }
            | Self::ArtifactRenderOpen {
                client_request_id, ..
            }
            | Self::McpAppRequest {
                client_request_id, ..
            }
            | Self::TerminalOpen {
                client_request_id, ..
            }
            | Self::TerminalOpenTui {
                client_request_id, ..
            }
            | Self::TerminalList {
                client_request_id, ..
            }
            | Self::TerminalClose {
                client_request_id, ..
            }
            | Self::TerminalClear {
                client_request_id, ..
            }
            | Self::TerminalRestart {
                client_request_id, ..
            }
            | Self::ListRefs {
                client_request_id, ..
            }
            | Self::GitStatus {
                client_request_id, ..
            }
            | Self::VcsRefreshUpstream {
                client_request_id, ..
            }
            | Self::GitRunAction {
                client_request_id, ..
            }
            | Self::GitPull {
                client_request_id, ..
            }
            | Self::GitCreateBranch {
                client_request_id, ..
            }
            | Self::GitCheckoutBranch {
                client_request_id, ..
            }
            | Self::GitPreparePullRequestThread {
                client_request_id, ..
            }
            | Self::GitInit {
                client_request_id, ..
            }
            | Self::PublishRepository {
                client_request_id, ..
            }
            | Self::GitDeleteBranch {
                client_request_id, ..
            }
            | Self::ForgeProviders {
                client_request_id, ..
            }
            | Self::ForgeGithubApp {
                client_request_id, ..
            }
            | Self::PullRequestList {
                client_request_id, ..
            }
            | Self::PullRequestSearch {
                client_request_id, ..
            }
            | Self::PullRequestGet {
                client_request_id, ..
            }
            | Self::PullRequestRunAction {
                client_request_id, ..
            }
            | Self::PullRequestUpdate {
                client_request_id, ..
            }
            | Self::PullRequestComment {
                client_request_id, ..
            }
            | Self::PullRequestUpdateComment {
                client_request_id, ..
            }
            | Self::PullRequestSubmitReview {
                client_request_id, ..
            }
            | Self::PullRequestReplyThread {
                client_request_id, ..
            }
            | Self::PullRequestSetThreadResolution {
                client_request_id, ..
            }
            | Self::PullRequestSetReaction {
                client_request_id, ..
            }
            | Self::PullRequestSetFileViewed {
                client_request_id, ..
            }
            | Self::PullRequestRequestReviewers {
                client_request_id, ..
            }
            | Self::PullRequestSetLabels {
                client_request_id, ..
            }
            | Self::PullRequestReviewerCandidates {
                client_request_id, ..
            }
            | Self::PullRequestLabelCandidates {
                client_request_id, ..
            }
            | Self::PullRequestBaseCandidates {
                client_request_id, ..
            }
            | Self::PullRequestMilestoneCandidates {
                client_request_id, ..
            }
            | Self::PullRequestSetMilestone {
                client_request_id, ..
            }
            | Self::PullRequestAssigneeCandidates {
                client_request_id, ..
            }
            | Self::PullRequestSetAssignees {
                client_request_id, ..
            }
            | Self::PullRequestCapabilities {
                client_request_id, ..
            }
            | Self::PullRequestWorkflowRuns {
                client_request_id, ..
            }
            | Self::PullRequestCheckLog {
                client_request_id, ..
            }
            | Self::PullRequestTimeline {
                client_request_id, ..
            }
            | Self::PullRequestViewedFiles {
                client_request_id, ..
            }
            | Self::PullRequestDiff {
                client_request_id, ..
            }
            | Self::PullRequestDiffFileContents {
                client_request_id, ..
            }
            | Self::PullRequestLinkedThreads {
                client_request_id, ..
            }
            | Self::ThreadPullRequest {
                client_request_id, ..
            }
            | Self::LinkThreadPullRequest {
                client_request_id, ..
            }
            | Self::UnlinkThreadPullRequest {
                client_request_id, ..
            }
            | Self::WatchThreadPullRequest {
                client_request_id, ..
            }
            | Self::SearchThreads {
                client_request_id, ..
            }
            | Self::WorkspaceListEntries {
                client_request_id, ..
            }
            | Self::BrowseDirectory {
                client_request_id, ..
            }
            | Self::WorkspaceReadFile {
                client_request_id, ..
            }
            | Self::WorkspaceWriteFile {
                client_request_id, ..
            }
            | Self::WorkspaceAssetUrl {
                client_request_id, ..
            }
            | Self::NativeAppIconUrl {
                client_request_id, ..
            }
            | Self::WorkspaceGitStatus {
                client_request_id, ..
            }
            | Self::WorkspaceSearchEntries {
                client_request_id, ..
            }
            | Self::WorkspaceSearchContents {
                client_request_id, ..
            }
            | Self::RefreshProviders {
                client_request_id, ..
            }
            | Self::ProviderInstallStart {
                client_request_id, ..
            }
            | Self::ProviderInstallCancel {
                client_request_id, ..
            }
            | Self::ProviderAuthStart {
                client_request_id, ..
            }
            | Self::ProviderAuthRespond {
                client_request_id, ..
            }
            | Self::ProviderAuthCancel {
                client_request_id, ..
            }
            | Self::ProviderAuthLogout {
                client_request_id, ..
            }
            | Self::AcceptAcpRegistryUrlAuth {
                client_request_id, ..
            }
            | Self::SearchAcpRegistry {
                client_request_id, ..
            }
            | Self::PrepareAcpRegistryAgent {
                client_request_id, ..
            }
            | Self::SetProviderInstance {
                client_request_id, ..
            }
            | Self::DeleteProviderInstance {
                client_request_id, ..
            }
            | Self::MemoryListFiles {
                client_request_id, ..
            }
            | Self::MemoryReadFile {
                client_request_id, ..
            }
            | Self::MemoryWriteFile {
                client_request_id, ..
            }
            | Self::MemorySearch {
                client_request_id, ..
            }
            | Self::MemoryForget {
                client_request_id, ..
            }
            | Self::MemorySyncNow {
                client_request_id, ..
            }
            | Self::MemoryCompact {
                client_request_id, ..
            }
            | Self::MemoryRebuildIndex {
                client_request_id, ..
            }
            | Self::MemoryDreamNow {
                client_request_id, ..
            }
            | Self::MemoryCancelDream {
                client_request_id, ..
            }
            | Self::MemoryDreamPending {
                client_request_id, ..
            }
            | Self::MemoryDreamResolve {
                client_request_id, ..
            }
            | Self::MemoryTurnReceipt {
                client_request_id, ..
            }
            | Self::MemoryApprovePendingL1 {
                client_request_id, ..
            }
            | Self::MemoryRejectPendingL1 {
                client_request_id, ..
            }
            | Self::MemoryListHistoryRuns {
                client_request_id, ..
            }
            | Self::MemoryRevertRun {
                client_request_id, ..
            }
            | Self::MemoryRemoveFile {
                client_request_id, ..
            }
            | Self::MemorySemanticAction {
                client_request_id, ..
            }
            | Self::MemoryEffectivePrompt {
                client_request_id, ..
            }
            | Self::ListScheduledTasks {
                client_request_id, ..
            }
            | Self::CreateScheduledTask {
                client_request_id, ..
            }
            | Self::UpdateScheduledTask {
                client_request_id, ..
            }
            | Self::DeleteScheduledTask {
                client_request_id, ..
            }
            | Self::RunScheduledTask {
                client_request_id, ..
            }
            | Self::SshHostPrepare {
                client_request_id, ..
            }
            | Self::SshHostsList {
                client_request_id, ..
            }
            | Self::SshConnect {
                client_request_id, ..
            }
            | Self::SshForget {
                client_request_id, ..
            }
            | Self::TailnetPeersList {
                client_request_id, ..
            }
            | Self::CodeJoinStart {
                client_request_id, ..
            }
            | Self::CodeJoinFinish {
                client_request_id, ..
            }
            | Self::LanLease {
                client_request_id, ..
            }
            | Self::CodeJoinAnswer {
                client_request_id, ..
            }
            | Self::IdentityRead {
                client_request_id, ..
            }
            | Self::IdentitySet {
                client_request_id, ..
            }
            | Self::FleetUpdateCheck {
                client_request_id, ..
            }
            | Self::FleetUpdateApply {
                client_request_id, ..
            }
            | Self::OpencodexSync {
                client_request_id, ..
            }
            | Self::ImportFromDev {
                client_request_id, ..
            }
            | Self::DismissDevImportOffer {
                client_request_id, ..
            } => Some(client_request_id),
            _ => None,
        }
    }
}

/// `start_thread.mode`: whether the starter waits for the thread's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartMode {
    Async,
    Wait,
}

/// `command_result.value`: ids the command created or touched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineNewThreadOptions {
    pub projects: Vec<crate::Project>,
    pub providers: Vec<ServerProviderEntry>,
    /// Projects whose folders are inside a Git working tree.
    pub worktree_project_ids: Vec<crate::ProjectId>,
    /// The machine takes a person's Add project (browse, open or create a folder) from another
    /// machine (lane RP). Set by the host that asked, from the machine's own
    /// `ui_remote_panels.add_project/1` in its hello; omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub add_project: bool,
    /// The machine prepares a pull request checkout in a new worktree of its own for a person on
    /// another machine. Set by the host that asked, from the machine's own capability; omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub pr_worktree_checkout: bool,
}

/// Outcome of `stop_held_turn` (GOAT 1 `OrchestrationV2StopHeldTurnResult.outcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopHeldTurnOutcome {
    Stopped,
    Stopping,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StorageMeasurementStatus {
    Complete,
    Partial,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageMeasurement {
    pub status: StorageMeasurementStatus,
    pub categories: std::collections::BTreeMap<String, u64>,
    pub threads: std::collections::BTreeMap<String, u64>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u64>")]
    pub total_bytes: Option<u64>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u64>")]
    pub recoverable_bytes: Option<u64>,
}

/// Result of `handoff_take_over` once active agent control on the thread has yielded to the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffTakeOverResult {
    pub request_id: RequestId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::HandoffTarget")]
    pub target: Option<crate::HandoffTarget>,
    pub taken_over: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommandValue {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "StorageMeasurement")]
    pub storage_measurement: Option<Box<StorageMeasurement>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadLocation")]
    pub thread_location: Option<Box<ThreadLocation>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_clone_started: Option<Box<crate::ProjectCloneStarted>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_clone_action: Option<crate::ProjectCloneActionResult>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "MachineNewThreadOptions")]
    pub machine_new_thread_options: Option<MachineNewThreadOptions>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::WorktreeInventory")]
    pub worktree_inventory: Option<Box<crate::WorktreeInventory>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::WorktreeRemoval")]
    pub worktree_removal: Option<Box<crate::WorktreeRemoval>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::storage_cleanup::StorageCleanupReport")]
    pub storage_cleanup_report: Option<crate::storage_cleanup::StorageCleanupReport>,
    /// `run_storage_cleanup` / `respond_worktree_cleanup_preview`: the run this request started
    /// or joined (lane WC). Absent when the request started nothing.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::storage_cleanup::StorageCleanupRun")]
    pub storage_cleanup_run: Option<Box<crate::storage_cleanup::StorageCleanupRun>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::storage_cleanup::ThreadWorkspaceStatus")]
    pub thread_workspace_status: Option<Box<crate::storage_cleanup::ThreadWorkspaceStatus>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::storage_cleanup::ThreadWorkspaceRestoreResult")]
    pub thread_workspace_restore: Option<crate::storage_cleanup::ThreadWorkspaceRestoreResult>,
    /// Result of revert_checkpoint.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::vcs::CheckpointRevertResult")]
    pub checkpoint_revert: Option<crate::vcs::CheckpointRevertResult>,
    /// Result of handoff_worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree_handoff: Option<crate::WorktreeMcpHandoffResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub install_state: Option<ProviderInstallState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auth_state: Option<ProviderAuthState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub accepted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub registry_search: Option<AcpRegistrySearchResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub registry_prepare: Option<AcpRegistryPrepareResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub notes: Option<ChannelListBotNotesResult>,
    /// Result of `list_bot_work`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_work: Option<Vec<crate::bot::BotWorkRow>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn_item: Option<Box<TurnItem>>,
    /// Reply-only get_turn_item detail; absent unless a subagent transcript can be read. Never logged or live.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::SubagentActivity")]
    pub subagent_activity: Option<crate::SubagentActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "Option<BotProfile>")]
    pub bot: Option<Box<BotProfile>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_proposals: Option<Vec<crate::BotProposal>>,
    /// Result of create_phone_invite (R-D). Holds the invite secret: local UI socket only, never logged. Absent-only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PhoneInvite")]
    pub phone_invite: Option<crate::PhoneInvite>,
    /// `create_attachment_upload_url` (C5-36): where to POST the bytes. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::AttachmentUploadUrl")]
    pub attachment_upload: Option<crate::AttachmentUploadUrl>,
    /// Result of listing or revoking always-allowed apps; absent-only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ComputerUseApps")]
    pub computer_use_apps: Option<crate::ComputerUseApps>,
    /// Result of zero-prompt `list_desktop_apps` for the `@` picker; absent-only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::DesktopAppsListing")]
    pub desktop_apps: Option<crate::DesktopAppsListing>,
    /// `computer_use_permissions` (C5-38). Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ComputerUsePermissions")]
    pub computer_use_permissions: Option<Box<crate::ComputerUsePermissions>>,
    /// Result of `stop_computer_use` and `resume_computer_use`. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ComputerUseControlState")]
    pub computer_use_state: Option<crate::ComputerUseControlState>,
    /// Result of `handoff_take_over`. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "HandoffTakeOverResult")]
    pub handoff_take_over: Option<HandoffTakeOverResult>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_id: Option<InputId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_id: Option<RequestId>,
    /// True when this `clientRequestId` was already applied and the earlier result is returned. A
    /// refusal of a passing condition is not kept this way: its retry runs again ([ClientFrame]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deduped: Option<bool>,
    /// `terminal_open` / `terminal_open_tui`: the terminal started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub terminal: Option<crate::terminal::TerminalSummary>,
    /// `terminal_list`: the thread's terminals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub terminals: Option<Vec<crate::terminal::TerminalSummary>>,
    /// Result of list_refs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub list_refs: Option<crate::VcsListRefsResult>,
    /// Result of `git_status` (P3-G). Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GitStatusResult")]
    pub git_status: Option<Box<crate::GitStatusResult>>,
    /// Result of `git_run_action` (P3-G). Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GitActionResult")]
    pub git_action: Option<Box<crate::GitActionResult>>,
    /// Result of `git_pull`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GitPullResult")]
    pub git_pull: Option<crate::GitPullResult>,
    /// Result of `git_create_branch`. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GitCreateBranchResult")]
    pub git_create_branch: Option<crate::GitCreateBranchResult>,
    /// Result of `git_checkout_branch`. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GitCheckoutBranchResult")]
    pub git_checkout_branch: Option<crate::GitCheckoutBranchResult>,
    /// Result of `git_init`. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GitPreparePullRequestThreadResult")]
    pub git_prepare_pull_request_thread: Option<Box<crate::GitPreparePullRequestThreadResult>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GitInitResult")]
    pub git_init: Option<crate::GitInitResult>,
    /// Result of `publish_repository`. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PublishRepositoryResult")]
    pub publish_repository: Option<Box<crate::PublishRepositoryResult>>,
    /// Result of `git_delete_branch`. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GitDeleteBranchResult")]
    pub git_delete_branch: Option<crate::GitDeleteBranchResult>,
    /// Result of `forge_providers` (P3-G). Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<crate::ForgeProviderStatus>")]
    pub forge_providers: Option<Vec<crate::ForgeProviderStatus>>,
    /// Result of `forge_github_app` (forge lane L2). Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ForgeGithubAppStatus")]
    pub forge_github_app: Option<Box<crate::ForgeGithubAppStatus>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestListResult")]
    pub pull_request_list: Option<crate::PullRequestListResult>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestSearchResult")]
    pub pull_request_search: Option<Box<crate::PullRequestSearchResult>>,
    /// Result of `pull_request_get` (P3-G). Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestSummary")]
    pub pull_request: Option<crate::PullRequestSummary>,
    /// Result of `pull_request_get` when `includeDetail` is true (P3-G). Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestDetail")]
    pub pull_request_detail: Option<Box<crate::PullRequestDetail>>,
    /// Result of `thread_pull_request` (P3-G). Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ThreadPullRequestStatus")]
    pub thread_pull_request: Option<Box<crate::ThreadPullRequestStatus>>,
    /// Result of search_threads (P5-S).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub search_threads: Option<crate::ThreadSearchResults>,
    /// `create_asset_url`: the minted URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub asset_url: Option<crate::mcp_app::AssetUrl>,
    /// `artifact_render_open` (GOAT Artifacts P1-C): the frame URL and any bridge handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub artifact_render: Option<crate::ArtifactRender>,
    /// `mcp_app_request` `call_tool`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mcp_call_tool: Option<crate::mcp_app::McpAppCallToolResult>,
    /// Result of `rescan_global_skills` and `remove_global_skill` (W4-3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub global_skills: Option<crate::skills_mcp::GlobalSkillsInventory>,
    /// Redacted external MCP server config saved by `upsert_mcp_server` (W4-3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mcp_server: Option<crate::skills_mcp::McpServerConfig>,
    /// `mcp_app_request` `tool_info`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mcp_tool_info: Option<crate::mcp_app::McpAppToolInfo>,
    /// `mcp_app_request` `read_resource`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mcp_read_resource: Option<crate::mcp_app::McpAppReadResourceResult>,
    /// `workspace_list_entries`: the folder's children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_listing: Option<crate::workspace_files::WorkspaceListing>,
    /// `browse_directory`: the folder listed and its matching child folders (C5-23).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::browse::DirectoryBrowse")]
    pub directory_browse: Option<crate::browse::DirectoryBrowse>,
    /// `workspace_read_file`: the file's text (or one page of it).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::workspace_files::WorkspaceFile")]
    pub workspace_file: Option<crate::workspace_files::WorkspaceFile>,
    /// `workspace_write_file`: the file was saved.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::workspace_files::WorkspaceFileWritten")]
    pub workspace_file_written: Option<crate::workspace_files::WorkspaceFileWritten>,
    /// `workspace_git_status`: the workspace's changed paths.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::workspace_files::WorkspaceGitStatusList")]
    pub workspace_git_status: Option<crate::workspace_files::WorkspaceGitStatusList>,
    /// `workspace_search_entries`: matching file and folder names, best first.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::project_search::ProjectSearchEntriesResult")]
    pub workspace_search_entries: Option<crate::project_search::ProjectSearchEntriesResult>,
    /// `workspace_search_contents`: matching lines.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::project_search::ProjectSearchContentsResult")]
    pub workspace_search_contents: Option<crate::project_search::ProjectSearchContentsResult>,
    /// `create_project`: the new project (`commitError` when the first commit of a title-only
    /// creation failed; the project exists either way).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ProjectCreateResult")]
    pub project_created: Option<Box<crate::ProjectCreateResult>>,
    /// `update_project`: the updated project; `delete_project`: the deleted one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::Project")]
    pub project: Option<Box<crate::Project>>,
    /// `open_project_folder`: the folder's project and whether this command created it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ProjectOpened")]
    pub project_opened: Option<Box<crate::ProjectOpened>>,
    /// `stop_agents`: one result per target, in request order. Absent for every other command;
    /// never null.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::stop_agents::results"
    )]
    #[ts(optional, as = "Option<Vec<crate::StopAgentResult>>")]
    #[schemars(with = "Vec<crate::StopAgentResult>", length(max = 256))]
    pub stop_agents: Option<Vec<crate::StopAgentResult>>,
    /// Result of `stop_held_turn` (GOAT 1 `OrchestrationV2StopHeldTurnResult.outcome`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "StopHeldTurnOutcome")]
    pub stop_held_turn_outcome: Option<StopHeldTurnOutcome>,
    // Boxed like the other struct payloads here: `CommandValue` is held by value in many debug
    // async frames on the command path, so every inline byte costs stack ~180 times over.
    /// Result of `goal_control`: updated native thread goal and clear flag.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::GoalControlResult")]
    pub goal_control: Option<Box<crate::GoalControlResult>>,
    /// Result of `memory_list_files`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_files: Option<Vec<crate::MemoryFileEntry>>,
    /// Result of `memory_read_file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_file: Option<crate::MemoryFileDocument>,
    /// Result of `memory_write_file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_edit: Option<crate::MemoryEditResult>,
    /// Result of `memory_search`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_search: Option<crate::MemorySearchResult>,
    /// Result of `memory_forget`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_forget: Option<crate::MemoryForgetResult>,
    /// Result of `memory_sync_now`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_status: Option<Box<crate::MemoryStatusSnapshot>>,
    /// Result of `memory_compact`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_compact: Option<crate::MemoryCompactResult>,
    /// Result of `memory_rebuild_index`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_rebuild_index: Option<crate::MemoryRebuildIndexResult>,
    /// Result of `memory_dream_now`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_dream: Option<crate::MemoryDreamReport>,
    /// Result of `memory_cancel_dream`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_dream_cancelled: Option<bool>,
    // Boxed like the other struct payloads here: `CommandValue` is held by value in many debug
    // async frames on the command path, so every inline byte costs stack ~180 times over.
    /// Result of `memory_dream_pending`: the staged proposal, or absent when none is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_dream_pending: Option<Box<crate::MemoryDreamPendingApproval>>,
    /// Result of `memory_dream_resolve`: whether a pending proposal was resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_dream_resolved: Option<bool>,
    /// Result of `memory_turn_receipt`: the receipt, or absent when none was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_turn_receipt: Option<Box<crate::TurnMemoryReceipt>>,
    /// Result of `memory_approve_pending_l1` or `memory_reject_pending_l1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_pending_l1: Option<Box<crate::MemoryPendingL1ActionResult>>,
    /// Result of `memory_list_history_runs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_history_runs: Option<Vec<MemoryHistoryRun>>,
    /// Result of `memory_revert_run`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_revert: Option<MemoryRevertResult>,
    /// Result of `memory_remove_file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_remove: Option<crate::MemoryRemoveResult>,
    /// Result of `memory_semantic_action`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_semantic: Option<MemorySemanticStatus>,
    /// Result of `memory_effective_prompt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_effective_prompt: Option<MemoryEffectivePromptPreview>,
    /// Result of `query_usage`: the multi-window usage ledger snapshot. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::UsageLedgerSnapshot")]
    pub usage_ledger: Option<Box<crate::UsageLedgerSnapshot>>,
    /// Local client preferences, returned flat for client_settings_get/update.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub onboarding_started_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub onboarding_completed_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ModelSelection")]
    pub default_model_selection: Option<crate::ModelSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub main_bot_model_chosen_by_person: Option<bool>,
    /// Result of `keybindings_get` and `keybindings_save`: this machine's custom keyboard shortcuts,
    /// in file order. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<crate::KeybindingEntry>")]
    pub keybindings: Option<Vec<crate::KeybindingEntry>>,
    /// With `keybindings`: the file that holds them on this machine (`<dataDir>/keybindings.json`),
    /// shown in Settings > Shortcuts. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub keybindings_config_path: Option<String>,
    /// Result of `list_scheduled_tasks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scheduled_tasks: Option<Vec<crate::ScheduledTaskView>>,
    /// Result of `create_scheduled_task` or `update_scheduled_task`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "crate::ScheduledTaskView")]
    pub scheduled_task: Option<Box<crate::ScheduledTaskView>>,
    /// Result of `delete_scheduled_task`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scheduled_task_deleted: Option<bool>,
    /// Result of `run_scheduled_task`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "crate::ScheduledTaskRunResult")]
    pub scheduled_task_run: Option<Box<crate::ScheduledTaskRunResult>>,
    /// Result of `list_secrets`: metadata-only secret entries (never raw values).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<crate::ManagedSecretEntry>")]
    pub secrets: Option<Box<Vec<crate::ManagedSecretEntry>>>,
    /// Result of `create_secret` and `rotate_secret`: metadata-only secret entry (never raw value).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ManagedSecretEntry")]
    pub secret: Option<Box<crate::ManagedSecretEntry>>,
    /// Result of `revoke_secret`: id of the revoked host-managed secret.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub revoked_secret_id: Option<Box<String>>,
    /// Result of `slack_channel`: the Slack connection (never its tokens) and the op's answer.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::SlackChannelResult")]
    pub slack_channel: Option<Box<crate::SlackChannelResult>>,
    /// Result of `ssh_host_prepare`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::SshHostPrepareResult")]
    pub ssh_host_prepare: Option<Box<crate::SshHostPrepareResult>>,
    /// Result of `code_join_start`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::CodeJoinStarted")]
    pub code_join_started: Option<Box<crate::CodeJoinStarted>>,
    /// Result of `code_join_finish`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::CodeJoinResult")]
    pub code_join_result: Option<Box<crate::CodeJoinResult>>,
    /// Result of `code_join_answer`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::CodeJoinAnswer")]
    pub code_join_answer: Option<Box<crate::CodeJoinAnswer>>,
    /// Result of `tailnet_peers_list`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::TailnetPeerList")]
    pub tailnet_peers: Option<Box<crate::TailnetPeerList>>,
    /// Result of `lan_lease`: connections on this network after the lease changed.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::LanConnectionsStatus")]
    pub lan_connections: Option<Box<crate::LanConnectionsStatus>>,
    /// Result of `ssh_hosts_list`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::SshHostList")]
    pub ssh_hosts: Option<Box<crate::SshHostList>>,
    /// Result of `ssh_connect`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::SshConnectResult")]
    pub ssh_connect: Option<Box<crate::SshConnectResult>>,
    /// Result of `ssh_forget`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::SshForgetResult")]
    pub ssh_forget: Option<Box<crate::SshForgetResult>>,
    /// Result of `identity_read` and `identity_set`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::MachineIdentity")]
    pub identity: Option<Box<crate::MachineIdentity>>,
    /// Result of `fleet_update_check`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::FleetUpdateCheckResult")]
    pub fleet_update_check: Option<Box<crate::FleetUpdateCheckResult>>,
    /// Result of `fleet_update_apply`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::FleetUpdateApplyResult")]
    pub fleet_update_apply: Option<Box<crate::FleetUpdateApplyResult>>,
    /// Result of `opencodex_sync`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::OpenCodexSyncResult")]
    pub opencodex_sync: Option<Box<crate::OpenCodexSyncResult>>,
    /// Soft-delete recovery receipt returned by `delete_thread` when 7-day soft-delete is active.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadDeleteReceipt")]
    pub delete_receipt: Option<Box<ThreadDeleteReceipt>>,
    /// Result of `list_delete_receipts`: active, non-expired soft-delete recovery receipts.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ThreadDeleteReceipt>")]
    pub delete_receipts: Option<Box<Vec<ThreadDeleteReceipt>>>,
    /// Result of `purge_delete_receipt`: id of the permanently removed recovery receipt.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub purged_delete_receipt_id: Option<Box<String>>,
    /// Result of `import_from_dev` (owner sessions: local UI or owner-paired Pen device; refused for MCP agents). Absent-only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::DevImportReport")]
    pub dev_import: Option<crate::DevImportReport>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestActivity")]
    pub pull_request_timeline: Option<Box<crate::PullRequestActivity>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub pull_request_viewed_files: Option<Box<PullRequestViewedFiles>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub pull_request_check_log: Option<Box<PullRequestCheckLog>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub pull_request_workflow_runs: Option<Box<PullRequestWorkflowRuns>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestActionResult")]
    pub pull_request_action: Option<Box<crate::PullRequestActionResult>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestPermissionsResult")]
    pub pull_request_capabilities: Option<Box<crate::PullRequestPermissionsResult>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestReviewerCandidateList")]
    pub pull_request_reviewer_candidates: Option<Box<crate::PullRequestReviewerCandidateList>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestLabelCandidateList")]
    pub pull_request_label_candidates: Option<Box<crate::PullRequestLabelCandidateList>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub pull_request_base_candidates: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestAssigneeCandidateList")]
    pub pull_request_assignee_candidates: Option<Box<crate::PullRequestAssigneeCandidateList>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "crate::PullRequestMilestoneCandidateList")]
    #[ts(optional)]
    pub pull_request_milestone_candidates: Option<Box<crate::PullRequestMilestoneCandidateList>>,

    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestDiffResult")]
    pub pull_request_diff: Option<Box<crate::PullRequestDiffResult>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestDiffFileContentsResult")]
    pub pull_request_diff_file_contents: Option<Box<crate::PullRequestDiffFileContentsResult>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::PullRequestLinkedThreads")]
    pub pull_request_linked_threads: Option<Box<crate::PullRequestLinkedThreads>>,
    /// Result of `live_view_take_control` and `live_view_release_control`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::LiveViewControlState")]
    pub live_view_control: Option<Box<crate::LiveViewControlState>>,
    /// Result of `live_view_input` (carries `editable` for `probe` events).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::LiveViewInputAck")]
    pub live_view_input: Option<Box<crate::LiveViewInputAck>>,
}

/// Wire summary of a 7-day soft-delete recovery receipt for a deleted thread.
/// Host-internal snapshot paths never cross the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadDeleteReceipt {
    pub receipt_id: String,
    pub thread_id: ThreadId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ProjectId")]
    pub project_id: Option<crate::ProjectId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub branch: Option<String>,
    pub deleted_at: String,
    pub expires_at: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub restored_at: Option<String>,
}

/// Failure class, v1 `AgentSurfaceErrorCode` (`agentSurface/envelope.ts`). The domain cause goes in
/// [CommandError::reason].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentSurfaceErrorCode {
    InvalidRequest,
    Unauthenticated,
    PermissionDenied,
    NotFound,
    Conflict,
    Unavailable,
    Timeout,
    Expired,
    Cancelled,
    Internal,
    ResourceExhausted,
    FailedPrecondition,
    UnknownOutcome,
}

/// `command_result.error`, the v1 `AgentSurfaceError` shape.
///
/// Reasons the host uses (code / reason), as `goat2-host` `api/commands.rs` `Reason::code` maps them:
/// - `not_found` / `thread_not_found`, `request_not_found`, `bot_not_found`, `attachment_not_found`
///   (`create_asset_url`), `attachment_not_uploaded` (an attachment id with no finished upload,
///   C5-36), `provider_not_found`;
/// - `permission_denied` / `not_allowed`;
/// - `failed_precondition` / `steer_refused` (a steer refused at admission, nothing sent),
///   `restart_required`, `driver_unavailable`;
/// - `conflict` / `idempotency_conflict` (same `clientRequestId`, different arguments), `not_queued` (the
///   input left the queue, or `reorder_queued` did not list exactly the queued inputs), `stale_run` (the
///   thread received another run before settlement, v1 Orchestrator.ts:2801-2806), and `notes_changed`
///   (stale notes revision; planned, not sent yet);
/// - `resource_exhausted` / `child_budget`;
/// - `invalid_request` / `invalid_request`, `invalid_params` (an argument outside the values this
///   build takes, e.g. a `send_input` `mode` it does not know: answered on the frame's `reqId`,
///   nothing written), `payload_too_large`;
/// - `resource_exhausted` / `payload_too_large`: the answer would have been over
///   [crate::limits::HOST_FRAME_MAX_BYTES] (C5-28), so it was not sent; the same request gets
///   the same answer, so narrow it;
/// - `unavailable` / `not_available` (the command's host module has not landed yet);
/// - `unknown_outcome` / `unknown_outcome`;
/// - `internal` / `internal`.
///
/// `workspace_read_file` and `workspace_write_file` refuse with a v1
/// `ProjectFileFailure` tag as `reason` (project.ts:482-491 @ 916b5ccc1b2; an open domain, so a
/// newer host may add tags), as `goat2-host` `files/file_io.rs` `FileFailure` maps them:
/// `permission_denied` / `workspace_path_outside_root`, `resolved_path_outside_root`;
/// `failed_precondition` / `path_not_file`, `binary_file`, `unsupported_text_format`;
/// `conflict` / `changed_on_disk`; `not_found` / `deleted_on_disk`; `internal` / `operation_failed`.
/// Messages never include the path or contents.
/// `workspace_asset_url` is not served yet: once its `clientRequestId` is reserved it is answered
/// `unavailable` / `not_available`; a reservation that fails (for example `conflict` /
/// `idempotency_conflict`) is answered with that reservation error instead.
///
/// `workspace_list_entries` refuses with the listing's own reasons (`files/paths.rs` `FilesError`):
/// `invalid_request` / `invalid_request` (root not absolute); `not_found` / `workspace_root_not_found`;
/// `failed_precondition` / `workspace_root_not_directory`; `internal` / `workspace_root_stat_failed`;
/// `not_found` / `directory_list_failed` (the folder is gone) or `failed_precondition` /
/// `directory_list_failed` (a path outside the workspace or inside `.git`, not a folder, or a folder
/// that could not be read).
///
/// The project frames (`create_project`, `update_project`, `delete_project`,
/// `open_project_folder`) refuse with the reasons listed on `create_project`: `project_not_found`,
/// `project_conflict`, `project_not_empty`, `project_invalid` and `project_operation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommandError {
    pub code: AgentSurfaceErrorCode,
    /// The domain's own code, unchanged.
    pub reason: String,
    pub message: String,
    /// True only when repeating the command cannot duplicate an effect.
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub details: Option<serde_json::Value>,
}

/// Push relay registration target advertised to paired phones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PhonePushTarget {
    pub base_url: String,
    pub account_id: String,
}

/// Frames the host sends.
///
/// No frame is larger than [crate::limits::HOST_FRAME_MAX_BYTES] serialized (C5-28): a frame that
/// would be is replaced by an `error` frame with code `payload_too_large` (a subscription) or a
/// `command_result` error (a command), never sent cut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[allow(clippy::large_enum_variant)] // Keep the established command_result Rust API.
pub enum HostFrame {
    ProjectClones {
        sub_id: String,
        clones: Vec<crate::ProjectCloneSnapshot>,
    },
    /// Latest cleanup report; omitted when no report has been made.
    #[serde(deserialize_with = "closed_storage_cleanup_report")]
    #[schemars(extend("additionalProperties" = false))]
    StorageCleanupReport {
        sub_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::storage_cleanup::StorageCleanupReport")]
        report: Option<crate::storage_cleanup::StorageCleanupReport>,
    },
    /// The latest cleanup run on this host and its progress (lane WC), on the storage cleanup
    /// subscription: after the report frame on subscribe once a run started, then on every change
    /// (at most about twice a second while it runs). Older clients drop the unknown frame type.
    #[serde(deserialize_with = "closed_storage_cleanup_run")]
    #[schemars(extend("additionalProperties" = false))]
    StorageCleanupRun {
        sub_id: String,
        run: crate::storage_cleanup::StorageCleanupRun,
    },
    /// A durable artifact changed (GOAT Artifacts P1-B), on a `subscribe_artifacts` subscription
    /// only: its record after a create, update or promote, or as it was when it was deleted
    /// (`deleted`). Metadata only, never artifact text. Sent only to a client that subscribed, so
    /// an older client never meets this frame type.
    #[serde(deserialize_with = "closed_artifact_updated")]
    #[schemars(extend("additionalProperties" = false))]
    ArtifactUpdated {
        sub_id: String,
        artifact: crate::ArtifactRecord,
        /// True when the artifact was deleted. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        deleted: bool,
    },
    /// Entire live fleet snapshot, sent on subscribe and whenever it changes; never stored.
    Fleet {
        sub_id: String,
        snapshot: crate::FleetSnapshot,
    },
    /// Initial compact fleet summary snapshot (`subscribe_fleet_summary`); never stored.
    FleetSummary {
        sub_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        seq: u64,
        machines: Vec<crate::FleetMachineSummary>,
        alert_count: u32,
    },
    /// Incremental delta for a compact fleet summary subscription; never stored.
    FleetDelta {
        sub_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        seq: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<crate::FleetMachineSummary>>")]
        updated: Vec<crate::FleetMachineSummary>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<String>>")]
        removed: Vec<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        alert_count: Option<u32>,
    },
    /// Every machine's provider limits for `subscribe_fleet_usage`, sent once on subscribe (lane
    /// goat2_p6_fleet_usage); never stored. Machines sorted by node id.
    FleetUsage {
        sub_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        seq: u64,
        machines: Vec<crate::FleetMachineUsage>,
    },
    /// The machines whose limits changed since the last `fleet_usage` / `fleet_usage_delta` of this
    /// subscription (`updated`, each whole) and the node ids that no longer have readings
    /// (`removed`); never stored. `seq` goes up by one per frame.
    FleetUsageDelta {
        sub_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        seq: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<crate::FleetMachineUsage>>")]
        updated: Vec<crate::FleetMachineUsage>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<String>>")]
        removed: Vec<String>,
    },
    /// Live memory subsystem and Pen sync status snapshot, sent on subscribe and on change.
    MemoryStatus {
        sub_id: String,
        status: crate::MemoryStatusSnapshot,
    },
    /// Multi-window usage ledger snapshot, sent on `subscribe_usage` and on change.
    Usage {
        sub_id: String,
        snapshot: Box<crate::UsageLedgerSnapshot>,
    },
    /// Whole, live, non-persisted host status snapshot.
    HostStatus {
        sub_id: String,
        /// True when the selected source-control text generator is ready.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        git_text_generation: bool,
        pressure: crate::HostPressure,
        disk: crate::HostDiskPressure,
        admission: crate::HostAdmission,
        /// Folders whose disk checks do not answer in time (P0 2026-12-05), oldest first, at most 32;
        /// absent when none. Each carries the host's hint (on macOS: a privacy prompt to answer or
        /// Full Disk Access to grant).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<crate::HostFolderNotResponding>>")]
        #[schemars(length(max = 32))]
        folders_not_responding: Vec<crate::HostFolderNotResponding>,
        /// Present when this host serves phones (R-D): R-E's pairing controls stay Planned without it. Absent-only.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::PhoneCapacity")]
        phones: Option<crate::PhoneCapacity>,
        /// This host accepts thread and machine scope on workspace file frames.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        workspace_files_thread_scope: bool,
        /// This host routes remote-thread Files, terminal and Git/Version Control frames to the
        /// thread's owning machine over authenticated peer links.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_panels: bool,
        /// This host forwards `mark_read` naming another machine to that machine (a host before this
        /// field ignores `machine` and would mark a same-id local thread). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_mark_read: bool,
        /// This host forwards the thread commands that name another machine (change_thread, queue edits,
        /// retry_thread, stop_agents, rename/title, settle/snooze/pin, get_turn_item, revert_checkpoint)
        /// to that machine. A host before this field ignores `machine` on the open frames and would act
        /// on a same-id local thread, so clients send `machine` only when this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_thread_commands: bool,
        /// This host runs the bot model policy ([crate::BOT_MODEL_POLICY_CAPABILITY]): approved
        /// fallbacks, `send_input.modelOverride`, structured model refusals and
        /// `run.accepted.actualExecution`. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        bot_model_policy: bool,
        /// This host forwards `delete_thread` and `archive_thread` naming another machine to that
        /// machine (a host before this field refuses the `machine` field). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_delete_archive: bool,
        /// This host forwards a side chat start (`start_thread` with `sideChatOf` and `machine`) and
        /// `fork_thread` with `machine` to the machine that owns the thread, which creates the side
        /// chat or fork there. A host before this field refuses both. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_side_chat_fork: bool,
        /// This host forwards `reorder_pinned_thread` and `stop_held_turn` naming another machine to
        /// that machine (a host before this field refuses the `machine` field). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_more_thread_commands: bool,
        /// This host forwards workspace status, restore, change and handoff to the thread's machine.
        /// Omitted when false; older hosts refuse the machine field.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_thread_workspace: bool,
        /// This host forwards thread-targeted worktree removal to its owning machine.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_remove_worktree: bool,
        /// This host accepts `background` on `run_storage_cleanup` and
        /// `respond_worktree_cleanup_preview` and sends `storage_cleanup_run` frames (lane WC).
        /// Omitted when false; older hosts refuse the field.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        storage_cleanup_background: bool,
        /// This host forwards merge back and memory receipt requests to the thread owner.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_merge_and_receipts: bool,
        /// True when this host's `delete_thread` keeps a 7-day recovery receipt (Recently deleted),
        /// false when it deletes permanently (`GOAT2_SOFT_DELETE_RECEIPTS=0`), so delete dialogs say
        /// which before they ask. Absent from a host before this field (it soft-deletes by default).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        soft_delete_receipts: Option<bool>,
        /// This host routes machine-targeted settings and provider frames (`subscribe_settings`,
        /// `subscribe_providers`, `update_settings`, `set_provider_instance`,
        /// `delete_provider_instance`, `refresh_providers`) to the named Pen peer. Omitted when
        /// false (older hosts drop unknown `machine` fields and would apply writes locally).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_settings: bool,
        /// This host also routes machine-targeted `provider_install_start`,
        /// `provider_install_cancel` and `provider_auth_logout` to the named Pen peer. Clients send
        /// those frames with `machine` only when this is true: an older host drops the unknown
        /// `machine` and would install or sign out on itself. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_provider_setup: bool,
        /// This host runs a machine-targeted sign-in or ACP registry step (`provider_auth_start`,
        /// `provider_auth_respond`, `provider_auth_cancel`, `accept_acp_registry_url_auth`,
        /// `search_acp_registry`, `prepare_acp_registry_agent` with `machine`) on the named Pen peer,
        /// which runs it with its own CLI and credential store. Clients send `machine` on those
        /// frames only when this is true. Omitted when false (older hosts drop unknown `machine`
        /// fields and would run them locally).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_provider_flows: bool,
        /// This host also routes machine-targeted `subscribe_storage_cleanup` and
        /// `run_storage_cleanup` to the named Pen peer (Settings > Storage for another machine).
        /// Clients send those frames with `machine` only when this is true: an older host drops
        /// the unknown `machine` and would clean itself. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_storage: bool,
        /// This host also routes machine-targeted Source Control frames (`forge_providers` without
        /// `threadId` or `cwd`, `forge_github_app`) to the named Pen peer (Settings > Source Control for
        /// another machine: its git and forge CLIs and its GitHub App sign-in). Clients send
        /// `machine` on them only when this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_source_control: bool,
        /// This host also routes machine-targeted `computer_use_permissions` to the named Pen peer
        /// (Settings > Computer use for another machine: its permissions, helper and readiness).
        /// Clients send `machine` on it only when this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_computer_use: bool,
        /// This host also routes machine-targeted Skills & MCP frames (`rescan_global_skills`
        /// without `threadId`, `remove_global_skill`, `patch_mcp_server`, `remove_mcp_server`) to
        /// the named Pen peer. Clients send those frames with `machine` only
        /// when this is true: an older host drops the unknown `machine` and would act on itself.
        /// Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_skills_mcp: bool,
        /// This host adds and changes MCP servers on another Pen-linked machine:
        /// `upsert_mcp_server` with `machine` (command, arguments, URL and secret values) goes to
        /// the named peer, which stores it; replies and feeds show secrets only as set or not set.
        /// Clients send `machine` on it only when this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_mcp_edit: bool,
        /// This host keeps this machine's custom keyboard shortcuts (`keybindings_get`,
        /// `keybindings_save`, `keybindings_updated`; Settings > Shortcuts saves to
        /// `<dataDir>/keybindings.json`). Clients send those frames only when this is true. Omitted
        /// when false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        keybindings: bool,
        /// This host accepts `measure_storage`. Omitted on older hosts.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        storage_measure: bool,
        /// This host sends a person's answer to a secret request of a thread on another machine
        /// (`answer_secret_request` with `machine`) to that machine, over the direct peer link and
        /// never into a cache or log. Clients send `machine` on it only when this is true. Omitted
        /// when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_secret_answers: bool,
        /// This host takes a typed answer to a durable decision: `resolve_request` with outcome
        /// `answered`, `text` and no `optionId` on a `decision` request, and `decision.answer`
        /// with `text`. Clients offer the answer box on a decision only when this is true (a host
        /// before it refuses that outcome). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        decision_free_text: bool,
        /// This host serves the push budget (capability [crate::PUSH_CAPABILITY]: `set_push`,
        /// `set_cards_open`, `subscribe_cards.options`). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        push: bool,
        /// This host serves images, files and pages of a thread on another machine
        /// (`create_asset_url` / `workspace_asset_url` with `machine`): that machine mints the URL and
        /// this host streams its bytes over the direct peer link. Clients send `machine` on them only
        /// when this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_assets: bool,
        /// This host reads the skills of a thread on another machine from that machine
        /// (`rescan_global_skills` with `threadId` and `machine`) for the composer's `$` menu.
        /// Clients send `machine` on it only when this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_skills: bool,
        /// This host marks the turns a checkpoint file restore undid (`TurnCheckpoint.reverted` in
        /// `vcs_diff` turns), so the UI reads them from the host instead of browser storage. Omitted
        /// when false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        checkpoint_revert_markers: bool,
        /// This host relays the live preview frames of a thread on another machine
        /// (`subscribe_preview_frames` with `machine`). Clients send `machine` on it only when
        /// this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_preview: bool,
        /// This host serves `subscribe_fleet_usage` (lane goat2_p6_fleet_usage): every machine's
        /// provider limits, with account keys on them. Clients show the fleet view only then.
        /// Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        fleet_usage: bool,
        /// True when this host can keep the machine awake while agents work (C5-35; v1 environment
        /// capability `keepAwakeWhileAgentsWork`, environment.ts:255, true on macOS, Linux and
        /// Windows, KeepAwake.ts:27 @916b5ccc1b2). The UI shows the setting only then. Omitted when
        /// false, which is also what a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        keep_awake_while_agents_work: bool,
        /// This host's durable artifact store is open (capability [crate::ARTIFACTS_CAPABILITY],
        /// GOAT Artifacts P1-B): it serves `subscribe_artifacts` and the `artifact.*` agent tools.
        /// Omitted when false, which is also what a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        artifacts: bool,
        /// Connections on this network (docs/design/pen-lan-off.md). Omitted by a host that does not drive Pen's
        /// switch, as a host before this field sends; the UI shows the switch only when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        lan_connections: Option<crate::LanConnectionsStatus>,
        /// True when this host runs the real computer-use engine.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        computer_use_apps: bool,
        /// True when this host answers zero-prompt `list_desktop_apps` for the `@` picker. Omitted
        /// when false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        desktop_apps: bool,
        /// True when this host answers `computer_use_permissions` (C5-38; P3-U sets it where the
        /// computer-use driver can report its grants, macOS first). The UI shows Settings >
        /// Permissions' live grants only then. Omitted when false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        computer_use_permissions: bool,
        /// True when this host implements the permission guide relay. Absent when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        computer_use_permission_guide: bool,
        /// True when this host serves the screen relay to the desktop (P3-S; GOAT2_SCREEN_RELAY on
        /// and relay protocol 2). The desktop attaches only when this is true. Omitted when false,
        /// as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        screen_relay: bool,
        /// The relay accepts redacted browser-owner metadata on tab events.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        screen_relay_owner_metadata: bool,
        /// True while a desktop adapter is attached to this host's screen relay, so screen cells
        /// can drive its tabs (P3-S). Meaningful only together with `screenRelay`: the host sends
        /// it only when both hold, and a client ignores it without `screenRelay`. Omitted when
        /// false (no desktop attached, or the relay off), as a host before this field sends; tab
        /// calls then answer browser_unavailable with a next step.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        screen_relay_ready: bool,
        /// True when this host serves forge / PR and Git commit/push actions (P3-G; PART1.md
        /// split-feature switch). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        forge: bool,
        /// True when this host serves live VCS status/branch subscriptions (`subscribe_vcs_status`,
        /// `subscribe_vcs_branch`) and explicit isolated upstream refresh (`vcs_refresh_upstream`).
        /// Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        vcs_live_status: bool,
        /// True when this host supports host-side unlink tombstones, `watch_thread_pull_request`,
        /// `subscribe_pull_request_refreshes`, and card PR/watch state projection. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        thread_pr_tracking: bool,
        /// This host supports fast-forward Git pulls.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        git_pull: bool,
        /// True when this host serves metadata-only managed secrets WS commands (`list_secrets`,
        /// `create_secret`, `rotate_secret`, `revoke_secret`). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        secrets: bool,
        /// True when this host serves the `slack_channel` command (Slack settings and the Socket
        /// Mode bridge). Omitted when false; Settings > Channels then says Slack is unavailable.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        slack_channel: bool,
        /// True when this host resolves remote `@thread` composer context records
        /// (`ComposerContextRecord::Thread.machine`) through cross-host peer reads. Omitted when
        /// false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_thread_context: bool,
        /// True when this host's bot work watchdog runs (`GOAT2_BOT_WATCHDOG`): a bot's worker quiet
        /// for 20 minutes is told on the bot's thread (`user.notified` `stall`) and `work_stall_wait`
        /// is answered. The Stop/Wait line shows only then. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        bot_stall_alerts: bool,
        /// True when run-fenced Stop on a watchdog notice is available.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        bot_stall_stop: bool,
        /// True when this host keeps the bot work ledger (`GOAT2_BOT_WATCHDOG`) and serves its rows
        /// (`list_bot_work`, `bot_work_changed`). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        bot_work_ledger: bool,
        /// True when this host answers `ssh_hosts_list`, `ssh_connect` and `ssh_forget` (Add a machine over SSH).
        /// The UI draws Add a machine only then. Omitted when false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        ssh_connect: bool,
        /// This host supports listing and resolving bot proposals.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        bot_proposals: bool,
        /// True when this host answers `tailnet_peers_list` (this tailnet's machines not in this fleet yet). Omitted
        /// when false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        tailnet_peers: bool,
        /// True when this host answers `code_join_start`, `code_join_finish` and `code_join_answer` (Pen v1.10
        /// code join). Omitted when false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        code_join: bool,
        /// Machines waiting to join this fleet through this machine with a code (the Home's dock, J4), soonest to
        /// expire first; at most 4. Omitted when none.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "crate::code_join::code_joins"
        )]
        #[ts(optional, as = "Option<Vec<crate::CodeJoinRequest>>")]
        #[schemars(length(max = 4))]
        code_joins: Vec<crate::CodeJoinRequest>,
        /// True when this host keeps `BotProfile.tools` from `update_bot.tools` (and stops a bot's
        /// work when they narrow). The bot Tools editor shows only then: an older host drops the
        /// field and answers ok (GOAT 1 gated it on `capabilities.goatBotTools`,
        /// `GoatBotEditBotDialog.tsx:33` @ 916b5ccc1b2). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        bot_tools: bool,
        /// True when this host answers `identity_read` and `identity_set` (owner and machine name, first run).
        /// Omitted when false, as a host before this field sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        machine_identity: bool,
        /// Present on a Nightly or Release host when a local GOAT 2 (Dev) data dir exists with
        /// importable state. Absent on Dev hosts or when no Dev data dir exists.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::DevImportStatus")]
        dev_import: Option<crate::DevImportStatus>,
        /// PR wire commands served by this host; omitted when forge is disabled.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<String>>")]
        pull_request_methods: Vec<String>,
        /// Route health of this host's provider instances: whether each reaches the model endpoint it routes
        /// through (P1 backlog 2026-12-03). At most 64, one per instance, never empty: omitted when the host has
        /// nothing to say, which is also what a host before this field sends.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "crate::host_status::provider_routes",
            serialize_with = "crate::host_status::serialize_provider_routes"
        )]
        #[ts(as = "Option<Vec<crate::ProviderRouteHealth>>", optional)]
        #[schemars(length(min = 1, max = 64))]
        provider_routes: Vec<crate::ProviderRouteHealth>,
    },
    /// This machine's paired phones, whole, on subscribe_phones and on every change (R-D); at most 8, sorted by id.
    /// Local UI socket only. Closed: an unknown member is refused.
    #[serde(deserialize_with = "closed_phones")]
    #[schemars(extend("additionalProperties" = false))]
    Phones {
        sub_id: String,
        #[serde(
            deserialize_with = "crate::phone::read_phones",
            serialize_with = "crate::phone::write_phones"
        )]
        #[schemars(length(max = 8), extend("uniqueItems" = true))]
        phones: Vec<crate::PhoneRow>,
    },
    /// A phone that scanned this machine's QR waits for the person (R-D): show `code` and ask them to compare it
    /// with the phone, then answer_phone_pairing. `name` and `platform` are what the phone sent (display only).
    /// `inviteId` names the QR it used, so a stale QR can be dropped. Ended by phone_pairing_ended. Local UI only.
    /// Closed: an unknown member is refused.
    #[serde(deserialize_with = "closed_phone_pairing")]
    #[schemars(extend("additionalProperties" = false))]
    PhonePairing {
        sub_id: String,
        #[serde(
            deserialize_with = "crate::phone::read_phone_id",
            serialize_with = "crate::phone::write_phone_id"
        )]
        #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
        pairing_id: String,
        #[serde(
            deserialize_with = "crate::phone::read_invite_id",
            serialize_with = "crate::phone::write_invite_id"
        )]
        #[schemars(regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
        invite_id: String,
        #[serde(
            deserialize_with = "crate::phone::read_code",
            serialize_with = "crate::phone::write_code"
        )]
        #[schemars(regex(pattern = r"^[0-9]{6}$"))]
        code: String,
        #[serde(
            deserialize_with = "crate::phone::read_name",
            serialize_with = "crate::phone::write_name"
        )]
        #[schemars(
            length(min = 1, max = 64),
            regex(
                pattern = r"^[^\u0000-\u001f\u007f-\u009f\u2028\u2029\s](?:[^\u0000-\u001f\u007f-\u009f\u2028\u2029]*[^\u0000-\u001f\u007f-\u009f\u2028\u2029\s])?$"
            )
        )]
        name: String,
        #[serde(
            deserialize_with = "crate::phone::read_platform",
            serialize_with = "crate::phone::write_platform"
        )]
        #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9._-]{0,31}$"))]
        platform: String,
        #[serde(
            deserialize_with = "crate::phone::read_time",
            serialize_with = "crate::phone::write_time"
        )]
        #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
        expires_at: String,
    },
    /// A pairing ended, however it ended (R-D): accepted or declined (here or in another window), expired, or full
    /// (accepting would list a ninth phone). The pairing dialog closes on it. Local UI only. Closed: an unknown member
    /// is refused.
    #[serde(deserialize_with = "closed_phone_pairing_ended")]
    #[schemars(extend("additionalProperties" = false))]
    PhonePairingEnded {
        sub_id: String,
        #[serde(
            deserialize_with = "crate::phone::read_phone_id",
            serialize_with = "crate::phone::write_phone_id"
        )]
        #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
        pairing_id: String,
        outcome: crate::PhonePairingOutcome,
    },
    /// Whole list of live projects in the host's stored order; no host field.
    Projects {
        sub_id: String,
        projects: Vec<crate::Project>,
    },
    Providers {
        sub_id: String,
        /// Present when this feed serves another Pen-linked machine; absent for the local host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        providers: Vec<ServerProviderEntry>,
        /// True when this host can move a started thread to another provider instance (G16,
        /// `provider.switched`). A UI offers the switch only when this is true AND both
        /// instances report `supportsProviderSwitchingViaHandoff`, never on the engine flag
        /// alone. Present only as `true`; absent on hosts before E2's handoff delivery (H2).
        #[serde(
            default,
            skip_serializing_if = "crate::serde_util::is_false",
            deserialize_with = "crate::serde_util::true_when_present"
        )]
        #[ts(type = "true", optional)]
        #[schemars(schema_with = "crate::serde_util::true_schema")]
        provider_handoff: bool,
    },
    /// Every open inbox item (answer for `subscribe_inbox`). Without `part` the frame is the whole
    /// list, as before. With `part` (C5-20; sent only to a subscription that set `acceptParts`)
    /// the list is split over several frames: the host sends one snapshot's parts back to back,
    /// all with the same `snapshotId`, `index` 0, 1, 2, ... and `last: true` on the final one.
    /// Back to back means no other `inbox` frame of that subscription comes between them (frames
    /// of other subscriptions, cards or threads, may), and a host never abandons a snapshot
    /// partway: it finishes it, then sends the next. Each part's `items` serialize to at most
    /// [crate::limits::INBOX_PART_MAX_BYTES] bytes of JSON, with one exception: the host never cuts
    /// an item, and an item whose JSON alone is larger travels alone in its own part (the only
    /// kind of part over the bound; an item's context is bounded, but its title, options and
    /// questions are not). A part is empty only when the whole list is. The client collects the
    /// parts of one `snapshotId` and replaces its whole list only when the `last` part arrives;
    /// until then it keeps showing the previous list. Anything else on that subscription before
    /// the `last` part (another `snapshotId`, an `inbox` frame without `part`, an `index` that
    /// is not the next one, or a first part with `index` above 0) is a host error. An unfinished
    /// snapshot belongs to its subscription: the client drops it on such an error, on
    /// `unsubscribe`, on an `error` frame for that `subId` and when the connection drops. After a
    /// host error it unsubscribes and subscribes again; subscribing again always uses a new `subId`
    /// (a host writes no frame of a subscription once it is unsubscribed or replaced; a client still
    /// ignores any frame under the old `subId`, which an older host may send, C5-33). A host that
    /// cannot send a part (for example its send queue for that subscription
    /// is full) ends the subscription with an `error` frame for that `subId`; it never skips a part.
    /// A host may send a list that fits in one frame (its own outgoing message limit) whole or as
    /// one part (`index` 0, `last: true`), and never sends a truncated list.
    Inbox {
        sub_id: String,
        items: Vec<crate::decision::DecisionItem>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "InboxPart")]
        part: Option<InboxPart>,
        /// Threads whose items this list leaves out because they could not be read (C5-31). Carried
        /// by a whole list or by the `last` part of a split snapshot; on a whole list or a completed
        /// snapshot, absence means the host reported no unreadable thread. A non-last part carrying it
        /// is a host error (C5-20's procedure: drop the snapshot, subscribe again with a new `subId`).
        /// The client shows that `total` threads couldn't be read. goat2-host fills it from goat2
        /// ca59cd03b0 on (lane E), so absence means every thread was read; an older host never sends
        /// it and may leave out a damaged thread silently. Absent-only; null is invalid.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "InboxUnreadable")]
        unreadable: Option<InboxUnreadable>,
    },
    /// New bot attention events in `sequence` order (answer for `subscribe_attention`). With
    /// `gap` (C5-22, lane E): no event numbered `gap.from` to `gap.to` (inclusive) will arrive.
    /// At least one event in it was lost before this subscription got it (pruned from the recent
    /// window, or dropped), and the range may include numbers that never had an event. `events`
    /// may be empty or hold events after `gap.to`. The client reloads its attention view, or
    /// treats the range as read; it never waits for it.
    Attention {
        sub_id: String,
        events: Vec<crate::attention::ChannelAttentionEvent>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "AttentionGap")]
        gap: Option<AttentionGap>,
    },
    /// The current host settings (answer for `subscribe_settings`).
    Settings {
        sub_id: String,
        /// Present when this feed serves another Pen-linked machine; absent for the local host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        #[ts(optional)]
        #[schemars(with = "ClosedMachineRef")]
        machine: Option<crate::MachineRef>,
        settings: crate::settings::HostSettings,
        /// True when the host injects external MCP servers and `agentToolListing` into engine
        /// sessions (W4-3 Slice 2). Absent or `false` in Slice 1 so the UI shows an honest notice.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        external_mcp_injection_enabled: Option<bool>,
    },
    /// Drop every card held for this subscription; fresh cards follow. With `machine` (R-D): drop only that
    /// machine's cards and DROP that machine's `cursor.remotes` entry (the next `cards_caught_up` carries the
    /// new one; a client that resubscribes before it sends none for that machine); the local cards, the local
    /// cursor and the client's caught-up state are untouched. `epoch` is then the new generation of the host's
    /// projection of that machine. Sent only to a subscription with `includeRemote`, and only when that
    /// machine's entry cannot be served (another generation, ahead, or older than the host keeps), when a
    /// subscription that sent a cursor has no entry for that machine (for example it resubscribed before that
    /// machine's replay ended: it then gets this reset, then all of that machine's current cards), or when the
    /// machine left the mesh. A client
    /// that sets `includeRemote` must apply it to that machine only; a client that treats every `cards_reset`
    /// as a full reset must not set `includeRemote`. Order: never before the first `cards_caught_up` of a
    /// cursorless subscription; a subscription that sent a cursor gets, for each unservable machine, this reset
    /// first, then that machine's fresh cards, then its first `cards_caught_up` (local catch-up may interleave).
    /// Per machine, no card from before the reset comes after it. A machine that left the mesh gets one such
    /// reset with no cards after it, and the next fleet frame no longer lists it; one that leaves before the
    /// first `cards_caught_up` of a cursorless subscription is simply left out. A machine's own store changing
    /// epoch is never a reset: the host sends the differences as card_changed / card_removed.
    ///
    /// Every machine-scoped reset, live or on resume or for a machine that left, is followed by that machine's
    /// fresh cards (possibly none) and then a `cards_caught_up` carrying the whole cursor (for a machine that
    /// left, without an entry for it). So a client drops that machine's cards at the reset, as above, treats
    /// the machine as replaying, and ends the replay at the next `cards_caught_up`: the cards it got in
    /// between are that machine's current cards.
    CardsReset {
        sub_id: String,
        reason: ResetReason,
        epoch: Epoch,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
    },
    /// A changed (or, after a reset, current) card. `card.cardSeq` is the new cursor for this host's cards; for a
    /// card with `machine` set it is the host's seq in that machine's projection and never moves the local
    /// cursor (R-D).
    CardChanged {
        sub_id: String,
        card: Box<ThreadCard>,
    },
    /// Several changed cards at once, each as one `card_changed` would carry it, in the order they
    /// would have gone (at most [crate::CARDS_CHANGED_MAX]). Sent only on a connection that turned
    /// coalescing on (`set_push`).
    CardsChanged {
        sub_id: String,
        #[schemars(length(min = 1, max = 256))]
        cards: Vec<ThreadCard>,
    },
    /// How the threads folded under one launcher stand, on a `foldLaunched` cards subscription: sent
    /// after the launcher's own card for every launcher with folded threads (again after each answer
    /// for the client's cursor), then whenever the summary changes; `summary` absent when none is
    /// folded under it any more.
    LaunchFold {
        sub_id: String,
        launcher: crate::CardKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<crate::LaunchFoldSummary>,
    },
    /// A deleted thread.
    CardRemoved {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        /// As `CardChanged`: with `machine` set, the host's seq in that machine's projection (R-D).
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        card_seq: u64,
    },
    /// The subscription holds everything up to `cursor`, which is the whole cursor (local and remotes); the
    /// client keeps the latest one it got. Later frames on the same subscription follow every live
    /// machine-scoped `cards_reset` (a reset on resume comes before the first one; see there) and may also
    /// come when a slow machine catches up: each carries the whole
    /// cursor and is never behind an earlier one on that subscription,
    /// meaning per entry: the local `cardSeq` and each machine's `cardSeq` never fall within the same epoch
    /// (a machine-scoped reset in between starts that machine over). The host batches them (never one per
    /// card). For a cursorless subscription with `includeRemote`, the first one comes only after the local
    /// store and every reachable machine have sent their cards (an unreachable machine counts as caught up with
    /// what the host holds for it, or nothing).
    CardsCaughtUp {
        sub_id: String,
        cursor: CardCursor,
        /// Remote machines whose cards the client gets only in part (R-D; the host caps each machine's
        /// projection): sorted by `nodeId`, no repeats, at most 256, absent when empty (null is invalid).
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "remote_list::deserialize",
            serialize_with = "remote_list::serialize"
        )]
        #[ts(optional, as = "Option<Vec<RemoteCardsTruncated>>")]
        #[schemars(length(max = 256), extend("uniqueItems" = true))]
        remotes_truncated: Vec<RemoteCardsTruncated>,
        /// `true`: `cursor.remotes` lists only the machines whose entry moved since this subscription's
        /// previous `cards_caught_up`; the client replaces those entries (by `nodeId`) in the cursor it
        /// holds and keeps the rest. Sent only on a connection that turned coalescing on (`set_push`),
        /// where every flush of held cards ends with one `cards_caught_up`; never on the first one of a
        /// subscription, nor on the first one after a machine left it, after any `cards_reset` (this
        /// host's or a machine's) or after an answer for the client's cursor (those carry the whole
        /// cursor). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        delta: bool,
    },
    /// The first frame of every PEER stream (R-D; lane C review 2026-11-30): sent exactly once by the peer router
    /// (path /mesh/cards over the Pen 2 service stream goat2) before any other frame. Never sent on the UI socket;
    /// a UI client that ever sees one ignores it. `hello` is the sender's protocol range and capabilities: a
    /// receiver whose range does not overlap refuses the link (logged), never attaches it partly; capabilities are
    /// an open set (an unknown flag is kept and ignored, a missing flag means not supported). `machine` is the
    /// sender's own MachineRef (its R-E device id; `name` is display only, nothing is keyed on it). The receiving
    /// host checks it and never takes it on trust: the stream is Pen-proved to the node it dialed, and a device id
    /// stays bound to the first node it arrived through (the host's disk-only binding table; trust on first use): a device id
    /// another node holds, a device id other than the one this node presented before, or a device id that already
    /// has a live link (the newer link is refused, both node ids logged) refuses the link, and the fleet shows a
    /// fleet alert of kind identity. A second mesh_hello, or any frame before it, closes the link; the receiver
    /// waits at most [crate::limits::MESH_HELLO_WAIT_SECS] for it. Unknown fields inside are ignored (mesh record,
    /// R-C3). Every identity refusal is logged with both Pen node ids; cards attach only after the check passes,
    /// under the bound device id. The identity alert names the refused Pen node with a fixed name, never the
    /// hello's machine or name (a refused hello's name is never shown). HostFrame is internally tagged, so a frame
    /// type this build does not know fails to decode: the peer client decodes each peer frame as a JSON value first
    /// and skips an unknown type (logged once per type), so the next additive peer frame does not break an older
    /// host (a catch-all variant is a lane C follow-up).
    MeshHello {
        hello: crate::MeshHello,
        machine: crate::MachineRef,
    },
    /// The first frame of every PHONE stream (R-D slice 4; M-A, M-B): sent exactly once by the phone router (GET /ws over
    /// the Pen 2 service stream goat2, dialled by a phone this machine lists) before any other frame. Never sent on the
    /// UI socket or a peer stream; a UI client that ever sees one ignores it. `hello` is the host's range of the phone
    /// wire (protocolVersion / minProtocolVersion, from 1) and its capabilities (an open set: an unknown flag is
    /// ignored, a missing one means not supported); a phone whose range does not overlap closes and asks for an update.
    /// `environmentId` and `label` are this machine's device id and name, the same values as the pairing answer's
    /// (one host function makes both): the phone compares environmentId with the one it saved when it paired and
    /// closes on a mismatch, and a phone whose pairing answer was lost (its stream ended after the person accepted)
    /// learns them here on its first connection as a listed client. `phoneId` is the phone's own listed id (the
    /// pairing answer's deviceId). A second phone_hello, or any frame before it, is a protocol error: the phone closes
    /// and dials again. Unknown fields are ignored on read (phone and host version apart).
    PhoneHello {
        hello: crate::MeshHello,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        push: Option<PhonePushTarget>,
        #[serde(
            deserialize_with = "crate::machine::read_id",
            serialize_with = "crate::machine::write_id"
        )]
        #[schemars(
            length(min = 1, max = 256),
            regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
        )]
        environment_id: String,
        #[serde(
            deserialize_with = "crate::machine::read_text",
            serialize_with = "crate::machine::write_text"
        )]
        #[schemars(
            length(min = 1, max = 256),
            regex(
                pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029][^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
            )
        )]
        label: String,
        #[serde(
            deserialize_with = "crate::phone::read_phone_id",
            serialize_with = "crate::phone::write_phone_id"
        )]
        #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
        phone_id: String,
        /// Pairing trust level assigned by this host. Absent on older hosts (absent-only).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::phone::read_opt_trust_level",
            serialize_with = "crate::phone::write_opt_trust_level"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::PhoneTrustLevel")]
        trust_level: Option<crate::PhoneTrustLevel>,
        /// Host-authoritative GOAT 1 scopes granted to this paired device session.
        /// Absent on older hosts (client falls back to legacy scopes); an explicit empty list
        /// grants zero scopes (fail-closed).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::phone::read_opt_scopes",
            serialize_with = "crate::phone::write_opt_scopes"
        )]
        #[ts(optional)]
        #[schemars(schema_with = "crate::phone::scopes_schema")]
        scopes: Option<Vec<String>>,
    },
    /// Drop everything held for this thread; replay from the latest checkpoint follows.
    ThreadReset {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        reason: ResetReason,
        epoch: Epoch,
    },
    /// One finished log line.
    ThreadEvent {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        line: Box<LogLine>,
    },
    /// A batch of finished log lines sent during replay when the subscriber set `acceptBatches: true`.
    ThreadEventBatch {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        lines: Vec<LogLine>,
    },
    /// Live, non-stored usage; updated_at is host receipt time (v1 contextWindow.ts:46-90).
    ThreadUsage {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        usage: crate::ThreadTokenUsageSnapshot,
        updated_at: String,
    },
    /// Replay done; live events follow.
    ThreadCaughtUp {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        cursor: ThreadCursor,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "InheritedHistory")]
        inherited_history: Option<InheritedHistory>,
        /// Snapshot/resync replaces native history in full, exactly as of `cursor` (never newer, so
        /// a resumed and a fresh subscription see the same list for the same cursor); live updates
        /// use the existing item and run frames.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            with = "crate::log::native_agent_fields::list"
        )]
        #[ts(optional, as = "Option<Vec<crate::NativeAgentSummary>>")]
        #[schemars(with = "Vec<crate::NativeAgentSummary>", length(max = 256))]
        native_agents: Vec<crate::NativeAgentSummary>,
        #[serde(
            default,
            skip_serializing_if = "crate::log::native_agent_fields::is_zero"
        )]
        #[ts(optional, as = "Option<u32>")]
        native_agents_truncated: u32,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::log::native_agent_fields::seq_opt"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64")]
        native_agents_from: Option<u64>,
        /// Which rule chose where this host's fresh replay starts. A client keeping a thread's
        /// lines across restarts stores the value with them and, when a later `thread_caught_up`
        /// for a subscription it resumed from a cursor carries another value, drops those lines
        /// and subscribes again without a cursor: lines kept under an older rule may miss what
        /// the current one sends (G28: 1 = a fresh replay opens with the latest turns, not only
        /// the last run-end checkpoint). Absent = 0, the rule before this field. Absent-only.
        #[serde(
            default,
            skip_serializing_if = "crate::log::native_agent_fields::is_zero"
        )]
        #[ts(optional, as = "Option<u32>")]
        replay_rule: u32,
        /// Thread card as of `cursor`, sent when a compact fresh replay truncated before the
        /// newest checkpoint or `thread.created` line so the client keeps full thread metadata
        /// without scanning older history. Absent-only.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::ThreadCard")]
        card: Option<Box<crate::ThreadCard>>,
        /// Thread fold as of `cursor`, paired with `card` when a compact fresh replay truncated
        /// before a checkpoint or `thread.created`, carrying active run state and open requests
        /// opened before the compact tail window. Absent-only.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::Fold")]
        fold: Option<Box<crate::Fold>>,
    },
    /// Live desktop tab ownership, never logged.
    BrowserTabOwner {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        tab_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(type = "number")]
        #[schemars(with = "u64")]
        generation: u64,
        owner: BrowserTabOwner,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(type = "number")]
        #[schemars(with = "u64")]
        sequence: u64,
        /// Redacted navigation metadata, present only for an agent-owned tab.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present_owner_metadata"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        #[schemars(length(max = 4096))]
        title: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present_owner_metadata"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        #[schemars(length(max = 4096))]
        url: Option<String>,
        /// True on a closing transition; the tab is absent from later replays.
        #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
        #[ts(as = "Option<bool>", optional)]
        closed: bool,
    },
    /// Marks the end of the complete owner replay for this subscription.
    BrowserTabOwnersCaughtUp {
        sub_id: String,
        thread_id: ThreadId,
        /// Identifies this host's owner sequence lifetime; missing on older hosts.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        owner_epoch: Option<String>,
    },
    /// Ephemeral cursor state, never written to goat.jsonl or the card: latest only per
    /// (threadId, snapshot.identity.targetId). Delivered to connections subscribed with
    /// `subscribe_thread`; after `thread_caught_up` the host sends each live target's current
    /// snapshot so reconnects redraw, without a new subscription command. The host coalesces
    /// each target to at most one frame per animation tick (about 30/s). When a run or target
    /// ends it sends a final `hidden` snapshot so stale cursors do not linger on reconnect.
    /// Surfaces own ordering by identity generation and sequence.
    AgentCursor {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        snapshot: crate::AgentCursorSnapshot,
    },
    /// A tool item that started and is still running (v1 turn item with status `running`), so its
    /// row can show live output (`text_append` with `streamKind` `command_output`). Not stored.
    /// Contract for the forwarding host (not sent yet; P3-R builds the forwarding, owner decision):
    /// send it when a tool item starts, resend it for every still-running item on subscribe and
    /// resync, like streaming text; `item.completed` with the same item id supersedes it (the UI
    /// drops the live item).
    ItemStarted {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        item: crate::TurnItem,
    },
    /// Append-only streaming text for an unfinished item. Not stored. `offset` counts UTF-16
    /// code units (JavaScript `string.length`) into the item's whole stream; one append never
    /// splits a UTF-16 surrogate pair.
    ///
    /// `replace: true` (absent otherwise, never `false` or null): drop your copy of this item and
    /// keep `text` as the stream from `offset` on; the units before `offset` were dropped by the
    /// host. The host sends one on subscribe and on a resync (the first append for each streaming
    /// item, after a reconnect or a resumed overflow too), for a `resync_item`, and when a
    /// subscriber fell too far behind on a `command_output` item. Only `command_output` streams
    /// get a non-zero `offset` on a replace append (the host keeps their last
    /// [crate::limits::COMMAND_OUTPUT_TAIL_UTF16] units; offset > 0 means earlier output is not
    /// shown); every other kind replays from 0. The tail size, the live-command count and the
    /// far-behind threshold are host limits in limits.rs, not wire rules.
    ///
    /// An ordinary append continues the stream: at `offset` == your base + length append it, below
    /// that skip the units you already hold, above it resync (`resync_item`).
    ///
    /// Versions: a client that ignores `replace` reads a replace append with offset > 0 as a gap,
    /// resyncs, gets the same replace back and loops. So a host sends a replace with offset > 0
    /// only to a client that understands it: the UI built with that host, or a mesh peer that
    /// announced support (MeshHello capability). For any other client it re-bases that item: it
    /// sends the kept tail at offset 0 and subtracts the dropped prefix from that item's later
    /// offsets, so an older client sees the tail as the whole stream and never resyncs in a loop.
    TextAppend {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        thread_id: ThreadId,
        item_id: ItemId,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64")]
        offset: u64,
        /// Omitted for assistant_text, which is the default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        stream_kind: Option<ContentStreamKind>,
        text: String,
        /// See above: present only as `true`.
        #[serde(
            default,
            skip_serializing_if = "crate::serde_util::is_false",
            deserialize_with = "crate::serde_util::true_when_present"
        )]
        #[ts(type = "true", optional)]
        #[schemars(schema_with = "crate::serde_util::true_schema")]
        replace: bool,
    },
    /// Answer to [ClientFrame::ReadPage], oldest line first.
    Page {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        req_id: String,
        thread_id: ThreadId,
        lines: Vec<LogLine>,
        has_more: bool,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "InheritedHistory")]
        inherited_history: Option<InheritedHistory>,
    },
    /// Answer to [ClientFrame::VcsCommits].
    VcsCommits {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        req_id: String,
        thread_id: ThreadId,
        list: crate::vcs::LocalGitCommitList,
    },
    /// Answer to [ClientFrame::VcsDiff] (lane P3-D).
    VcsDiff {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        req_id: String,
        thread_id: ThreadId,
        diff: crate::vcs::DiffList,
    },
    /// Answer to [ClientFrame::VcsPatch] (lane P3-D).
    VcsPatch {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        req_id: String,
        thread_id: ThreadId,
        patch: crate::vcs::DiffPatch,
    },
    /// Answer to [ClientFrame::VcsDiffFileContents].
    VcsDiffFileContents {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        req_id: String,
        thread_id: ThreadId,
        contents: crate::vcs::DiffFileContents,
    },
    /// Live phase and hook progress emitted while [ClientFrame::GitRunAction] is executing.
    GitActionProgress {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        req_id: String,
        cwd: String,
        action: crate::GitStackedAction,
        event: crate::GitActionProgressEvent,
    },
    /// A refusal or failure tied to a subscription (`subId`) or a request (`reqId`). Codes include
    /// `payload_too_large` (C5-28): the frame for that subscription would have been over
    /// [crate::limits::HOST_FRAME_MAX_BYTES], so it was not sent; the subscription stays open.
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        sub_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        req_id: Option<String>,
        code: String,
        message: String,
    },
    /// Sent every [crate::limits::PING_INTERVAL_SECS] seconds.
    Ping { at: String },
    /// The one reply to every command frame: `ok` with `value`, or not `ok` with `error`.
    CommandResult {
        req_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        value: Option<CommandValue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        error: Option<CommandError>,
    },
    /// A bot was created or changed (on the `subscribe_cards` stream).
    BotChanged {
        sub_id: String,
        bot: Box<BotProfile>,
    },
    /// A proposed bot changed state (on the `subscribe_cards` stream).
    BotProposalChanged {
        sub_id: String,
        proposal: Box<crate::BotProposal>,
    },
    /// A bot was removed (on the `subscribe_cards` stream).
    BotRemoved { sub_id: String, bot_id: BotId },
    /// A bot's work rows changed (on the `subscribe_cards` stream; host work ledger).
    BotWorkChanged {
        sub_id: String,
        bot_id: BotId,
        rows: Vec<crate::bot::BotWorkRow>,
    },
    /// Terminal output. `cursor.position` is the buffer position after this frame; frames of one
    /// subscription are contiguous unless `gap` (older output was dropped, or the client fell behind)
    /// or `reset` (a new attach: clear the view first). `data` never splits a UTF-8 character; bytes
    /// that are not UTF-8 arrive as U+FFFD, so `data`'s length is not a byte count.
    TerminalOutput {
        sub_id: String,
        terminal_id: String,
        cursor: crate::terminal::TerminalCursor,
        data: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        gap: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reset: Option<bool>,
    },
    /// The terminal's attach ended; its output stays readable. Sent once per attach. After `signaled`
    /// the subscription stays open and continues with the new shell (`terminal_output` with `reset`);
    /// if the core gives up instead, a second `terminal_exited` carries the final reason.
    TerminalExited {
        sub_id: String,
        terminal_id: String,
        reason: crate::terminal::TerminalExitReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        signal: Option<i32>,
    },
    /// The terminal's grid (only on a `subscribe_terminal` with `resizeNotifications`): sent once
    /// for each attach the subscription follows (and again after it fell behind), then whenever
    /// the grid changes, whoever changed it, the subscription's own client included. A viewer draws
    /// at most this grid; it does not send a resize back because of it.
    TerminalResized {
        sub_id: String,
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
    /// `subscribe_workspace`: these folders are now watched (v1 `fileWatchResync` ready signal).
    /// A folder listed before this frame may have changed in between, so the client reads each
    /// one again. `failed` names folders that could not be watched (gone, or not a folder).
    WorkspaceWatching {
        sub_id: String,
        directories: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        failed: Option<Vec<String>>,
    },
    /// Watched folders whose listing may have changed (an entry added, removed or renamed, or a
    /// `.gitignore` beside them edited), coalesced. `overflow`: the OS dropped events, so every
    /// watched folder should be read again.
    WorkspaceChanged {
        sub_id: String,
        directories: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        overflow: Option<bool>,
    },
    /// Ask the attached desktop relay to act on a thread's tabs (P3-S; see
    /// [crate::screen_relay]). Sent only to the connection that attached with the relay
    /// credential. Live only: never logged, never in replay or resync. threadKey comes from the
    /// screen cell's run, never from cell input. budgetMs is the time the cell had left when the
    /// host wrote the frame and deadlineAtMs that moment in Unix ms of the host's wall clock. The
    /// desktop's deadline runs on its own monotonic clock from the frame's arrival: arrival plus
    /// the smaller of budgetMs and the wall-clock time left to deadlineAtMs, so deadlineAtMs can
    /// only shorten it and a later wall-clock step changes nothing; a wall clock that disagrees by
    /// more than the budget (more time left than budgetMs) fails closed. Past the deadline the
    /// desktop refuses (expired, nothing sent), checked before dispatch and again right before the
    /// browser or renderer acts, so nothing lands after the cell gave up.
    ScreenTabRequest {
        id: crate::screen_relay::ScreenRelayRequestId,
        thread_key: crate::screen_relay::ScreenRelayThreadKey,
        budget_ms: u32,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        deadline_at_ms: u64,
        request: crate::screen_relay::ScreenTabRequest,
    },
    /// The cell that sent the [HostFrame::ScreenTabRequest] with this id stopped waiting for it
    /// (Stop, private mode, the cell ended), so its action must not start now. Live only, never
    /// logged or replayed; sent only to the attachment the request was written to, at most once
    /// per id, and only after the request frame. The desktop checks it synchronously right before
    /// each step that could act on the page and refuses the rest (nothing sent). A step already
    /// dispatched stays as it is: the host reports that request as unknown_outcome, never as
    /// not sent. An id the desktop no longer knows is ignored; no reply.
    #[serde(deserialize_with = "closed_screen_tab_cancel")]
    #[schemars(extend("additionalProperties" = false))]
    ScreenTabCancel {
        id: crate::screen_relay::ScreenRelayRequestId,
    },
    /// Ask the attached desktop relay, never a UI subscription, to show one macOS guide.
    /// Live only, never logged or replayed. Sent only when the current attachment listed
    /// "permission_guide"; without a desktop or capability the host sends no frame and the
    /// agent call answers computer_use_permission_missing, nothing sent, with its existing next
    /// step. The needs-you card names both switches and advises removing and re-adding a stale grant.
    /// The host requests accessibility first, then screen_recording after its own recheck sees
    /// accessibility granted. The host calls the helper's permissions method with prompt=true
    /// before or together with the guide; the helper raises the macOS prompt. The desktop only
    /// shows the guide. A new guide replaces
    /// the open one, and the replaced id counts as closed.
    ///
    /// target names the helper app, never a renderer-supplied path. In Dev it is in
    /// <desktop's running bundle>/Contents/Helpers/<helper name>.app. The desktop checks its
    /// resolved real path lies inside its own running bundle without symlink escape and ends in
    /// .app. Later, when the desktop knows it, the fixed Developer ID install path
    /// <desktop state dir>/computer-use-helper/<helper name>.app is also accepted; nothing sends
    /// that path yet. Anything else is refused not_authorized.
    /// budgetMs and deadlineAtMs follow ScreenTabRequest: arrival plus the smaller of budgetMs
    /// and wall-clock time left, measured thereafter on the desktop's monotonic clock. A clock
    /// disagreement beyond the budget fails closed; check again immediately before acting.
    #[serde(deserialize_with = "closed_show_permission_guide")]
    #[schemars(extend("additionalProperties" = false))]
    ShowPermissionGuide {
        id: crate::screen_relay::ScreenRelayRequestId,
        budget_ms: u32,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        deadline_at_ms: u64,
        permission: crate::screen_relay::PermissionGuidePermission,
        target: crate::screen_relay::PermissionGuideTarget,
    },
    /// Live only. The host sends this when check_permissions sees the grant or the needs-you
    /// request ends (declined, expired, answered). The desktop closes only if id is still open;
    /// idempotent, no reply. The desktop cannot read the helper's grant, so the host closes it. Sent only
    /// to the current attachment with "permission_guide".
    #[serde(deserialize_with = "closed_close_permission_guide")]
    #[schemars(extend("additionalProperties" = false))]
    ClosePermissionGuide {
        id: crate::screen_relay::ScreenRelayRequestId,
    },
    /// Pull request snapshot emitted to `subscribe_pull_request` subscribers (P3-G): initial read,
    /// immediate refresh after push/PR creation, and periodic check/detail polling while open.
    PullRequestChanged {
        sub_id: String,
        detail: Box<crate::PullRequestDetail>,
    },
    /// Live Git status snapshot emitted to `subscribe_vcs_status` subscribers on initial read,
    /// local `.git/` / worktree changes, and ref-moving upstream refreshes. `revision` is a
    /// monotonic per-repo counter incremented on every real local FS / `.git/` change (including
    /// same-line-count edits) and on ref-moving upstream refreshes.
    VcsStatusChanged {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        cwd: String,
        /// Monotonic revision counter (at most [crate::limits::MAX_SAFE_WIRE_INTEGER]).
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        revision: u64,
        /// What triggered this frame (`snapshot`, `local`, or `remote`). Absent-only for forward
        /// compatibility.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::VcsStatusUpdateKind")]
        update_kind: Option<crate::VcsStatusUpdateKind>,
        status: Box<crate::GitStatusResult>,
    },
    /// Live current-branch snapshot emitted to `subscribe_vcs_branch` subscribers on initial read
    /// and whenever HEAD switches branches, detaches, or enters/leaves a Git repository.
    VcsBranchChanged {
        /// Forwarded origin; absent for this host.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::MachineRef")]
        machine: Option<crate::MachineRef>,
        sub_id: String,
        cwd: String,
        #[serde(deserialize_with = "crate::serde_util::required_nullable")]
        #[schemars(with = "crate::serde_util::Nullable<String>")]
        ref_name: Option<String>,
        is_repo: bool,
    },
    /// Monotonic pull request refresh epoch emitted to `subscribe_pull_request_refreshes`
    /// subscribers when PR links, watches, or forge caches invalidate.
    PullRequestRefreshes {
        sub_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        epoch: u64,
    },
    /// Live host-wide computer-use control state pushed on WebSocket connect and whenever
    /// emergency stop or explicit resume changes state.
    ComputerUseState {
        emergency_stopped: bool,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::computer_use_permissions::read_control_reason_opt"
        )]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 512),
            regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
        )]
        reason: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_opt"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        stopped_at: Option<u64>,
    },
    /// Live client appearance settings (`<dataDir>/settings/client.json`) pushed to connected
    /// local UI WebSocket clients whenever `AppearanceStore` mutates (for example via
    /// `appearance.theme_set` or `machine.color_set`).
    AppearanceUpdated {
        appearance: Box<crate::ClientAppearanceSettings>,
    },
    /// This machine's custom keyboard shortcuts (`<dataDir>/keybindings.json`, in file order), pushed to
    /// every connected local UI WebSocket client after each saved change (`keybindings_save` from any
    /// window), so every open window recompiles its shortcuts. Not sent at connect: read with
    /// `keybindings_get`.
    KeybindingsUpdated { rules: Vec<crate::KeybindingEntry> },
    /// Live desktop computer-use or browser preview frame or unavailability reason for a
    /// `subscribe_preview_frames` subscription (port of v1 `PreviewSessionFrameEvent` @ `916b5ccc1b2`).
    PreviewFrame {
        sub_id: String,
        thread_id: ThreadId,
        event: crate::PreviewFrameEvent,
    },
    /// Unsolicited notification when a viewer's active live-view control lease changes or is
    /// revoked externally (e.g. tab closed, desktop takeover, or disconnect cleanup).
    LiveViewControlChanged {
        control: crate::LiveViewControlState,
    },
}

fn cleanup_patch_present<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::storage_cleanup::StorageCleanupSettingsPatch>, D::Error> {
    crate::storage_cleanup::StorageCleanupSettingsPatch::deserialize(d)
        .map(Some)
        .map_err(|_| serde::de::Error::custom("invalid client frame"))
}
fn cleanup_patch_nullable<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<crate::storage_cleanup::WorktreeCleanupPatch>>, D::Error> {
    Option::<crate::storage_cleanup::WorktreeCleanupPatch>::deserialize(d)
        .map(Some)
        .map_err(|_| serde::de::Error::custom("invalid client frame"))
}

pub(crate) fn client_frame_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let id =
        String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if id.is_empty() || id.encode_utf16().count() > crate::limits::CLIENT_FRAME_ID_MAX_UTF16 {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok(id)
}

fn provider_cwd<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value =
        String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    let trimmed = value.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    if trimmed.is_empty() || trimmed.encode_utf16().count() > 4096 {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok(Some(trimmed.to_owned()))
}

pub(crate) fn present_client_frame_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    client_frame_id(d).map(Some)
}

fn optional_client_run_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<RunId>, D::Error> {
    client_frame_id(d).map(|id| Some(RunId(id)))
}

fn merge_thread_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ThreadId, D::Error> {
    client_frame_id(d).map(ThreadId)
}

fn fork_parent<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ThreadId>, D::Error> {
    merge_thread_id(d).map(Some)
}

fn merge_run_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<RunId>, D::Error> {
    client_frame_id(d).map(|id| Some(RunId(id)))
}

fn fork_title<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let title = String::deserialize(d)?;
    if title.chars().count() > crate::limits::CARD_TITLE_MAX_CHARS {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((!title.trim().is_empty()).then_some(title))
}

// Variant-level deserializers keep the public enum shape and leave older frames open.
// Map every parse failure to the same message so rejected input cannot leak into errors.
macro_rules! closed_frame {
    ($fn_name:ident, $output:ty, { $($(#[$attr:meta])* $field:ident: $ty:ty),+ $(,)? }, $result:expr) => {
        fn $fn_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$output, D::Error> {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Raw { $($(#[$attr])* $field: $ty),+ }
            let raw = Raw::deserialize(d)
                .map_err(|_| serde::de::Error::custom("invalid client frame"))?;
            Ok($result(raw))
        }
    };
}

// Commands have a closed nested machine reference even though wire records are open.
#[derive(JsonSchema)]
#[allow(dead_code)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClosedMachineRef {
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    node_id: String,
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029][^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
        )
    )]
    name: String,
}
fn closed_machine_ref<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<crate::MachineRef, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        node_id: String,
        name: String,
    }
    let raw = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    serde_json::from_value(serde_json::json!({"nodeId":raw.node_id,"name":raw.name}))
        .map_err(|_| serde::de::Error::custom("invalid client frame"))
}
pub(crate) fn closed_optional_machine_ref<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::MachineRef>, D::Error> {
    closed_machine_ref(d).map(Some)
}
closed_frame!(closed_locate_thread, (String, String, ThreadId), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id));
closed_frame!(closed_open_machine, (String, String, crate::MachineRef), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, #[serde(deserialize_with = "closed_machine_ref")] machine: crate::MachineRef
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_refresh_providers, (String, String, Option<ProviderInstanceId>, Option<String>, Option<bool>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default)] instance_id: Option<ProviderInstanceId>,
    #[serde(default, deserialize_with = "provider_cwd")] cwd: Option<String>,
    #[serde(default)] refresh_models: Option<bool>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.instance_id, r.cwd, r.refresh_models, r.machine));
closed_frame!(closed_set_machine_interest, (String, String, crate::MachineRef, MachineInterest), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, #[serde(deserialize_with = "closed_machine_ref")] machine: crate::MachineRef, level: MachineInterest
}, |r: Raw| (r.req_id, r.client_request_id, r.machine, r.level));
closed_frame!(closed_retry_machine, (String, String, crate::MachineRef), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, #[serde(deserialize_with = "closed_machine_ref")] machine: crate::MachineRef
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_set_machine_enabled, (String, String, crate::MachineRef, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, #[serde(deserialize_with = "closed_machine_ref")] machine: crate::MachineRef, enabled: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.machine, r.enabled));
closed_frame!(closed_subscribe_fleet, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_subscribe_fleet_summary, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_subscribe_fleet_usage, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
fn screen_relay_version_out<S: serde::Serializer>(version: &u8, s: S) -> Result<S::Ok, S::Error> {
    if *version != crate::screen_relay::SCREEN_RELAY_VERSION {
        return Err(serde::ser::Error::custom("invalid client frame"));
    }
    s.serialize_u8(*version)
}
closed_frame!(closed_desktop_screen_attach, (String, u8, crate::screen_relay::ScreenRelayEpoch, crate::screen_relay::ScreenRelayCredential, Option<crate::screen_relay::ScreenRelayMachine>, Option<crate::screen_relay::ScreenRelayCapabilities>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, version: u8, epoch: crate::screen_relay::ScreenRelayEpoch, relay_credential: crate::screen_relay::ScreenRelayCredential, #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] machine: Option<crate::screen_relay::ScreenRelayMachine>, #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] capabilities: Option<crate::screen_relay::ScreenRelayCapabilities>
}, |r: Raw| (r.req_id, r.version, r.epoch, r.relay_credential, r.machine, r.capabilities));
closed_frame!(closed_screen_tab_reply, (crate::screen_relay::ScreenRelayRequestId, crate::screen_relay::ScreenTabOutcome), {
    id: crate::screen_relay::ScreenRelayRequestId, outcome: crate::screen_relay::ScreenTabOutcome
}, |r: Raw| (r.id, r.outcome));
closed_frame!(closed_permission_guide_reply, (crate::screen_relay::ScreenRelayRequestId, crate::screen_relay::PermissionGuideOutcome), {
    id: crate::screen_relay::ScreenRelayRequestId, outcome: crate::screen_relay::PermissionGuideOutcome
}, |r: Raw| (r.id, r.outcome));
closed_frame!(closed_show_permission_guide, (crate::screen_relay::ScreenRelayRequestId, u32, u64, crate::screen_relay::PermissionGuidePermission, crate::screen_relay::PermissionGuideTarget), {
    id: crate::screen_relay::ScreenRelayRequestId, budget_ms: u32, #[serde(with = "crate::serde_util::safe_u64")] deadline_at_ms: u64, permission: crate::screen_relay::PermissionGuidePermission, target: crate::screen_relay::PermissionGuideTarget
}, |r: Raw| (r.id, r.budget_ms, r.deadline_at_ms, r.permission, r.target));
closed_frame!(closed_close_permission_guide, crate::screen_relay::ScreenRelayRequestId, {
    id: crate::screen_relay::ScreenRelayRequestId
}, |r: Raw| r.id);
closed_frame!(closed_screen_tab_cancel, crate::screen_relay::ScreenRelayRequestId, {
    id: crate::screen_relay::ScreenRelayRequestId
}, |r: Raw| r.id);
fn present_owner_metadata<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if value.chars().count() > 4096 {
        return Err(serde::de::Error::custom("invalid browser owner metadata"));
    }
    Ok(Some(value))
}
#[allow(clippy::type_complexity)]
fn closed_screen_tab_event<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        crate::screen_relay::ScreenRelayThreadKey,
        crate::screen_relay::ScreenTabRef,
        crate::screen_relay::ScreenTabEventKind,
        Option<crate::screen_relay::ScreenTabController>,
        Option<String>,
        Option<String>,
        Option<crate::screen_relay::ScreenTabReset>,
        Option<crate::screen_relay::ScreenTabNavPhase>,
        Option<bool>,
        Option<bool>,
        Option<u64>,
    ),
    D::Error,
> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        thread_key: crate::screen_relay::ScreenRelayThreadKey,
        tab_ref: crate::screen_relay::ScreenTabRef,
        kind: crate::screen_relay::ScreenTabEventKind,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        controller: Option<crate::screen_relay::ScreenTabController>,
        #[serde(default, deserialize_with = "present_owner_metadata")]
        title: Option<String>,
        #[serde(default, deserialize_with = "present_owner_metadata")]
        url: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        reset: Option<crate::screen_relay::ScreenTabReset>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        nav_phase: Option<crate::screen_relay::ScreenTabNavPhase>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        can_go_back: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        can_go_forward: Option<bool>,
        #[serde(default, deserialize_with = "crate::screen_relay::present_safe_u64")]
        surface_generation: Option<u64>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.thread_key,
        r.tab_ref,
        r.kind,
        r.controller,
        r.title,
        r.url,
        r.reset,
        r.nav_phase,
        r.can_go_back,
        r.can_go_forward,
        r.surface_generation,
    ))
}
closed_frame!(closed_phones, (String, Vec<crate::PhoneRow>), {
    sub_id: String, #[serde(deserialize_with = "crate::phone::read_phones")] phones: Vec<crate::PhoneRow>
}, |r: Raw| (r.sub_id, r.phones));
closed_frame!(closed_phone_pairing, (String, String, String, String, String, String, String), {
    sub_id: String,
    #[serde(deserialize_with = "crate::phone::read_phone_id")] pairing_id: String,
    #[serde(deserialize_with = "crate::phone::read_invite_id")] invite_id: String,
    #[serde(deserialize_with = "crate::phone::read_code")] code: String,
    #[serde(deserialize_with = "crate::phone::read_name")] name: String,
    #[serde(deserialize_with = "crate::phone::read_platform")] platform: String,
    #[serde(deserialize_with = "crate::phone::read_time")] expires_at: String
}, |r: Raw| (r.sub_id, r.pairing_id, r.invite_id, r.code, r.name, r.platform, r.expires_at));
closed_frame!(closed_phone_pairing_ended, (String, String, crate::PhonePairingOutcome), {
    sub_id: String,
    #[serde(deserialize_with = "crate::phone::read_phone_id")] pairing_id: String,
    outcome: crate::PhonePairingOutcome
}, |r: Raw| (r.sub_id, r.pairing_id, r.outcome));
closed_frame!(closed_subscribe_artifacts, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_artifact_updated, (String, crate::ArtifactRecord, bool), { sub_id: String, artifact: crate::ArtifactRecord, #[serde(default)] deleted: bool }, |r: Raw| (r.sub_id, r.artifact, r.deleted));
closed_frame!(closed_subscribe_storage_cleanup, (String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] sub_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.sub_id, r.machine));
closed_frame!(closed_storage_cleanup_report, (String, Option<crate::storage_cleanup::StorageCleanupReport>), { sub_id: String, #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] report: Option<crate::storage_cleanup::StorageCleanupReport> }, |r: Raw| (r.sub_id, r.report));
closed_frame!(closed_storage_cleanup_run, (String, crate::storage_cleanup::StorageCleanupRun), { sub_id: String, run: crate::storage_cleanup::StorageCleanupRun }, |r: Raw| (r.sub_id, r.run));
closed_frame!(closed_run_storage_cleanup, (String, String, bool, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default)] background: bool,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.background, r.machine));
closed_frame!(closed_respond_worktree_cleanup_preview, (String, String, crate::storage_cleanup::CleanupPreviewId, crate::storage_cleanup::CleanupPreviewResponse, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    preview_id: crate::storage_cleanup::CleanupPreviewId,
    response: crate::storage_cleanup::CleanupPreviewResponse,
    #[serde(default)] background: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.preview_id, r.response, r.background));
closed_frame!(closed_get_thread_workspace_status, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_list_worktrees, (String, String, Option<crate::ProjectText>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::worktree_inventory::path::optional")] repo: Option<crate::ProjectText>
}, |r: Raw| (r.req_id, r.client_request_id, r.repo));
closed_frame!(closed_list_scheduled_tasks, (String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.project_id));
type CreateScheduledTaskFields = (
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    crate::ScheduledTaskSchedule,
    Option<crate::ScheduledTaskNotificationPolicy>,
    Option<bool>,
    Option<String>,
    Option<bool>,
);
closed_frame!(
    closed_create_scheduled_task,
    CreateScheduledTaskFields,
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] project_id: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<String>,
        prompt: String,
        schedule: crate::ScheduledTaskSchedule,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] notification_policy: Option<crate::ScheduledTaskNotificationPolicy>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] enabled: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] bound_thread_id: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] fresh_session: Option<bool>,
    },
    |r: Raw| (
        r.req_id,
        r.client_request_id,
        r.project_id,
        r.title,
        r.prompt,
        r.schedule,
        r.notification_policy,
        r.enabled,
        r.bound_thread_id,
        r.fresh_session,
    )
);
type UpdateScheduledTaskFields = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<crate::ScheduledTaskSchedule>,
    Option<crate::ScheduledTaskNotificationPolicy>,
    Option<bool>,
    Option<Option<String>>,
    Option<bool>,
);
closed_frame!(
    closed_update_scheduled_task,
    UpdateScheduledTaskFields,
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        scheduled_task_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] prompt: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] schedule: Option<crate::ScheduledTaskSchedule>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] notification_policy: Option<crate::ScheduledTaskNotificationPolicy>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] enabled: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] bound_thread_id: Option<Option<String>>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] fresh_session: Option<bool>,
    },
    |r: Raw| (
        r.req_id,
        r.client_request_id,
        r.scheduled_task_id,
        r.title,
        r.prompt,
        r.schedule,
        r.notification_policy,
        r.enabled,
        r.bound_thread_id,
        r.fresh_session,
    )
);
closed_frame!(closed_delete_scheduled_task, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id));
closed_frame!(closed_run_scheduled_task, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    scheduled_task_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.scheduled_task_id));

type SshHostPrepareFields = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u16>,
    Option<bool>,
);
closed_frame!(
    closed_ssh_host_prepare,
    SshHostPrepareFields,
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        host: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] archive: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] binary: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] sha256: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] base_url: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] version: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] data_dir: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] join_code: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] port: Option<u16>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] force_upgrade: Option<bool>,
    },
    |r: Raw| (
        r.req_id,
        r.client_request_id,
        r.host,
        r.archive,
        r.binary,
        r.sha256,
        r.base_url,
        r.version,
        r.data_dir,
        r.join_code,
        r.port,
        r.force_upgrade,
    )
);
closed_frame!(
    closed_fleet_update_check,
    (String, String, Option<bool>, Option<bool>, Option<Vec<String>>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] include_runtimes: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] force: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] hosts: Option<Vec<String>>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.include_runtimes, r.force, r.hosts)
);
closed_frame!(
    closed_fleet_update_apply,
    (String, String, Vec<String>, Vec<String>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default)] server_ids: Vec<String>,
        #[serde(default)] runtime_ids: Vec<String>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.server_ids, r.runtime_ids)
);
closed_frame!(
    closed_opencodex_sync,
    (String, String, Option<Vec<String>>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] hosts: Option<Vec<String>>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.hosts)
);
closed_frame!(closed_ssh_hosts_list, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(
    closed_ssh_connect,
    (String, String, String, Option<String>, Option<u16>, Option<String>),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
        #[serde(deserialize_with = "crate::ssh_connect::ssh_target")] target: String,
        #[serde(default, deserialize_with = "crate::ssh_connect::ssh_user_opt")] user: Option<String>,
        #[serde(default, deserialize_with = "crate::ssh_connect::ssh_port_opt")] port: Option<u16>,
        #[serde(default, deserialize_with = "crate::ssh_connect::ssh_trust_token_opt")] trust_token: Option<String>,
    },
    |r: Raw| (r.req_id, r.client_request_id, r.target, r.user, r.port, r.trust_token)
);
closed_frame!(closed_ssh_forget, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::ssh_connect::ssh_target")] alias: String,
}, |r: Raw| (r.req_id, r.client_request_id, r.alias));
closed_frame!(closed_code_join_start, (String, String, String, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::code_join::join_address")] address: String,
    #[serde(default, deserialize_with = "crate::code_join::join_name_opt")] name: Option<String>,
}, |r: Raw| (r.req_id, r.client_request_id, r.address, r.name));
closed_frame!(closed_code_join_finish, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::code_join::request_id")] join_id: String,
    confirm: bool,
}, |r: Raw| (r.req_id, r.client_request_id, r.join_id, r.confirm));
closed_frame!(closed_lan_lease, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "lan_lease_id")] lease_id: String,
    release: bool,
}, |r: Raw| (r.req_id, r.client_request_id, r.lease_id, r.release));

/// A lan_lease id: 1-64 ASCII letters, digits, '_' or '-'.
fn lan_lease_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid lease id"))
    }
}
closed_frame!(closed_code_join_answer, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::code_join::request_id")] id: String,
    accept: bool,
}, |r: Raw| (r.req_id, r.client_request_id, r.id, r.accept));
closed_frame!(closed_tailnet_peers_list, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_identity_read, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_identity_set, (String, String, Option<String>, Option<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] owner_name: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] machine_name: Option<String>,
}, |r: Raw| (r.req_id, r.client_request_id, r.owner_name, r.machine_name));
closed_frame!(
    closed_import_from_dev,
    (String, String),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    },
    |r: Raw| (r.req_id, r.client_request_id)
);
closed_frame!(
    closed_dismiss_dev_import_offer,
    (String, String),
    {
        #[serde(deserialize_with = "client_frame_id")] req_id: String,
        #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    },
    |r: Raw| (r.req_id, r.client_request_id)
);

#[allow(clippy::too_many_arguments)]
fn write_remove_worktree<S: serde::Serializer>(
    req_id: &String,
    client_request_id: &String,
    path: &Option<crate::ProjectText>,
    thread_id: &Option<ThreadId>,
    machine: &Option<crate::MachineRef>,
    force: &Option<bool>,
    delete_branch: &Option<bool>,
    delete_unsaved_branch: &Option<bool>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if path.is_some() == thread_id.is_some() || (machine.is_some() && thread_id.is_none()) {
        return Err(serde::ser::Error::custom("invalid client frame"));
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Raw<'a> {
        req_id: &'a String,
        client_request_id: &'a String,
        #[serde(
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::worktree_inventory::path::serialize_optional"
        )]
        path: &'a Option<crate::ProjectText>,
        #[serde(skip_serializing_if = "Option::is_none")]
        thread_id: &'a Option<ThreadId>,
        #[serde(skip_serializing_if = "Option::is_none")]
        machine: &'a Option<crate::MachineRef>,
        #[serde(skip_serializing_if = "Option::is_none")]
        force: &'a Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        delete_branch: &'a Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        delete_unsaved_branch: &'a Option<bool>,
    }
    Raw {
        req_id,
        client_request_id,
        path,
        thread_id,
        machine,
        force,
        delete_branch,
        delete_unsaved_branch,
    }
    .serialize(serializer)
}

#[allow(clippy::type_complexity)]
fn closed_remove_worktree<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        Option<crate::ProjectText>,
        Option<ThreadId>,
        Option<crate::MachineRef>,
        Option<bool>,
        Option<bool>,
        Option<bool>,
    ),
    D::Error,
> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        #[serde(
            default,
            deserialize_with = "crate::worktree_inventory::path::optional"
        )]
        path: Option<crate::ProjectText>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        force: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        delete_branch: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        delete_unsaved_branch: Option<bool>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if r.path.is_some() == r.thread_id.is_some() || (r.machine.is_some() && r.thread_id.is_none()) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.path,
        r.thread_id,
        r.machine,
        r.force,
        r.delete_branch,
        r.delete_unsaved_branch,
    ))
}
closed_frame!(closed_restore_thread_workspace, (String, String, ThreadId, Option<crate::MachineRef>, crate::storage_cleanup::WorkspaceRestoreMode), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    mode: crate::storage_cleanup::WorkspaceRestoreMode
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.mode));
closed_frame!(closed_revert_checkpoint, (String, String, ThreadId, Option<crate::MachineRef>, Option<u32>, bool, Option<bool>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] turn: Option<u32>,
    restore_files: bool,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] undo: Option<bool>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.turn, r.restore_files, r.undo));
closed_frame!(closed_subscribe_phones, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_create_phone_invite, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_list_computer_use_apps, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_list_desktop_apps, (String, String, Option<ThreadId>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id));
closed_frame!(closed_native_app_icon_url, (String, String, crate::desktop_apps::NativeAppIconRef), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    app: crate::desktop_apps::NativeAppIconRef
}, |r: Raw| (r.req_id, r.client_request_id, r.app));
closed_frame!(closed_revoke_computer_use_app, (String, String, ThreadId, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(deserialize_with = "crate::computer_use_permissions::read_app")] app: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.app, r.machine));
closed_frame!(closed_stop_computer_use, (String, String, Option<String>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::computer_use_permissions::read_control_reason_opt")] reason: Option<String>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.reason, r.machine));
closed_frame!(closed_resume_computer_use, (String, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_computer_use_permissions, (String, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.machine));
closed_frame!(closed_answer_phone_pairing, (String, String, String, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::phone::read_phone_id")] pairing_id: String, accept: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.pairing_id, r.accept));
closed_frame!(closed_cancel_phone_invite, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::phone::read_invite_id")] invite_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.invite_id));
closed_frame!(closed_remove_phones, (String, String, Vec<String>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::phone::read_phone_ids")] phone_ids: Vec<String>
}, |r: Raw| (r.req_id, r.client_request_id, r.phone_ids));
closed_frame!(closed_subscribe_host_status, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_subscribe_projects, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_subscribe_project_clones, String, { #[serde(deserialize_with = "client_frame_id")] sub_id: String }, |r: Raw| r.sub_id);
closed_frame!(closed_keybindings_get, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_client_settings_update, (String, String, crate::ClientPreferencesPatch), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    patch: crate::ClientPreferencesPatch
}, |r: Raw| (r.req_id, r.client_request_id, r.patch));
closed_frame!(closed_measure_storage, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_keybindings_save, (String, String, Vec<crate::KeybindingEntry>, Option<bool>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    rules: Vec<crate::KeybindingEntry>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] if_absent: Option<bool>
}, |r: Raw| (r.req_id, r.client_request_id, r.rules, r.if_absent));
closed_frame!(closed_cancel_project_clone, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] clone_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.clone_id));
closed_frame!(closed_clone_project, (String, String, crate::ProjectText, crate::ProjectText, Option<crate::ProjectText>, Option<crate::SourceControlCloneProtocol>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    remote_url: crate::ProjectText,
    destination_path: crate::ProjectText,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] title: Option<crate::ProjectText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] protocol: Option<crate::SourceControlCloneProtocol>
}, |r: Raw| (r.req_id, r.client_request_id, r.remote_url, r.destination_path, r.title, r.protocol));
closed_frame!(closed_fork_thread, (Option<crate::bot::BotSessionCapabilities>, String, String, ThreadId, Option<ThreadId>, Option<RunId>, Option<String>, Option<ForkWorktreeOptions>, Option<crate::MachineRef>), {
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] capabilities: Option<crate::bot::BotSessionCapabilities>,
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(default, deserialize_with = "fork_parent")] parent: Option<ThreadId>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] run_id: Option<RunId>,
    #[serde(default, deserialize_with = "fork_title")] title: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] worktree: Option<ForkWorktreeOptions>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.capabilities, r.req_id, r.client_request_id, r.thread_id, r.parent, r.run_id, r.title, r.worktree, r.machine));
closed_frame!(closed_merge_back, (String, String, ThreadId, ThreadId, Option<RunId>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "merge_thread_id")] thread_id: ThreadId,
    #[serde(deserialize_with = "merge_thread_id")] target_thread_id: ThreadId,
    #[serde(default, deserialize_with = "merge_run_id")] run_id: Option<RunId>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.target_thread_id, r.run_id, r.machine));
closed_frame!(closed_memory_turn_receipt, (String, String, ThreadId, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    thread_id: ThreadId,
    #[serde(deserialize_with = "client_frame_id")] turn_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.turn_id, r.machine));
closed_frame!(closed_open_project_folder, (String, String, crate::ProjectText, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, workspace_root: crate::ProjectText,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.workspace_root, r.machine));

/// A JSON object that refuses a repeated key, as a struct decoder does.
struct UniqueObject(serde_json::Map<String, serde_json::Value>);
impl<'de> Deserialize<'de> for UniqueObject {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = UniqueObject;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut access: A,
            ) -> Result<UniqueObject, A::Error> {
                let mut map = serde_json::Map::new();
                while let Some((key, value)) = access.next_entry::<String, serde_json::Value>()? {
                    if map.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("duplicate field"));
                    }
                }
                Ok(UniqueObject(map))
            }
        }
        d.deserialize_map(Visitor)
    }
}

/// A flat project command (C5-15): the frame's `reqId` and `clientRequestId` are taken out and the
/// rest decodes as the agent tool's input T, so the frame has exactly that input's rules. Every
/// failure is the fixed `invalid client frame`, which quotes nothing.
fn keyed_project_input<'de, D, T>(d: D) -> Result<(String, String, T), D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    keyed_project_input_on(d, false)
        .map(|(req_id, client_request_id, input, _)| (req_id, client_request_id, input))
}

/// [keyed_project_input] that also takes an optional closed `machine` out of the frame (lane RP).
fn keyed_project_input_on<'de, D, T>(
    d: D,
    allow_machine: bool,
) -> Result<(String, String, T, Option<crate::MachineRef>), D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    fn invalid<E: serde::de::Error>() -> E {
        E::custom("invalid client frame")
    }
    fn take_id<E: serde::de::Error>(
        map: &mut serde_json::Map<String, serde_json::Value>,
        key: &str,
    ) -> Result<String, E> {
        client_frame_id(map.remove(key).ok_or_else(invalid)?).map_err(|_| invalid())
    }
    let UniqueObject(mut map) = UniqueObject::deserialize(d).map_err(|_| invalid())?;
    let req_id = take_id(&mut map, "reqId")?;
    let client_request_id = take_id(&mut map, "clientRequestId")?;
    let machine = match allow_machine.then(|| map.remove("machine")).flatten() {
        Some(value) => Some(closed_machine_ref(value).map_err(|_| invalid())?),
        None => None,
    };
    let input = T::deserialize(serde_json::Value::Object(map)).map_err(|_| invalid())?;
    Ok((req_id, client_request_id, input, machine))
}

type CreateProjectFields = (
    String,
    String,
    crate::ProjectText,
    Option<crate::ProjectText>,
    Option<bool>,
    Option<ModelSelection>,
    Option<Vec<crate::ProjectScript>>,
    Option<crate::MachineRef>,
);
fn closed_create_project<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<CreateProjectFields, D::Error> {
    let (req_id, client_request_id, input, machine): (_, _, crate::ProjectCreateInput, _) =
        keyed_project_input_on(d, true)?;
    Ok((
        req_id,
        client_request_id,
        input.title,
        input.workspace_root,
        input.create_workspace_root_if_missing,
        input.default_model_selection,
        input.scripts,
        machine,
    ))
}

type UpdateProjectFields = (
    String,
    String,
    crate::ProjectId,
    Option<crate::ProjectText>,
    Option<crate::ProjectText>,
    Option<Option<ModelSelection>>,
    Option<bool>,
    Option<bool>,
    Option<Option<crate::KnownProjectIcon>>,
    Option<Option<crate::ProjectText>>,
    Option<Option<crate::card::ThreadEnvModeKnown>>,
    Option<Vec<crate::ProjectScript>>,
    Option<bool>,
    Option<bool>,
);
fn closed_update_project<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<UpdateProjectFields, D::Error> {
    let (req_id, client_request_id, input): (_, _, crate::ProjectUpdateInput) =
        keyed_project_input(d)?;
    Ok((
        req_id,
        client_request_id,
        input.project_id,
        input.title,
        input.workspace_root,
        input.default_model_selection,
        input.auto_pull,
        input.repository_actions_enabled,
        input.project_icon,
        input.favicon_path,
        input.default_thread_env_mode,
        input.scripts,
        input.pinned,
        input.archived,
    ))
}

fn closed_delete_project<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<(String, String, crate::ProjectId, Option<bool>), D::Error> {
    let (req_id, client_request_id, input): (_, _, crate::ProjectDeleteInput) =
        keyed_project_input(d)?;
    Ok((req_id, client_request_id, input.project_id, input.force))
}

closed_frame!(closed_retry_thread, (String, String, ThreadId, Option<crate::MachineRef>, Option<bool>, Option<RunId>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] skip_setup: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] expected_run_id: Option<RunId>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.skip_setup, r.expected_run_id));
fn lowercase_sha256<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let digest =
        String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok(digest)
}
closed_frame!(closed_approve_worktree_script, (String, String, ThreadId, RunId, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    expected_run_id: RunId, #[serde(deserialize_with = "lowercase_sha256")] expected_digest: String
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.expected_run_id, r.expected_digest));
closed_frame!(closed_forget_machine, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::machine::read_id")] node_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.node_id));
closed_frame!(closed_trust_machine, (String, String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "crate::machine::read_pen_node")] pen_node_id: String,
    #[serde(deserialize_with = "crate::machine::read_id")] device_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.pen_node_id, r.device_id));
closed_frame!(closed_delete_thread, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_list_delete_receipts, (String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String
}, |r: Raw| (r.req_id, r.client_request_id));
closed_frame!(closed_restore_deleted_thread, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] receipt_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.receipt_id));
closed_frame!(closed_purge_delete_receipt, (String, String, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(deserialize_with = "client_frame_id")] receipt_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.receipt_id));
closed_frame!(closed_archive_bot, (String, String, BotId), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, bot_id: BotId
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id));
closed_frame!(closed_restore_bot, (String, String, BotId), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, bot_id: BotId
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id));
closed_frame!(closed_delete_bot, (String, String, BotId), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, bot_id: BotId
}, |r: Raw| (r.req_id, r.client_request_id, r.bot_id));
closed_frame!(closed_stop_held_turn, (String, String, ThreadId, String, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(deserialize_with = "client_frame_id")] native_turn_id: String,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.native_turn_id, r.machine));
closed_frame!(closed_goal_control, (String, String, ThreadId, crate::GoalControlAction, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, action: crate::GoalControlAction,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.action, r.machine));
closed_frame!(closed_stop_agents, (String, String, ThreadId, Option<crate::MachineRef>, Vec<crate::StopAgentTarget>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(deserialize_with = "crate::stop_agents::targets")] targets: Vec<crate::StopAgentTarget>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.targets));
closed_frame!(closed_regenerate_thread_title, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_change_thread_workspace, (String, String, ThreadId, Option<crate::MachineRef>, crate::WorkspaceStrategy, Option<Option<crate::AbsoluteWorktreePath>>, Option<Option<crate::GitRefName>>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>, workspace_strategy: crate::WorkspaceStrategy,
    #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] expected_worktree_path: Option<Option<crate::AbsoluteWorktreePath>>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nullable")] expected_branch: Option<Option<crate::GitRefName>>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.workspace_strategy, r.expected_worktree_path, r.expected_branch));
closed_frame!(closed_handoff_worktree, (String, String, ThreadId, Option<crate::MachineRef>, crate::GitRefName, Option<crate::GitRefName>, Option<bool>, Option<bool>, Option<crate::ContinuationPrompt>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>, branch: crate::GitRefName,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] base_ref: Option<crate::GitRefName>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] start_from_origin: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] run_setup_script: Option<bool>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] continuation_prompt: Option<crate::ContinuationPrompt>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.branch, r.base_ref, r.start_from_origin, r.run_setup_script, r.continuation_prompt));
closed_frame!(closed_settle_thread, (String, String, ThreadId, Option<crate::MachineRef>, Option<RunId>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    expected_latest_run_id: Option<RunId>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.expected_latest_run_id));
closed_frame!(closed_unsettle_thread, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_handoff_take_over, (String, String, ThreadId, crate::ids::RequestId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, request_id: crate::ids::RequestId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.request_id, r.machine));
closed_frame!(closed_snooze_thread, (String, String, ThreadId, Option<crate::MachineRef>, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    #[serde(deserialize_with = "valid_snooze_timestamp")]
    snoozed_until: String
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.snoozed_until));
closed_frame!(closed_unsnooze_thread, (String, String, ThreadId, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine));
closed_frame!(closed_set_auto_settle, (String, String, ThreadId, Option<crate::MachineRef>, bool), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>, enabled: bool
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.enabled));
closed_frame!(closed_create_asset_url, (String, String, ThreadId, Option<crate::MachineRef>, String), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>,
    attachment_id: String
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.machine, r.attachment_id));
closed_frame!(closed_artifact_render_open, (String, String, crate::ArtifactId, Option<u32>, crate::ArtifactRenderShell, Option<crate::ArtifactRenderCapabilities>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    artifact_id: crate::ArtifactId,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] version: Option<u32>,
    shell: crate::ArtifactRenderShell,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] capabilities: Option<crate::ArtifactRenderCapabilities>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.artifact_id, r.version, r.shell, r.capabilities, r.machine));
closed_frame!(closed_create_attachment_upload_url, (String, String, Option<ThreadId>, crate::AttachmentUploadRequest), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>,
    attachment: crate::AttachmentUploadRequest
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.attachment));
closed_frame!(closed_mcp_app_request, (String, String, ThreadId, ItemId, crate::mcp_app::McpAppRequestBody), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String, #[serde(deserialize_with = "client_frame_id")] client_request_id: String, thread_id: ThreadId, item_id: ItemId,
    request: crate::mcp_app::McpAppRequestBody
}, |r: Raw| (r.req_id, r.client_request_id, r.thread_id, r.item_id, r.request));

type ListRefsFields = (
    String,
    String,
    crate::ProjectText,
    Option<crate::VcsListRefsQuery>,
    Option<u32>,
    Option<bool>,
    Option<crate::VcsRefKind>,
    Option<bool>,
    Option<u32>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
/// `list_refs` is closed like the frames above, and `limit` must be 1..=200 (v1 git.ts:153-155).
fn closed_list_refs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ListRefsFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        query: Option<crate::VcsListRefsQuery>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cursor: Option<u32>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_matching_remote_refs: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        ref_kind: Option<crate::VcsRefKind>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        limit: Option<u32>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    if r.limit
        .is_some_and(|limit| !(1..=crate::VCS_LIST_REFS_MAX_LIMIT).contains(&limit))
    {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.query,
        r.cursor,
        r.include_matching_remote_refs,
        r.ref_kind,
        r.refresh,
        r.limit,
        r.thread_id,
        r.machine,
    ))
}

fn trimmed_bounded(raw: String, min: usize, max: usize, allow_newlines: bool) -> Option<String> {
    let trimmed = raw.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    let units = trimmed.encode_utf16().count();
    if units < min || units > max {
        return None;
    }
    if trimmed.contains('\0') {
        return None;
    }
    if !allow_newlines && trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn valid_pr_ref(pr: &crate::PullRequestRef) -> bool {
    let valid_host = !pr.host.is_empty()
        && pr.host.trim() == pr.host
        && pr.host.len() <= 512
        && !pr.host.chars().any(char::is_control)
        && !pr.host.contains(['/', '@', '?', '#', '\\']);
    let valid_repo = pr.repository.len() <= 2048
        && !pr.repository.chars().any(char::is_control)
        && pr.repository.split('/').count() >= 2
        && pr
            .repository
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && part == part.trim());
    valid_host && valid_repo
}

#[allow(clippy::type_complexity)]
type VcsCommitsFields = (String, ThreadId, Option<RunId>, Option<crate::MachineRef>);

fn closed_vcs_commits<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<VcsCommitsFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        thread_id: ThreadId,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        run_id: Option<RunId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.req_id, r.thread_id, r.run_id, r.machine))
}

fn optional_commit_sha<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = crate::serde_util::present_nonnull::<D, String>(d)?;
    if value.as_ref().is_some_and(|s| {
        (s.len() != 40 && s.len() != 64) || !s.bytes().all(|b| b.is_ascii_hexdigit())
    }) {
        return Err(serde::de::Error::custom("invalid commit SHA"));
    }
    Ok(value)
}

type VcsDiffFileContentsFields = (
    String,
    ThreadId,
    String,
    String,
    String,
    String,
    crate::vcs::DiffFileChangeType,
    Option<crate::MachineRef>,
);
fn closed_vcs_diff_file_contents<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<VcsDiffFileContentsFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        thread_id: ThreadId,
        from: String,
        to: String,
        old_path: String,
        new_path: String,
        change_type: crate::vcs::DiffFileChangeType,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if r.from.is_empty()
        || r.from.len() > 128
        || r.to.is_empty()
        || r.to.len() > 128
        || r.old_path.is_empty()
        || r.old_path.len() > 4096
        || r.new_path.is_empty()
        || r.new_path.len() > 4096
        || r.old_path.contains('\0')
        || r.new_path.contains('\0')
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.thread_id,
        r.from,
        r.to,
        r.old_path,
        r.new_path,
        r.change_type,
        r.machine,
    ))
}

type GitStatusFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<crate::MachineRef>,
);
fn closed_git_status<'de, D: serde::Deserializer<'de>>(d: D) -> Result<GitStatusFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_pr: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_branch_changes: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh_upstream: Option<bool>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.include_pr,
        r.include_branch_changes,
        r.refresh_upstream,
        r.machine,
    ))
}

#[allow(clippy::type_complexity)]
fn closed_git_pull<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        Option<ThreadId>,
        Option<crate::GitCwdOnlyIntent>,
        Option<crate::MachineRef>,
    ),
    D::Error,
> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

#[allow(clippy::type_complexity)]
type GitRunActionFields = (
    String,
    String,
    crate::ProjectText,
    crate::GitStackedAction,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<Vec<String>>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
fn closed_git_run_action<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitRunActionFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        action: crate::GitStackedAction,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        commit_message: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        feature_branch: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        branch_name: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        file_paths: Option<Vec<String>>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_title: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_body: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_base_branch: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_draft: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let commit_message = match r.commit_message {
        Some(v) => Some(trimmed_bounded(v, 1, 10_000, true).ok_or_else(invalid)?),
        None => None,
    };
    let branch_name = match r.branch_name {
        Some(v) => Some(trimmed_bounded(v, 1, 256, false).ok_or_else(invalid)?),
        None => None,
    };
    let file_paths = match r.file_paths {
        Some(paths) => {
            if paths.is_empty()
                || paths.len() > 4096
                || paths.iter().any(|p| !valid_workspace_file_path(p))
            {
                return Err(invalid());
            }
            Some(paths)
        }
        None => None,
    };
    let pr_title = match r.pr_title {
        Some(v) => Some(trimmed_bounded(v, 1, 512, false).ok_or_else(invalid)?),
        None => None,
    };
    let pr_body = match r.pr_body {
        Some(v) => {
            if v.contains('\0') || v.encode_utf16().count() > 65_536 {
                return Err(invalid());
            }
            Some(v)
        }
        None => None,
    };
    let pr_base_branch = match r.pr_base_branch {
        Some(v) => Some(trimmed_bounded(v, 1, 256, false).ok_or_else(invalid)?),
        None => None,
    };
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.action,
        commit_message,
        r.feature_branch,
        branch_name,
        file_paths,
        pr_title,
        pr_body,
        pr_base_branch,
        r.pr_draft,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

#[allow(clippy::type_complexity)]
type GitCreateBranchFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<String>,
    Option<bool>,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
fn closed_git_create_branch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitCreateBranchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        branch: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        start_point: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        checkout: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let branch = trimmed_bounded(r.branch, 1, 256, false).ok_or_else(invalid)?;
    let start_point = match r.start_point {
        Some(v) => Some(trimmed_bounded(v, 1, 256, false).ok_or_else(invalid)?),
        None => None,
    };
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        branch,
        start_point,
        r.checkout,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

type GitPreparePullRequestThreadFields = (
    String,
    String,
    crate::ProjectText,
    crate::GitPullRequestReference,
    crate::GitPreparePullRequestThreadMode,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
fn closed_pr_checkout<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitPreparePullRequestThreadFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        reference: crate::GitPullRequestReference,
        mode: crate::GitPreparePullRequestThreadMode,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d)?;
    if let crate::GitPullRequestReference::Text(text) = &r.reference
        && (text.is_empty() || text.trim() != text || text.chars().any(char::is_control))
    {
        return Err(serde::de::Error::custom("invalid pull request reference"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.reference,
        r.mode,
        r.thread_id,
        r.machine,
    ))
}

type GitCheckoutBranchFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
fn closed_git_checkout_branch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitCheckoutBranchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        branch: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let branch = trimmed_bounded(r.branch, 1, 256, false).ok_or_else(invalid)?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        branch,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

type PublishRepositoryFields = (
    String,
    String,
    crate::ProjectText,
    String,
    String,
    String,
    crate::PublishVisibility,
    String,
    crate::PublishProtocol,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
fn closed_publish_repository<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<PublishRepositoryFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        provider: String,
        repository: String,
        expected_account: String,
        visibility: crate::PublishVisibility,
        remote_name: String,
        protocol: crate::PublishProtocol,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let provider = trimmed_bounded(r.provider, 1, 32, false).ok_or_else(invalid)?;
    let repository = trimmed_bounded(r.repository, 1, 256, false).ok_or_else(invalid)?;
    let expected_account =
        trimmed_bounded(r.expected_account, 1, 100, false).ok_or_else(invalid)?;
    let remote_name = trimmed_bounded(r.remote_name, 1, 256, false).ok_or_else(invalid)?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        provider,
        repository,
        expected_account,
        r.visibility,
        remote_name,
        r.protocol,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

type GitInitFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
fn closed_git_init<'de, D: serde::Deserializer<'de>>(d: D) -> Result<GitInitFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

type GitDeleteBranchFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<bool>,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
fn closed_git_delete_branch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitDeleteBranchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        branch: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        force: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let branch = trimmed_bounded(r.branch, 1, 256, false).ok_or_else(invalid)?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        branch,
        r.force,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

type ForgeProvidersFields = (
    String,
    String,
    Option<crate::ProjectText>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
fn closed_forge_providers<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ForgeProvidersFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd: Option<crate::ProjectText>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.req_id, r.client_request_id, r.cwd, r.thread_id, r.machine))
}

type ForgeGithubAppFields = (
    String,
    String,
    crate::ForgeGithubAppAction,
    Option<String>,
    Option<crate::MachineRef>,
);
/// `host` is required for every action except `status`, and is a bare host name (the host
/// validates it again against its allowlist).
fn closed_forge_github_app<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ForgeGithubAppFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        action: crate::ForgeGithubAppAction,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        host: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    let host_ok = match &r.host {
        Some(host) => {
            !host.is_empty()
                && host.len() <= 253
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
        }
        None => r.action == crate::ForgeGithubAppAction::Status,
    };
    if !host_ok {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((r.req_id, r.client_request_id, r.action, r.host, r.machine))
}

#[allow(clippy::type_complexity)]
type PullRequestListFields = (
    String,
    String,
    crate::ProjectText,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<String>,
    Option<Vec<String>>,
    crate::PullRequestListState,
    crate::PullRequestInvolvement,
    u8,
    Option<crate::PullRequestListCursor>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
    Option<bool>,
);
fn closed_pull_request_list<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<PullRequestListFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        host: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        repository: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        query: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        author: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        draft: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        review: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        checks: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        labels: Option<Vec<String>>,
        state: crate::PullRequestListState,
        involvement: crate::PullRequestInvolvement,
        limit: u8,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cursor: Option<crate::PullRequestListCursor>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh: Option<bool>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let host = r.host.as_deref().unwrap_or("github.com");
    let repository = r.repository.as_deref().unwrap_or("owner/name");
    let reference = crate::PullRequestRef {
        host: host.to_owned(),
        repository: repository.to_owned(),
        number: std::num::NonZeroU32::MIN,
    };
    if !valid_pr_ref(&reference)
        || repository.split('/').count() != 2
        || !(1..=50).contains(&r.limit)
        || r.author.as_ref().is_some_and(|a| {
            a.is_empty()
                || a.len() > 39
                || a.starts_with('-')
                || a.ends_with('-')
                || a.contains("--")
                || !a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || r.review.as_deref().is_some_and(|v| {
            !["approved", "changes-requested", "review-required", "none"].contains(&v)
        })
        || r.checks
            .as_deref()
            .is_some_and(|v| !["passing", "failing", "pending"].contains(&v))
        || r.labels.as_ref().is_some_and(|labels| {
            labels.is_empty()
                || labels.len() > 10
                || labels.iter().any(|v| {
                    v.is_empty()
                        || v.encode_utf16().count() > 100
                        || v.trim() != v
                        || v.chars().any(|c| {
                            c.is_control()
                                || c == '"'
                                || c == '\\'
                                || c == '\u{2028}'
                                || c == '\u{2029}'
                        })
                })
        })
        || r.query
            .as_ref()
            .is_some_and(|q| q.trim().encode_utf16().count() > 200)
        || r.cursor.as_ref().is_some_and(|cursor| {
            !crate::serde_util::is_rfc3339(&cursor.updated_before)
                || cursor.scope_hash.len() != 64
                || !cursor
                    .scope_hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || cursor
                    .seen_at
                    .as_ref()
                    .is_some_and(|seen| seen.len() > 128 || seen.contains(&0))
                || cursor
                    .resume_after
                    .as_ref()
                    .is_some_and(|s| s.is_empty() || s.len() > 4096)
        })
    {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.host,
        r.repository,
        r.query.map(|q| q.trim().to_owned()),
        r.author,
        r.draft,
        r.review,
        r.checks,
        r.labels,
        r.state,
        r.involvement,
        r.limit,
        r.cursor,
        r.thread_id,
        r.machine,
        r.refresh,
    ))
}

#[allow(clippy::type_complexity)]
type PullRequestGetFields = (
    String,
    String,
    crate::ProjectText,
    crate::PullRequestRef,
    Option<bool>,
    Option<bool>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
fn closed_pull_request_get<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<PullRequestGetFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: RawPrRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_detail: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        pr,
        r.include_detail,
        r.refresh,
        r.thread_id,
        r.machine,
    ))
}

type ThreadPullRequestFields = (
    String,
    String,
    ThreadId,
    Option<bool>,
    Option<crate::MachineRef>,
);
fn closed_thread_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ThreadPullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh: Option<bool>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.thread_id,
        r.refresh,
        r.machine,
    ))
}

/// Validate a client-supplied pull request URL against `pr`: requires `https://`, matching
/// authority host (stripping optional `:443`, no userinfo), path starting with
/// `/{pr.repository}/` (ASCII case-insensitive), and `/{pr.number}` as a complete path segment.
pub fn valid_pr_url(url: &str, pr: &crate::PullRequestRef) -> bool {
    if url.is_empty()
        || url.len() > 2048
        || url.trim() != url
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let Some(stripped) = url.strip_prefix("https://") else {
        return false;
    };
    let Some((authority, after_slash)) = stripped.split_once('/') else {
        return false;
    };
    if authority.is_empty() || authority.contains(['@', '?', '#', '\\']) {
        return false;
    }
    let authority_host = authority.strip_suffix(":443").unwrap_or(authority);
    let pr_host = pr.host.strip_suffix(":443").unwrap_or(&pr.host);
    if !authority_host.eq_ignore_ascii_case(pr_host) {
        return false;
    }
    let path_no_query = after_slash.split(['?', '#']).next().unwrap_or("");
    let repo_prefix = format!("{}/", pr.repository);
    let Some(prefix) = path_no_query.get(..repo_prefix.len()) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case(&repo_prefix) {
        return false;
    }
    let tail = &path_no_query[repo_prefix.len()..];
    if tail.is_empty() || tail.starts_with('/') {
        return false;
    }
    let num_str = pr.number.get().to_string();
    let segments: Vec<&str> = tail.split('/').collect();
    segments.iter().enumerate().any(|(idx, seg)| {
        idx >= 1 && *seg == num_str && !segments[..idx].iter().any(|s| s.is_empty())
    })
}

type LinkThreadPullRequestFields = (
    String,
    String,
    ThreadId,
    crate::PullRequestRef,
    Option<String>,
    Option<crate::MachineRef>,
);
fn closed_link_thread_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<LinkThreadPullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: RawPrRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        url: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    if let Some(ref url) = r.url
        && !valid_pr_url(url, &pr)
    {
        return Err(serde::de::Error::custom("invalid pull request url"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.thread_id,
        pr,
        r.url,
        r.machine,
    ))
}

type UnlinkThreadPullRequestFields = (
    String,
    String,
    ThreadId,
    crate::PullRequestRef,
    Option<crate::MachineRef>,
);
fn closed_unlink_thread_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<UnlinkThreadPullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: RawPrRef,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    Ok((r.req_id, r.client_request_id, r.thread_id, pr, r.machine))
}

type WatchThreadPullRequestFields = (
    String,
    String,
    ThreadId,
    crate::PullRequestRef,
    bool,
    Option<String>,
    Option<crate::MachineRef>,
);
fn closed_watch_thread_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WatchThreadPullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: RawPrRef,
        watching: bool,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        url: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    if let Some(ref url) = r.url
        && !valid_pr_url(url, &pr)
    {
        return Err(serde::de::Error::custom("invalid pull request url"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.thread_id,
        pr,
        r.watching,
        r.url,
        r.machine,
    ))
}

fn closed_subscribe_pull_request_refreshes<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        sub_id: String,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok(r.sub_id)
}

type SubscribePullRequestFields = (
    String,
    crate::ProjectText,
    crate::PullRequestRef,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
fn closed_subscribe_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<SubscribePullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        sub_id: String,
        cwd: crate::ProjectText,
        pull_request: RawPrRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    Ok((r.sub_id, r.cwd, pr, r.thread_id, r.machine))
}

type SubscribeVcsStatusFields = (
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<bool>,
    Option<bool>,
    Option<crate::MachineRef>,
);
fn closed_subscribe_vcs_status<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<SubscribeVcsStatusFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        sub_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_pr: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_branch_changes: Option<bool>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.sub_id,
        r.cwd,
        r.thread_id,
        r.include_pr,
        r.include_branch_changes,
        r.machine,
    ))
}

type SubscribeVcsBranchFields = (
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
fn closed_subscribe_vcs_branch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<SubscribeVcsBranchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        sub_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.sub_id, r.cwd, r.thread_id, r.machine))
}

type VcsRefreshUpstreamFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<bool>,
    Option<bool>,
    Option<crate::MachineRef>,
);
fn closed_vcs_refresh_upstream<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<VcsRefreshUpstreamFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_pr: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_branch_changes: Option<bool>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.include_pr,
        r.include_branch_changes,
        r.machine,
    ))
}

/// A workspace file path as v1 checks it: non-empty and at most
/// [crate::limits::WORKSPACE_FILE_PATH_MAX_UTF16] UTF-16 units (no NUL, which no host path holds).
fn valid_workspace_file_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && path.encode_utf16().count() <= crate::limits::WORKSPACE_FILE_PATH_MAX_UTF16
}

type WorkspaceReadFileFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<bool>,
    Option<crate::workspace_files::WorkspaceFileRange>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
/// A `browse_directory` path: trimmed of ECMAScript whitespace (v1 `TrimmedNonEmptyString`), then
/// non-empty and at most [crate::limits::BROWSE_PATH_MAX_UTF16] UTF-16 units.
fn browse_path(raw: String) -> Option<String> {
    let trimmed = raw.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    let units = trimmed.encode_utf16().count();
    (1..=crate::limits::BROWSE_PATH_MAX_UTF16)
        .contains(&units)
        .then(|| trimmed.to_owned())
}

type BrowseDirectoryFields = (
    String,
    String,
    String,
    Option<String>,
    Option<crate::MachineRef>,
);
/// `browse_directory` is closed; both paths are trimmed and bounded (no value is echoed on refusal).
fn closed_browse_directory<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BrowseDirectoryFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        partial_path: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let partial_path = browse_path(r.partial_path).ok_or_else(invalid)?;
    let cwd = match r.cwd {
        Some(cwd) => Some(browse_path(cwd).ok_or_else(invalid)?),
        None => None,
    };
    Ok((r.req_id, r.client_request_id, partial_path, cwd, r.machine))
}

closed_frame!(closed_workspace_list_entries, (String, String, String, String, Option<ThreadId>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    cwd: String, directory_path: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.cwd, r.directory_path, r.thread_id, r.machine));

/// `workspace_read_file` is closed; the path and range are bounded (no value is echoed on refusal).
fn closed_workspace_read_file<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceReadFileFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        relative_path: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        allow_missing: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        range: Option<crate::workspace_files::WorkspaceFileRange>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let range_ok = r.range.is_none_or(|range| {
        range.length >= 1
            && range.length as usize <= crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES
    });
    if !valid_workspace_file_path(&r.relative_path) || !range_ok {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.relative_path,
        r.allow_missing,
        r.range,
        r.thread_id,
        r.machine,
    ))
}

type WorkspaceWriteFileFields = (
    String,
    String,
    crate::ProjectText,
    ThreadId,
    Option<crate::MachineRef>,
    String,
    String,
    Option<String>,
    Option<crate::workspace_files::WorkspaceTextFormat>,
);
/// `workspace_write_file` is closed; path, contents and version are bounded.
fn closed_workspace_write_file<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceWriteFileFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        thread_id: ThreadId,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
        relative_path: String,
        contents: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        expected_version: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        text_format: Option<crate::workspace_files::WorkspaceTextFormat>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let version_ok = r.expected_version.as_ref().is_none_or(|v| {
        !v.is_empty() && v.len() <= crate::limits::WORKSPACE_FILE_VERSION_MAX_BYTES
    });
    if !valid_workspace_file_path(&r.relative_path)
        || r.contents.len() > crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES
        || !version_ok
    {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.machine,
        r.relative_path,
        r.contents,
        r.expected_version,
        r.text_format,
    ))
}

/// `workspace_asset_url` is closed; the path is bounded.
type WorkspaceAssetUrlFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);

fn closed_workspace_asset_url<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceAssetUrlFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        relative_path: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    if !valid_workspace_file_path(&r.relative_path) {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.relative_path,
        r.thread_id,
        r.machine,
    ))
}

type WorkspaceGitStatusFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);

fn closed_workspace_git_status<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceGitStatusFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.req_id, r.client_request_id, r.cwd, r.thread_id, r.machine))
}

type WorkspaceSearchEntriesFields = (
    String,
    String,
    crate::project_search::ProjectSearchEntriesInput,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);

fn closed_workspace_search_entries<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceSearchEntriesFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        input: crate::project_search::ProjectSearchEntriesInput,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.input,
        r.thread_id,
        r.machine,
    ))
}

type WorkspaceSearchContentsFields = (
    String,
    String,
    crate::project_search::ProjectSearchContentsInput,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);

fn closed_workspace_search_contents<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceSearchContentsFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        input: crate::project_search::ProjectSearchContentsInput,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.input,
        r.thread_id,
        r.machine,
    ))
}

fn valid_snooze_timestamp<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if crate::serde_util::is_rfc3339(&value) {
        Ok(value)
    } else {
        Err(serde::de::Error::custom("not an RFC 3339 timestamp"))
    }
}

impl HostFrame {
    pub fn command_ok(req_id: impl Into<String>, value: CommandValue) -> Self {
        Self::CommandResult {
            req_id: req_id.into(),
            ok: true,
            value: Some(value),
            error: None,
        }
    }

    pub fn command_err(req_id: impl Into<String>, error: CommandError) -> Self {
        Self::CommandResult {
            req_id: req_id.into(),
            ok: false,
            value: None,
            error: Some(error),
        }
    }

    pub fn computer_use_state(state: crate::ComputerUseControlState) -> Self {
        Self::ComputerUseState {
            emergency_stopped: state.emergency_stopped,
            reason: state.reason,
            stopped_at: state.stopped_at,
        }
    }

    pub fn appearance_updated(appearance: crate::ClientAppearanceSettings) -> Self {
        Self::AppearanceUpdated {
            appearance: Box::new(appearance),
        }
    }

    pub fn keybindings_updated(rules: Vec<crate::KeybindingEntry>) -> Self {
        Self::KeybindingsUpdated { rules }
    }
}

// Client input is strict while the log's attachment remains forward-compatible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatAttachmentInput {
    #[serde(rename = "type")]
    pub kind: ChatAttachmentTypeKnown,
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub blob: Option<BlobRef>,
}
impl From<ChatAttachmentInput> for ChatAttachment {
    fn from(v: ChatAttachmentInput) -> Self {
        Self {
            kind: v.kind.into(),
            id: v.id,
            name: v.name,
            mime_type: v.mime_type,
            size_bytes: v.size_bytes,
            blob: v.blob,
        }
    }
}
fn known_attachments<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ChatAttachment>>, D::Error> {
    Ok(Option::<Vec<ChatAttachmentInput>>::deserialize(d)?
        .map(|values| values.into_iter().map(Into::into).collect()))
}
fn workspace_strategy_input<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::WorkspaceStrategy>, D::Error> {
    crate::WorkspaceStrategy::deserialize(d)
        .map(Some)
        .map_err(|_| serde::de::Error::custom("invalid client frame"))
}
macro_rules! known_field {
    ($name:ident, $open:ty, $known:ty) => {
        fn $name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$open, D::Error> {
            Ok(<$known>::deserialize(d)?.into())
        }
    };
}
macro_rules! known_optional_field {
    ($name:ident, $open:ty, $known:ty) => {
        fn $name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<$open>, D::Error> {
            Ok(Option::<$known>::deserialize(d)?.map(Into::into))
        }
    };
}
known_field!(known_input_mode, InputMode, InputModeKnown);
known_field!(known_thread_kind, ThreadKind, ThreadKindKnown);
known_field!(known_request_outcome, RequestOutcome, RequestOutcomeKnown);
known_optional_field!(known_runtime_mode, RuntimeMode, RuntimeModeKnown);
fn known_interaction_mode<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ProviderInteractionMode>, D::Error> {
    Ok(Some(ProviderInteractionModeKnown::deserialize(d)?.into()))
}
known_optional_field!(known_followup_mode, FollowUpMode, FollowUpModeKnown);
/// Threads whose items an `inbox` list leaves out because they could not be read (C5-31, lane E):
/// a damaged thread (corrupt or replaced log, a line from a newer build, poisoned), which the store
/// keeps damaged until a restart. `threadIds` names up to [crate::limits::INBOX_UNREADABLE_IDS_MAX]
/// of them, sorted and unique; `total` counts all of them (at least `threadIds.len`, more when the
/// list is capped). Checked on read and on write. Only I/O or index failures fail the whole read
/// (`store_error`, C5-30).
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxUnreadable {
    #[schemars(length(min = 1, max = 64), extend("uniqueItems" = true))]
    pub thread_ids: Vec<ThreadId>,
    #[schemars(range(min = 1))]
    pub total: u32,
}

impl InboxUnreadable {
    fn valid(&self) -> bool {
        let n = self.thread_ids.len();
        (1..=crate::limits::INBOX_UNREADABLE_IDS_MAX).contains(&n)
            && self.thread_ids.windows(2).all(|w| w[0] < w[1])
            && self.total as usize >= n
    }
}

impl Serialize for InboxUnreadable {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Out<'a> {
            thread_ids: &'a [ThreadId],
            total: u32,
        }
        if !self.valid() {
            return Err(serde::ser::Error::custom("invalid inbox unreadable list"));
        }
        Out {
            thread_ids: &self.thread_ids,
            total: self.total,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for InboxUnreadable {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            thread_ids: Vec<ThreadId>,
            total: u32,
        }
        let r = Raw::deserialize(d)?;
        let out = Self {
            thread_ids: r.thread_ids,
            total: r.total,
        };
        if !out.valid() {
            return Err(serde::de::Error::custom("invalid inbox unreadable list"));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod link_pr_url_tests {
    use super::*;
    use serde_json::json;

    fn decode_link(url: Option<&str>) -> Result<ClientFrame, serde_json::Error> {
        let mut payload = json!({
            "type": "link_thread_pull_request",
            "reqId": "r1",
            "clientRequestId": "c1",
            "threadId": "thr-1",
            "pullRequest": {
                "host": "github.com",
                "repository": "acme/app",
                "number": 42
            }
        });
        if let Some(u) = url {
            payload["url"] = json!(u);
        }
        serde_json::from_value(payload)
    }

    #[test]
    fn link_thread_pull_request_accepts_valid_https_urls_and_absent_url() {
        assert!(decode_link(None).is_ok());
        for good in [
            "https://github.com/acme/app/pull/42",
            "https://GitHub.com:443/ACME/APP/pull/42",
            "https://github.com/acme/app/pulls/42",
            "https://github.com/acme/app/merge_requests/42",
            "https://github.com/acme/app/-/merge_requests/42",
            "https://github.com/acme/app/pull-requests/42",
            "https://github.com/acme/app/pull/42/files?w=1#diff-1",
        ] {
            assert!(
                decode_link(Some(good)).is_ok(),
                "expected valid URL: {good}"
            );
        }
    }

    #[test]
    fn link_thread_pull_request_rejects_unsafe_or_mismatched_urls() {
        for bad in [
            "javascript:alert(1)",
            "http://github.com/acme/app/pull/42",
            "data:text/html,<script>alert(1)</script>",
            "https://evil.example/acme/app/pull/42",
            "https://github.com@evil.example/acme/app/pull/42",
            "https://github.com:8443/acme/app/pull/42",
            "https://github.com/other/app/pull/42",
            "https://github.com/acme/app-extra/pull/42",
            "https://github.com/acme/app/pull/420",
            "https://github.com/acme/app/pull/41",
            "https://github.com/acme/app/42",
            "https://github.com/acme/app//42",
            "https://github.com/acme/app/pull/42 ",
            "",
        ] {
            let err =
                decode_link(Some(bad)).expect_err(&format!("expected URL to be rejected: {bad}"));
            assert!(
                err.to_string().contains("invalid pull request url"),
                "unexpected error for {bad}: {err}"
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct PullRequestCheckLog {
    pub log: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowRun {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
    pub run_number: u32,
    pub attempt: u32,
    pub status: String,
    pub conclusion: Option<String>,
    pub event: String,
    pub started_at: Option<String>,
    pub updated_at: Option<String>,
    pub url: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowJob {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "lowercase")]
pub enum WorkflowDispatchInputKind {
    String,
    Boolean,
    Choice,
    Number,
    Environment,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowDispatchInput {
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: WorkflowDispatchInputKind,
    pub required: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub default_value: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>")]
    #[ts(optional)]
    pub options: Option<Vec<String>>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct DispatchWorkflow {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
    pub inputs: Vec<WorkflowDispatchInput>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct PullRequestWorkflowRuns {
    pub runs: Vec<WorkflowRun>,
    pub jobs: Vec<WorkflowJob>,
    pub truncated: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<DispatchWorkflow>")]
    #[ts(optional)]
    pub workflows: Option<Vec<DispatchWorkflow>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct PullRequestViewedFiles {
    pub files: Vec<PullRequestViewedFile>,
    pub truncated: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct PullRequestViewedFile {
    pub path: String,
    pub state: PullRequestViewedState,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestViewedState {
    Viewed,
    Unviewed,
    Dismissed,
}
