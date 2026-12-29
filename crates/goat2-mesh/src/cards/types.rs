//! Shared types, constants, ranking helpers, and per-thread sequence fences for [`super::MachineCards`].

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::sync::Arc;

use goat2_contracts::{BotId, Epoch, MachineRef, ThreadCard, ThreadId, ThreadStatus};
use rand::RngCore as _;

/// Removal records kept for catch-up; a cursor older than the oldest one dropped is unservable.
pub const MAX_REMOVALS: usize = 4096;

/// Default per-machine hot card cap for 100-1,000 machine fleet scale.
pub const MAX_HOT_CARDS: usize = 2_000;

/// Maximum explicitly retained cards per remote machine.
pub const MAX_PINNED_CARDS: usize = 64;

/// Maximum additional non-pinned protected (`needs_you` / active) cards retained above `cap` per
/// machine before oldest protected cards (active first, then inbox) are bounded into `omitted`.
pub const MAX_PROTECTED_OVERFLOW: usize = 2_048;

pub(crate) const DEFAULT_HOT_CARDS: NonZeroUsize = match NonZeroUsize::new(MAX_HOT_CARDS) {
    Some(value) => value,
    None => panic!("MAX_HOT_CARDS must be non-zero"),
};

/// Priority tier in [Activity]: inbox / `needs_you` cards outrank running/queued cards, which
/// outrank quiet cards.
pub(super) const TIER_QUIET: u8 = 0;
pub(super) const TIER_ACTIVE: u8 = 1;
pub(super) const TIER_INBOX: u8 = 2;

/// Lightweight parent context preserved for open inbox children even when their quiet parent card
/// is evicted under cap pressure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxParentMeta {
    pub title: String,
    pub bot_id: Option<BotId>,
}

/// A change to forward to clients, numbered in this projection.
#[derive(Debug, Clone, PartialEq)]
pub enum CardChange {
    /// The current card; its `card_seq` is this projection's seq and `machine` is set.
    Changed(Arc<ThreadCard>),
    Removed {
        thread_id: ThreadId,
        card_seq: u64,
    },
}

/// Puts what this host knows about a thread of another machine on its card: the machine's node id and the card, whose
/// `originClient` and `externalJobId` were cleared.
pub type CardLabels = Arc<dyn Fn(&str, &mut ThreadCard) + Send + Sync>;

/// Drop what the machine sent in the fields that belong to this host, and put this host's own labels there.
pub(crate) fn label(labels: &std::sync::OnceLock<CardLabels>, node: &str, card: &mut ThreadCard) {
    card.origin_client = None;
    card.external_job_id = None;
    if let Some(labels) = labels.get() {
        labels(node, card);
    }
}

/// Source-numbered changes to be persisted by the owning host.
#[derive(Debug, Clone)]
pub enum MirrorChange {
    Snapshot {
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
    },
    Delta {
        machine: MachineRef,
        epoch: Epoch,
        seq: u64,
        cards: Vec<ThreadCard>,
        removals: Vec<(ThreadId, u64)>,
    },
    Detached {
        node_id: String,
        at_ms: i64,
    },
    Purge {
        node_id: String,
    },
}

/// A client cursor this projection cannot serve: another generation, ahead of it, or older than its removals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unservable;

pub(super) struct Held {
    pub(super) card: Arc<ThreadCard>,
    pub(super) activity: Activity,
}

/// A replay being collected: the epoch announced with `cards_reset` (none for a cursorless resubscribe), the
/// cards so far, and the newest of the machine's seqs seen in it.
pub(super) struct Staging {
    pub(super) announced: Option<Epoch>,
    pub(super) cards: HashMap<ThreadId, ThreadCard>,
    pub(super) fences: Fences,
}

/// Why a machine's cards must be replayed from the start ([super::MachineCards::replay_reason]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplayReason {
    /// The stream did not match what began it.
    Rejected,
    /// A person opened a thread whose card was left out.
    Opened,
    /// A place may be better filled by a card left out.
    Refill,
}

/// The machine's last seq per thread in one epoch: held and left-out threads, and removed threads up to
/// [MAX_REMOVALS] records; dropping the oldest record raises `floor`, at or below which an unknown thread's event
/// is refused.
#[derive(Default)]
pub(super) struct Fences {
    pub(super) last: HashMap<ThreadId, u64>,
    pub(super) removals: BTreeMap<u64, ThreadId>,
    pub(super) floor: u64,
}

