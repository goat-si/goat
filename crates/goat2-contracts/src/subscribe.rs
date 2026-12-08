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

// `ClientFrame` is too large for one file, so its variants live in `subscribe/client_frame_*.rs`: each part is a
// macro that appends its variants in order, and the last part calls `client_frame_enum!` with all of them.
#[macro_use]
mod client_frame_machines;
#[macro_use]
mod client_frame_settings_projects;
#[macro_use]
mod client_frame_providers_bots;
#[macro_use]
mod client_frame_threads_git;
#[macro_use]
mod client_frame_forge_search;
#[macro_use]
mod client_frame_workspace_turns;
#[macro_use]
mod client_frame_thread_lifecycle;
#[macro_use]
mod client_frame_thread_edits_memory;
#[macro_use]
mod client_frame_remote_access;
#[macro_use]
mod client_frame_pull_request_writes;
mod client_frame_impl;

macro_rules! client_frame_enum {
    ($($variants:tt)*) => {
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
            $($variants)*
        }
    };
}
client_frame_machines! {}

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
    /// The target peer accepts PR template reads and creation fields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub pr_templates: bool,
    /// The target peer accepts on-demand repository parent reads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub repository_parent: bool,
    /// The target peer supports creating a PR in a verified fork parent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub create_pr_fork: bool,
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
    #[schemars(with = "crate::ArtifactListValue")]
    pub artifact_list: Option<crate::ArtifactListValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ArtifactDetailValue")]
    pub artifact_detail: Option<crate::ArtifactDetailValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ArtifactTextValue")]
    pub artifact_text: Option<crate::ArtifactTextValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ArtifactWriteValue")]
    pub artifact_write: Option<crate::ArtifactWriteValue>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "StorageMeasurement")]
    pub storage_measurement: Option<Box<StorageMeasurement>>,
    /// `device_settings`: the device service's JSON for that step.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional, type = "unknown")]
    #[schemars(with = "serde_json::Value")]
    pub device_settings: Option<Box<serde_json::Value>>,
    /// `fleet_routing`: that machine's Remote MCP Connect JSON for that step.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional, type = "unknown")]
    #[schemars(with = "serde_json::Value")]
    pub fleet_routing: Option<Box<serde_json::Value>>,
    /// `list_bots`: that machine's bots, archived ones included.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional, as = "Option<Vec<BotProfile>>")]
    #[schemars(with = "Vec<BotProfile>")]
    pub bots: Option<Box<Vec<BotProfile>>>,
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IssueDetail")]
    pub issue: Option<Box<crate::IssueDetail>>,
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
    /// Result of `read_appearance` and `update_appearance`: this machine's appearance settings
    /// (`<dataDir>/settings/client.json`) as saved, agent-owned `environmentTheme` and
    /// `machineColor` included. Absent-only; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ClientAppearanceSettings")]
    pub appearance: Option<Box<crate::ClientAppearanceSettings>>,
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub pull_request_deployments: Option<Box<PullRequestDeployments>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IssueCommentPage")]
    pub issue_comments: Option<Box<crate::IssueCommentPage>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IssueSearchPage")]
    pub issue_search: Option<Box<crate::IssueSearchPage>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IssueWriteResult")]
    pub issue_write: Option<Box<crate::IssueWriteResult>>,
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
// discipline-allow: suppression-reason keeps the established command_result Rust API.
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
        /// This host runs bot chat tabs (#4246): `bot_chat_tab` and [crate::BotProfile::chat_tabs].
        /// Clients show a bot's tab bar only when this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        bot_chat_tabs: bool,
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
        /// This host forwards `approve_worktree_script` naming another machine to that machine
        /// (`ui_thread_control.worktree_scripts/1`), which approves the shown setup script or Git
        /// hook for an owner-trusted peer. Omitted when false; older hosts refuse the machine field.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_worktree_scripts: bool,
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
        /// This host also routes `device_settings` with `machine` to the named Pen peer (Settings >
        /// Devices for another machine). Clients send it only when this is true. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_devices: bool,
        /// This host also routes the memory frames (`subscribe_memory` and the memory commands) with
        /// `machine` to the named Pen peer (Settings > Memory for another machine: its files, history,
        /// search, dreams and maintenance). Clients send `machine` on them only when this is true.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_memory: bool,
        /// This host also routes the bot frames (`list_bots`, `create_bot`, `update_bot`, `archive_bot`,
        /// `restore_bot`, `delete_bot`) and `slack_channel` with `machine` to the named Pen peer
        /// (Settings > Bots & Channels for another machine). Clients send `machine` only when this is true.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_bots: bool,
        /// This host also routes `list_secrets`, `create_secret`, `rotate_secret` and `revoke_secret` with
        /// `machine` to the named Pen peer (Settings > Security & System > Secrets for another machine).
        /// Clients send `machine` only when this is true.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_secrets: bool,
        /// This host also routes `fleet_routing` with `machine` to the named Pen peer (Fleet > Routing's
        /// Remote MCP Connect for another machine). Clients send it only when this is true.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_fleet_routing: bool,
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
        /// This host keeps this machine's appearance settings for its local windows
        /// (`read_appearance`, `update_appearance`, `appearance_updated`; Settings > Appearance
        /// saves to `<dataDir>/settings/client.json`). Clients send those frames only when this is
        /// true. Sent to local UI connections only; omitted when false, as a host before this field
        /// sends.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        appearance_sync: bool,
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
        /// Whether artifact commands can be forwarded to another machine.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        remote_artifacts: bool,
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

// Variant-level deserializers keep the public enum shape and leave older frames open.
// Map every parse failure to the same message so rejected input cannot leak into errors.
macro_rules! closed_frame {
    ($fn_name:ident, $output:ty, { $($(#[$attr:meta])* $field:ident: $ty:ty),+ $(,)? }, $result:expr) => {
        pub(super) fn $fn_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$output, D::Error> {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Raw { $($(#[$attr])* $field: $ty),+ }
            let raw = Raw::deserialize(d)
                .map_err(|_| serde::de::Error::custom("invalid client frame"))?;
            Ok($result(raw))
        }
    };
}

mod closed_forge;
mod closed_frames;
mod closed_git;
mod closed_projects_threads;
mod closed_workspace;
pub use closed_forge::valid_pr_url;
use closed_forge::*;
use closed_frames::*;
pub(crate) use closed_frames::{
    ClosedMachineRef, client_frame_id, closed_optional_machine_ref, present_client_frame_id,
};
use closed_git::*;
use closed_projects_threads::*;
use closed_workspace::*;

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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDeployment {
    #[ts(type = "number")]
    pub id: u64,
    pub environment: String,
    pub state: Option<String>,
    pub environment_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct DeploymentEnvironment {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingDeploymentReview {
    #[ts(type = "number")]
    pub run_id: u64,
    pub environments: Vec<DeploymentEnvironment>,
    pub can_approve: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDeployments {
    pub head_sha: String,
    pub deployments: Vec<PullRequestDeployment>,
    pub pending_reviews: Vec<PendingDeploymentReview>,
    pub truncated: bool,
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
