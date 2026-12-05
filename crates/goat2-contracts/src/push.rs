//! The phone push budget (lane goat2_perf_host_push; PRD Part 11 PERF-P0-05/08, PERF-P1-03/05;
//! measurements and design: docs/lanes/goat2_perf_host_push.md).
//!
//! One capability, [PUSH_CAPABILITY], covers three opt-ins a client makes on its own connection:
//!
//! - **Coalescing** (`set_push {coalesceMs}`): the host holds card frames for at most
//!   `coalesceMs` and sends only the newest version of each card, several of them as one
//!   `cards_changed`, then one `cards_caught_up` (`delta`) so the client's cursor stays current;
//!   snapshot feeds (fleet, fleet summary, host status, usage) send at most one frame per
//!   `coalesceMs`, the latest. A thread the connection has open (`subscribe_thread`) is
//!   never held.
//! - **Launch fold** (`subscribe_cards.options.foldLaunched`): a launched thread folded under its
//!   launcher's row gets no frame for a change only in [ROUTINE_CARD_FIELDS]; the launcher's
//!   `launch_fold` frame says how its folded threads stand.
//! - **Known cards** (`subscribe_cards.options.known`): a client without a cursor names the card
//!   versions it holds and gets only the cards that differ, and `card_removed` for the ones gone.
//!
//! A host advertises [PUSH_CAPABILITY] in `phone_hello.hello.capabilities` and as
//! `host_status.push`. A client sends none of these frames or options to a host that does not:
//! an older host ignores `options` on `subscribe_cards` and answers `set_push` and
//! `set_cards_open` with an `error`. A client that sends none of them gets exactly today's frames.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

use crate::{Epoch, ThreadId};

/// The capability flag (phone hello capabilities; `host_status.push` on the UI socket).
pub const PUSH_CAPABILITY: &str = "push/1";
/// Smallest `coalesceMs` other than 0 (0 turns coalescing off).
pub const PUSH_COALESCE_MIN_MS: u32 = 100;
/// Largest `coalesceMs`.
pub const PUSH_COALESCE_MAX_MS: u32 = 2000;
/// What a phone should ask for: a card change shows within 300 ms (owner range 250-500 ms).
pub const PUSH_COALESCE_DEFAULT_MS: u32 = 300;
/// Most cards one `cards_changed` frame carries; a larger flush goes out as several frames.
pub const CARDS_CHANGED_MAX: usize = 256;
/// Most entries in `known.cards`.
pub const KNOWN_CARDS_MAX: usize = 20_000;
/// Most machines in `known.remotes`.
pub const KNOWN_REMOTES_MAX: usize = 256;
/// Most entries in an open set (`options.open`, `set_cards_open`).
pub const CARDS_OPEN_MAX: usize = 256;
/// Most dots in a `launch_fold` summary (GOAT 1's closed launch group draws at most this many).
pub const LAUNCH_FOLD_DOTS_MAX: usize = 8;

/// The card fields whose change alone sends a folded launched thread no frame
/// (`options.foldLaunched`): a closed launch group shows none of them. Wire names.
pub const ROUTINE_CARD_FIELDS: [&str; 5] = [
    "cardSeq",
    "appliedSeq",
    "updatedAt",
    "latestAnswerExcerpt",
    "contextUsage",
];

fn read_node<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    crate::machine::read_id(d).map(Some)
}
fn write_node<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(id) => crate::machine::write_id(id, s),
        None => s.serialize_none(),
    }
}

/// One card on a cards subscription: a thread and the machine it lives on.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardKey {
    pub thread_id: ThreadId,
    /// The machine (`MachineRef.nodeId`) of a remote card; absent for this host's own cards
    /// (null is invalid).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_node",
        serialize_with = "write_node"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: Option<String>,
}

/// One card version a client holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KnownCard {
    pub thread_id: ThreadId,
    /// As [CardKey::node_id].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_node",
        serialize_with = "write_node"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: Option<String>,
    /// The card's `cardSeq` as the client got it.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub card_seq: u64,
}

/// The generation a remote machine's known cards belong to (the `epoch` of its
/// `RemoteCardCursor` when the client got them).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KnownRemote {
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: String,
    pub epoch: Epoch,
}