impl Fences {
    /// True (and recorded) when `seq` is newer than anything known for the thread.
    pub(super) fn admit(&mut self, id: &ThreadId, seq: u64) -> bool {
        let fresh = match self.last.get(id) {
            Some(last) => seq > *last,
            None => seq > self.floor,
        };
        if fresh {
            self.last.insert(id.clone(), seq);
        }
        fresh
    }

    pub(super) fn removed(&mut self, id: &ThreadId, seq: u64) {
        self.removals.insert(seq, id.clone());
        while self.removals.len() > MAX_REMOVALS {
            let Some((s, i)) = self.removals.pop_first() else {
                break;
            };
            if self.last.get(&i) == Some(&s) {
                self.last.remove(&i);
            }
            self.floor = self.floor.max(s);
        }
    }
}

pub(super) fn new_generation() -> Epoch {
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    Epoch::new(b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

/// True when the card carries an open person-attention / inbox signal and is not fenced.
pub fn is_inbox_card(card: &ThreadCard) -> bool {
    card.fenced.is_none()
        && (card.status == ThreadStatus::NeedsYou
            || card.needs_you.is_some()
            || card.open_asks > 0
            || card.open_resends.unwrap_or_default() > 0)
}

/// True when the card is actively running or queued (not fenced).
pub fn is_active_card(card: &ThreadCard) -> bool {
    card.fenced.is_none()
        && (matches!(card.status, ThreadStatus::Running | ThreadStatus::Queued)
            || card.active_run_id.is_some())
}

/// True when the card is protected from `REMOTE_CARDS_CAP` LRU eviction (`needs_you`, inbox asks,
/// or actively running/queued).
pub fn is_protected_card(card: &ThreadCard) -> bool {
    is_inbox_card(card) || is_active_card(card)
}

/// True when the card projects into the Hub's remote inbox (`subscribe_inbox`).
pub(super) fn projects_to_inbox(card: &ThreadCard) -> bool {
    card.fenced.is_none() && card.needs_you.is_some()
}

pub(super) fn inbox_projection_differs(old: &ThreadCard, new: &ThreadCard) -> bool {
    old.fenced != new.fenced
        || old.needs_you != new.needs_you
        || old.needs_you_at != new.needs_you_at
        || old.title != new.title
        || old.updated_at != new.updated_at
        || old.parent != new.parent
        || old.bot_id != new.bot_id
}

pub(super) fn parent_projection_differs(old: &ThreadCard, new: &ThreadCard) -> bool {
    old.title != new.title || old.bot_id != new.bot_id
}

/// Priority tier (`2` = inbox/`needs_you`, `1` = running/queued, `0` = quiet), then when it last
/// moved, as an instant (RFC 3339 strings with other offsets or precision don't sort as text;
/// review of bac49cdf4da). An unreadable time counts as the oldest. Inbox and running cards rank
/// above every quiet one and are protected from quiet-card eviction up to `protected_cap`.
pub(super) type Activity = (u8, i64, u32);

/// Which cards a full projection keeps: inbox cards first, then running/queued cards, then more
/// recent activity, then the smaller thread id; the same order live and in a replay (review of
/// 9a996bac840, P2 2). Sorted ascending, the first is the one to give way.
pub(super) type Rank = (Activity, Reverse<ThreadId>);

pub(super) fn rank(card: &ThreadCard) -> Rank {
    (activity(card), Reverse(card.id.clone()))
}

pub(super) fn activity(card: &ThreadCard) -> Activity {
    let tier = if is_inbox_card(card) {
        TIER_INBOX
    } else if is_active_card(card) {
        TIER_ACTIVE
    } else {
        TIER_QUIET
    };
    let text = card.last_activity_at.as_deref().unwrap_or(&card.updated_at);
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|t| (tier, t.timestamp(), t.timestamp_subsec_nanos()))
        .unwrap_or((tier, i64::MIN, 0))
}

/// Equal apart from the numbering the projection sets.
pub(super) fn same(a: &ThreadCard, b: &ThreadCard) -> bool {
    let mut b = b.clone();
    b.card_seq = a.card_seq;
    b.machine = a.machine.clone();
    *a == b
}