/// The cards a client holds without a cursor (`subscribe_cards.options.known`, with `after: null`).
///
/// The host sends, before the first `cards_caught_up`: every card it would send a cursorless
/// subscription except those listed here at the same `cardSeq` under the same generation
/// (`epoch` for this host's cards, `remotes[].epoch` for a machine's); and `card_removed` for
/// each listed card it no longer has under that generation. A listed card of another generation,
/// or of a machine absent from the first `cards_caught_up` cursor, is not confirmed: the client
/// drops each such card it was not sent again before that `cards_caught_up`. The rest of the
/// subscription is a cursorless one's: the first `cards_caught_up` carries the whole cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KnownCards {
    /// This host's card generation (`CardCursor.epoch`) the local entries belong to.
    pub epoch: Epoch,
    /// One per machine with entries, sorted by `nodeId`, no repeats, at most
    /// [KNOWN_REMOTES_MAX]; absent when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<KnownRemote>>")]
    #[schemars(length(max = 256))]
    pub remotes: Vec<KnownRemote>,
    /// At most [KNOWN_CARDS_MAX], one per card.
    #[schemars(length(max = 20000))]
    pub cards: Vec<KnownCard>,
}

/// What a `subscribe_cards` asks for beyond today's cards stream (capability [PUSH_CAPABILITY]).
/// Every field is absent-only (null is invalid); an empty object asks for nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardsOptions {
    /// Fold launched threads under their launcher (see [ROUTINE_CARD_FIELDS] and `launch_fold`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub fold_launched: Option<bool>,
    /// The launch groups and threads open at subscribe (as `set_cards_open`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<CardKey>>")]
    #[schemars(length(max = 256))]
    pub open: Vec<CardKey>,
    /// Resume a cursorless subscription from the card versions the client holds.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "KnownCards")]
    pub known: Option<KnownCards>,
}

impl CardsOptions {
    /// The bounds serde and the schema state but cannot check alone: list lengths, the remotes'
    /// order and repeats, `known` only without a cursor. The host answers a frame that fails
    /// this with `error bad_frame`.
    pub fn check(&self, has_cursor: bool) -> Result<(), &'static str> {
        if self.open.len() > CARDS_OPEN_MAX {
            return Err("too many open cards");
        }
        if let Some(known) = &self.known {
            if has_cursor {
                return Err("known needs after: null");
            }
            if known.cards.len() > KNOWN_CARDS_MAX {
                return Err("too many known cards");
            }
            if known.remotes.len() > KNOWN_REMOTES_MAX
                || known
                    .remotes
                    .windows(2)
                    .any(|w| w[0].node_id >= w[1].node_id)
            {
                return Err("known remotes must be sorted by nodeId without repeats");
            }
        }
        Ok(())
    }
}

/// `set_push.coalesceMs` is 0 (off) or [PUSH_COALESCE_MIN_MS]..=[PUSH_COALESCE_MAX_MS].
pub fn valid_coalesce_ms(ms: u32) -> bool {
    ms == 0 || (PUSH_COALESCE_MIN_MS..=PUSH_COALESCE_MAX_MS).contains(&ms)
}

crate::open_enum! {
    /// How a folded launched thread stands (GOAT 1 `LaunchChildState`, threadLaunchState.ts:10):
    /// someone has to answer, work goes on, or it is done.
    pub enum LaunchDotState {
    Attention => "attention",
    Working => "working",
    Finished => "finished",
    }
}

/// One folded launched thread in a launch group's dot row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchDot {
    pub card: CardKey,
    pub state: LaunchDotState,
}

/// How the threads folded under one launcher stand (`launch_fold`). Counts cover every folded
/// thread; `dots` the first [LAUNCH_FOLD_DOTS_MAX] in GOAT 1's order (attention, working,
/// finished; then newest `createdAt` first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchFoldSummary {
    pub total: u32,
    pub attention: u32,
    pub working: u32,
    pub finished: u32,
    /// Folded threads with `unread` set.
    pub unread: u32,
    #[schemars(length(max = 8))]
    pub dots: Vec<LaunchDot>,
}
