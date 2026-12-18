//! Plane ① of the fleet/card sync design: every machine's `running` and `needs_you` threads as compact
//! "live heads", so a hub (and through it Web, Desktop and Mobile) can list them for 60-1,000 machines while it
//! holds a full card link to only a handful (docs/design/devlog/2026-12-08-fleet-p2-live-heads.md).
//!
//! - [LiveHead] is a ~150-250 byte projection of one live [ThreadCard]. Its activity is a 30 s bucket, so a
//!   streaming run (new tokens, new excerpt, new `cardSeq`, new `updatedAt` inside the bucket) projects to the
//!   same head and changes nothing downstream.
//! - [LiveHeadTracker] runs on the owning machine. It keeps the head of every live thread, publishes at most
//!   `cap` of them (`needs_you` before `running`, newest bucket first) with an honest `overflow` count, and
//!   emits a [LiveHeadDelta] only when the published set changes. `digest_seq` and `content_hash` advance
//!   with the published set and never with token traffic.
//! - [LiveHeadPoke] is what a machine announces: node, `(store_epoch, digest_seq)` and the 32-byte
//!   `content_hash`. A hub that already holds that hash pulls nothing ([LiveHeadDirectory::needs_pull]).
//! - [LiveHeadDirectory] is the hub's view of every remote machine's heads, applied strictly in
//!   `(store_epoch, digest_seq)` order: a stale digest or delta is refused, a gap asks for a full digest, and a
//!   delta whose result does not hash to its announced `content_hash` is refused without changing anything.
//! - The tracker keeps its last [KEPT_LIVE_HEAD_DELTAS] deltas, so a hub that holds a recent version pulls only
//!   what changed since ([LiveHeadTracker::deltas_since]; an activity bucket tick moves one head, not 64).
//!
//! The content hash is SHA-256 over [LIVE_HEADS_HASH_DOMAIN], `overflow` (u32 big-endian), then each published
//! head sorted by `threadId` as its compact JSON, each prefixed by its byte length (u32 big-endian). It covers
//! the content only, so two digests with equal heads and overflow hash equally whatever their seq.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use goat2_contracts::{ThreadCard, ThreadId, ThreadStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// Characters kept of a thread title in its head (UTF-8 safe: whole characters).
pub const LIVE_HEAD_TITLE_MAX_CHARS: usize = 48;

/// Heads a machine publishes by default; the rest are counted in `overflow`.
pub const DEFAULT_LIVE_HEADS_PER_MACHINE: usize = 64;

/// Most heads one machine's digest may carry; a hub refuses a larger digest.
pub const MAX_LIVE_HEADS_PER_MACHINE: usize = 256;

/// Width of a head's activity bucket.
pub const ACTIVITY_BUCKET_SECS: u64 = 30;

/// Deltas a tracker keeps for hubs that ask what changed since a version they hold.
pub const KEPT_LIVE_HEAD_DELTAS: usize = 32;

/// Longest node, thread or provider id a head may carry, in bytes.
pub const MAX_LIVE_HEAD_ID_BYTES: usize = 256;

/// Hex characters of a head's `requestHash` (the first 8 bytes of a SHA-256).
pub const REQUEST_HASH_HEX_LEN: usize = 16;

/// Domain prefix of [live_heads_hash].
pub const LIVE_HEADS_HASH_DOMAIN: &[u8] = b"goat2-live-heads/1\n";

/// A head's state; `needs_you` sorts (and ranks) ahead of `running`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveHeadStatus {
    NeedsYou,
    Running,
}

/// One live thread as other machines see it without a card link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHead {
    pub thread_id: String,
    /// At most [LIVE_HEAD_TITLE_MAX_CHARS] characters, control characters replaced by spaces.
    pub title_short: String,
    pub status: LiveHeadStatus,
    pub provider_instance_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_thread_id: Option<String>,
    /// The launching environment of a launched thread (`launchedBy.environmentId`), absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched_by_node_id: Option<String>,
    /// The open request's kind while `needs_you`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_you_kind: Option<String>,
    /// First 8 bytes (hex) of SHA-256 over the open request's kind, summary and opening time: a new request
    /// changes it, the summary text never crosses the fleet plane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_hash: Option<String>,
    /// `floor(updatedAt seconds / 30)`; 0 when `updatedAt` is not a valid RFC 3339 time.
    #[serde(rename = "activityBucket30s")]
    pub activity_bucket_30s: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unread_attention: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl LiveHead {
    /// The head of a card that is live (`needs_you`, `running`, or with an active run), else none. A fenced
    /// card is shown stopped by clients (contract `ThreadCard.fenced`), so it has no head.
    pub fn from_card(card: &ThreadCard) -> Option<Self> {
        if card.fenced.is_some() {
            return None;
        }
        let status = match card.status {
            ThreadStatus::NeedsYou => LiveHeadStatus::NeedsYou,
            ThreadStatus::Running => LiveHeadStatus::Running,
            _ if card.active_run_id.is_some() => LiveHeadStatus::Running,
            _ => return None,
        };
        let (needs_you_kind, request_hash) = match (status, &card.needs_you) {
            (LiveHeadStatus::NeedsYou, Some(ask)) => {
                let mut h = Sha256::new();
                h.update(ask.kind.as_str().as_bytes());
                h.update([0]);
                h.update(ask.summary.as_bytes());
                h.update([0]);
                h.update(card.needs_you_at.as_deref().unwrap_or("").as_bytes());
                let full = h.finalize();
                (
                    Some(ask.kind.as_str().to_owned()),
                    Some(hex(&full[..REQUEST_HASH_HEX_LEN / 2])),
                )
            }
            _ => (None, None),
        };
        Some(Self {
            thread_id: card.id.as_str().to_owned(),
            title_short: short_title(&card.title),
            status,
            provider_instance_id: card.engine.provider_instance_id.as_str().to_owned(),
            parent_thread_id: card
                .parent
                .as_ref()
                .map(|p| p.thread_id.as_str().to_owned()),
            launched_by_node_id: card
                .launched_by
                .as_ref()
                .and_then(|l| l.environment_id.as_ref())
                .map(|e| e.as_str().to_owned()),
            needs_you_kind,
            request_hash,
            activity_bucket_30s: activity_bucket(&card.updated_at),
            unread_attention: card.unread,
        })
    }

    fn rank(&self) -> Rank {
        (
            self.status,
            Reverse(self.activity_bucket_30s),
            self.thread_id.clone(),
        )
    }

    fn validate(&self) -> Result<(), LiveHeadError> {
        let id_ok = |s: &str| !s.is_empty() && s.len() <= MAX_LIVE_HEAD_ID_BYTES;
        let opt_ok = |s: &Option<String>| s.as_deref().is_none_or(id_ok);
        let hash_ok = self.request_hash.as_deref().is_none_or(|h| {
            h.len() == REQUEST_HASH_HEX_LEN && h.bytes().all(|b| b.is_ascii_hexdigit())
        });
        if id_ok(&self.thread_id)
            && id_ok(&self.provider_instance_id)
            && opt_ok(&self.parent_thread_id)
            && opt_ok(&self.launched_by_node_id)
            && opt_ok(&self.needs_you_kind)
            && hash_ok
            && self.title_short.chars().count() <= LIVE_HEAD_TITLE_MAX_CHARS
        {
            Ok(())
        } else {
            Err(LiveHeadError::InvalidHead(self.thread_id.clone()))
        }
    }
}

/// Ranking: `needs_you` first, newest bucket first, then thread id.
type Rank = (LiveHeadStatus, Reverse<u64>, String);

/// A title cut to [LIVE_HEAD_TITLE_MAX_CHARS] whole characters, control characters as spaces.
pub fn short_title(title: &str) -> String {
    title
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LIVE_HEAD_TITLE_MAX_CHARS)
        .collect()
}

/// `floor(seconds / 30)` of an RFC 3339 time; 0 for an invalid or pre-1970 time.
pub fn activity_bucket(rfc3339: &str) -> u64 {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .ok()
        .and_then(|t| u64::try_from(t.timestamp()).ok())
        .map_or(0, |s| s / ACTIVITY_BUCKET_SECS)
}

/// SHA-256 content hash of a published set (module docs). `heads` must be sorted by `thread_id`.
pub fn live_heads_hash<'a>(
    heads: impl IntoIterator<Item = &'a LiveHead>,
    overflow: u32,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(LIVE_HEADS_HASH_DOMAIN);
    h.update(overflow.to_be_bytes());
    for head in heads {
        let bytes = serde_json::to_vec(head).expect("a LiveHead always serializes");
        // A head inside a size-capped mesh frame is far below 4 GiB; saturating keeps every real hash
        // byte-identical and turns an impossible oversize head into a hash mismatch instead of a panic.
        let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        h.update(len.to_be_bytes());
        h.update(&bytes);
    }
    h.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(DIGITS[usize::from(b >> 4)]));
        s.push(char::from(DIGITS[usize::from(b & 15)]));
    }
    s
}

/// Lowercase hex form of a 32-byte content hash on the wire.
mod hash_hex {
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(h: &[u8; 32], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::hex(h))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 32], D::Error> {
        let s = String::deserialize(d)?;
        super::parse_hash(&s)
            .ok_or_else(|| D::Error::custom("contentHash must be 64 lowercase hex characters"))
    }
}

/// Parses a 64-character lowercase hex hash.
pub fn parse_hash(s: &str) -> Option<[u8; 32]> {
    let b = s.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = (nibble(b[2 * i])? << 4) | nibble(b[2 * i + 1])?;
    }
    Some(out)
}

/// A machine's whole published set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHeadDigest {
    pub node_id: String,
    pub store_epoch: u64,
    pub digest_seq: u64,
    /// Sorted by `threadId`.
    pub heads: Vec<LiveHead>,
    /// Live threads left out by the cap.
    pub overflow: u32,
    #[serde(with = "hash_hex")]
    pub content_hash: [u8; 32],
}

/// The change from `digest_seq - 1` to `digest_seq` in one store epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHeadDelta {
    pub node_id: String,
    pub store_epoch: u64,
    pub digest_seq: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_or_updated: Vec<LiveHead>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_ids: Vec<String>,
    pub overflow: u32,
    /// Hash of the whole published set after this delta.
    #[serde(with = "hash_hex")]
    pub content_hash: [u8; 32],
}

/// What a machine announces: enough to tell whether a hub must pull.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHeadPoke {
    pub node_id: String,
    pub store_epoch: u64,
    pub digest_seq: u64,
    #[serde(with = "hash_hex")]
    pub content_hash: [u8; 32],
}

/// Why a hub refused a digest or delta.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LiveHeadError {
    #[error("older than or equal to what the hub holds")]
    Stale,
    #[error("does not follow what the hub holds; a full digest is needed")]
    Gap,
    #[error("the directory already holds its machine cap")]
    Full,
    #[error("more than {MAX_LIVE_HEADS_PER_MACHINE} heads")]
    TooManyHeads,
    #[error("thread {0} appears twice")]
    DuplicateHead(String),
    #[error("head {0} breaks a field limit")]
    InvalidHead(String),
    #[error("invalid node id")]
    InvalidNode,
    #[error("content hash does not match the heads")]
    HashMismatch,
}

/// The owning machine's live heads (module docs).
pub struct LiveHeadTracker {
    node_id: String,
    store_epoch: u64,
    cap: usize,
    digest_seq: u64,
    live: HashMap<String, LiveHead>,
    ranked: BTreeSet<Rank>,
    published: BTreeMap<String, LiveHead>,
    overflow: u32,
    content_hash: [u8; 32],
    /// The last [KEPT_LIVE_HEAD_DELTAS] deltas, oldest first, contiguous up to `digest_seq`.
    recent: VecDeque<LiveHeadDelta>,
}

impl LiveHeadTracker {
    /// `store_epoch` must grow on every restart of the owning host (e.g. its start time in ms, kept above the last
    /// one it used), since `digest_seq` starts again at 0. `cap` is clamped to 1..=[MAX_LIVE_HEADS_PER_MACHINE].
    pub fn new(node_id: impl Into<String>, store_epoch: u64, cap: usize) -> Self {
        Self {
            node_id: node_id.into(),
            store_epoch,
            cap: cap.clamp(1, MAX_LIVE_HEADS_PER_MACHINE),
            digest_seq: 0,
            live: HashMap::new(),
            ranked: BTreeSet::new(),
            published: BTreeMap::new(),
            overflow: 0,
            content_hash: live_heads_hash([], 0),
            recent: VecDeque::new(),
        }
    }

    pub fn digest_seq(&self) -> u64 {
        self.digest_seq
    }

    pub fn content_hash(&self) -> [u8; 32] {
        self.content_hash
    }

    /// Live threads, published or not.
    pub fn live_count(&self) -> usize {
        self.live.len()
    }

    /// A card was published. None when the published set did not change (token streaming, a card that is not
    /// live and never was, a change outside the cap).
    pub fn card_changed(&mut self, card: &ThreadCard) -> Option<LiveHeadDelta> {
        let id = card.id.as_str();
        match LiveHead::from_card(card) {
            Some(head) => {
                if self.live.get(id) == Some(&head) {
                    return None;
                }
                if let Some(old) = self.live.insert(id.to_owned(), head.clone()) {
                    self.ranked.remove(&old.rank());
                }
                self.ranked.insert(head.rank());
            }
            None => {
                let old = self.live.remove(id)?;
                self.ranked.remove(&old.rank());
            }
        }
        self.republish()
    }

    /// A card was removed (deleted, or left the store).
    pub fn card_removed(&mut self, id: &ThreadId) -> Option<LiveHeadDelta> {
        let old = self.live.remove(id.as_str())?;
        self.ranked.remove(&old.rank());
        self.republish()
    }

    /// Rebuilds the live set from every card the store holds (a missed card, a store reset, a periodic reconcile).
    /// Like [Self::card_changed] it returns a delta only when the published set changed, so a rebuild that finds
    /// nothing new moves neither `digest_seq` nor `content_hash`.
    pub fn reset<'a>(
        &mut self,
        cards: impl IntoIterator<Item = &'a ThreadCard>,
    ) -> Option<LiveHeadDelta> {
        self.live.clear();
        self.ranked.clear();
        for card in cards {
            if let Some(head) = LiveHead::from_card(card) {
                if let Some(old) = self.live.insert(head.thread_id.clone(), head.clone()) {
                    self.ranked.remove(&old.rank());
                }
                self.ranked.insert(head.rank());
            }
        }
        self.republish()
    }

    fn republish(&mut self) -> Option<LiveHeadDelta> {
        let top: HashSet<&str> = self
            .ranked
            .iter()
            .take(self.cap)
            .map(|(_, _, id)| id.as_str())
            .collect();
        let removed_ids: Vec<String> = self
            .published
            .keys()
            .filter(|id| !top.contains(id.as_str()))
            .cloned()
            .collect();
        let mut added_or_updated = Vec::new();
        for id in &top {
            let head = &self.live[*id];
            if self.published.get(*id) != Some(head) {
                added_or_updated.push(head.clone());
            }
        }
        let overflow = u32::try_from(self.live.len() - top.len()).unwrap_or(u32::MAX);
        if removed_ids.is_empty() && added_or_updated.is_empty() && overflow == self.overflow {
            return None;
        }
        for id in &removed_ids {
            self.published.remove(id);
        }
        added_or_updated.sort_by(|a, b| a.thread_id.cmp(&b.thread_id));
        for head in &added_or_updated {
            self.published.insert(head.thread_id.clone(), head.clone());
        }
        self.overflow = overflow;
        self.digest_seq += 1;
        self.content_hash = live_heads_hash(self.published.values(), overflow);
        let delta = LiveHeadDelta {
            node_id: self.node_id.clone(),
            store_epoch: self.store_epoch,
            digest_seq: self.digest_seq,
            added_or_updated,
            removed_ids,
            overflow,
            content_hash: self.content_hash,
        };
        if self.recent.len() >= KEPT_LIVE_HEAD_DELTAS {
            self.recent.pop_front();
        }
        self.recent.push_back(delta.clone());
        Some(delta)
    }

    /// Every delta after `(store_epoch, digest_seq)`, oldest first, when the tracker still keeps them all; None for
    /// another epoch, a version that is current or ahead, or one older than the kept deltas (the hub then pulls the
    /// whole digest).
    pub fn deltas_since(&self, store_epoch: u64, digest_seq: u64) -> Option<Vec<LiveHeadDelta>> {
        if store_epoch != self.store_epoch || digest_seq >= self.digest_seq {
            return None;
        }
        let first = self.recent.front()?;
        if first.digest_seq > digest_seq + 1 {
            return None;
        }
        Some(
            self.recent
                .iter()
                .filter(|d| d.digest_seq > digest_seq)
                .cloned()
                .collect(),
        )
    }

    /// The whole published set, for a hub that pulls.
    pub fn digest(&self) -> LiveHeadDigest {
        LiveHeadDigest {
            node_id: self.node_id.clone(),
            store_epoch: self.store_epoch,
            digest_seq: self.digest_seq,
            heads: self.published.values().cloned().collect(),
            overflow: self.overflow,
            content_hash: self.content_hash,
        }
    }

    /// The announcement for the current published set.
    pub fn poke(&self) -> LiveHeadPoke {
        LiveHeadPoke {
            node_id: self.node_id.clone(),
            store_epoch: self.store_epoch,
            digest_seq: self.digest_seq,
            content_hash: self.content_hash,
        }
    }
}

/// One remote machine's heads as a hub holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineLiveHeads {
    pub store_epoch: u64,
    pub digest_seq: u64,
    pub heads: BTreeMap<String, LiveHead>,
    pub overflow: u32,
    pub content_hash: [u8; 32],
}

/// Bounds a delta before it touches anything: each list at most [MAX_LIVE_HEADS_PER_MACHINE] entries (a tracker
/// never adds or removes more than its cap), valid heads and ids, and no thread named twice.
fn validate_delta_entries(d: &LiveHeadDelta) -> Result<(), LiveHeadError> {
    if d.added_or_updated.len() > MAX_LIVE_HEADS_PER_MACHINE
        || d.removed_ids.len() > MAX_LIVE_HEADS_PER_MACHINE
    {
        return Err(LiveHeadError::TooManyHeads);
    }
    let mut seen = HashSet::with_capacity(d.added_or_updated.len() + d.removed_ids.len());
    for id in &d.removed_ids {
        if id.is_empty() || id.len() > MAX_LIVE_HEAD_ID_BYTES {
            return Err(LiveHeadError::InvalidHead(String::new()));
        }
        if !seen.insert(id.as_str()) {
            return Err(LiveHeadError::DuplicateHead(id.clone()));
        }
    }
    for head in &d.added_or_updated {
        head.validate()?;
        if !seen.insert(head.thread_id.as_str()) {
            return Err(LiveHeadError::DuplicateHead(head.thread_id.clone()));
        }
    }
    Ok(())
}

/// The hub's live heads across remote machines (module docs).
pub struct LiveHeadDirectory {
    machines: BTreeMap<String, MachineLiveHeads>,
    max_machines: usize,
}

impl LiveHeadDirectory {
    /// At most `max_machines` machines (e.g. [crate::MAX_FLEET_MACHINES]).
    pub fn new(max_machines: usize) -> Self {
        Self {
            machines: BTreeMap::new(),
            max_machines,
        }
    }

    pub fn machine(&self, node_id: &str) -> Option<&MachineLiveHeads> {
        self.machines.get(node_id)
    }

    pub fn machine_count(&self) -> usize {
        self.machines.len()
    }

    /// Every machine held, heads or none, by node id.
    pub fn node_ids(&self) -> impl Iterator<Item = &str> {
        self.machines.keys().map(String::as_str)
    }

    /// Replaces a machine's heads with a full digest newer than what the hub holds.
    pub fn apply_digest(&mut self, d: LiveHeadDigest) -> Result<(), LiveHeadError> {
        if d.node_id.is_empty() || d.node_id.len() > MAX_LIVE_HEAD_ID_BYTES {
            return Err(LiveHeadError::InvalidNode);
        }
        if d.heads.len() > MAX_LIVE_HEADS_PER_MACHINE {
            return Err(LiveHeadError::TooManyHeads);
        }
        match self.machines.get(&d.node_id) {
            Some(cur) if (d.store_epoch, d.digest_seq) <= (cur.store_epoch, cur.digest_seq) => {
                return Err(LiveHeadError::Stale);
            }
            None if self.machines.len() >= self.max_machines => return Err(LiveHeadError::Full),
            _ => {}
        }
        let mut heads = BTreeMap::new();
        for head in d.heads {
            head.validate()?;
            let id = head.thread_id.clone();
            if heads.insert(id.clone(), head).is_some() {
                return Err(LiveHeadError::DuplicateHead(id));
            }
        }
        if live_heads_hash(heads.values(), d.overflow) != d.content_hash {
            return Err(LiveHeadError::HashMismatch);
        }
        self.machines.insert(
            d.node_id,
            MachineLiveHeads {
                store_epoch: d.store_epoch,
                digest_seq: d.digest_seq,
                heads,
                overflow: d.overflow,
                content_hash: d.content_hash,
            },
        );
        Ok(())
    }

    /// Applies the delta that follows what the hub holds; anything else changes nothing.
    pub fn apply_delta(&mut self, d: &LiveHeadDelta) -> Result<(), LiveHeadError> {
        let Some(cur) = self.machines.get_mut(&d.node_id) else {
            return Err(LiveHeadError::Gap);
        };
        if (d.store_epoch, d.digest_seq) <= (cur.store_epoch, cur.digest_seq) {
            return Err(LiveHeadError::Stale);
        }
        if d.store_epoch != cur.store_epoch || d.digest_seq != cur.digest_seq + 1 {
            return Err(LiveHeadError::Gap);
        }
        validate_delta_entries(d)?;
        let mut heads = cur.heads.clone();
        for id in &d.removed_ids {
            heads.remove(id);
        }
        for head in &d.added_or_updated {
            heads.insert(head.thread_id.clone(), head.clone());
        }
        if heads.len() > MAX_LIVE_HEADS_PER_MACHINE {
            return Err(LiveHeadError::TooManyHeads);
        }
        if live_heads_hash(heads.values(), d.overflow) != d.content_hash {
            return Err(LiveHeadError::HashMismatch);
        }
        cur.heads = heads;
        cur.digest_seq = d.digest_seq;
        cur.overflow = d.overflow;
        cur.content_hash = d.content_hash;
        Ok(())
    }

    /// Applies one machine's deltas, oldest first, as one change: each is checked against the
    /// result of the ones before it, and the machine changes only when all of them apply. Deltas
    /// the hub already holds are skipped. Ok(true) when the held version moved, Ok(false) when
    /// every delta was already held; an error (another machine's delta, a gap, a hash mismatch)
    /// leaves the machine as it was.
    pub fn apply_deltas(&mut self, deltas: &[LiveHeadDelta]) -> Result<bool, LiveHeadError> {
        let Some(first) = deltas.first() else {
            return Ok(false);
        };
        let node = first.node_id.clone();
        let Some(cur) = self.machines.get(&node) else {
            return Err(LiveHeadError::Gap);
        };
        let mut staged = Self {
            machines: BTreeMap::from([(node.clone(), cur.clone())]),
            max_machines: 1,
        };
        let mut advanced = false;
        for delta in deltas {
            if delta.node_id != node {
                return Err(LiveHeadError::InvalidNode);
            }
            match staged.apply_delta(delta) {
                Ok(()) => advanced = true,
                Err(LiveHeadError::Stale) => {}
                Err(e) => return Err(e),
            }
        }
        if advanced && let Some(next) = staged.machines.remove(&node) {
            self.machines.insert(node, next);
        }
        Ok(advanced)
    }

    /// True unless the hub already holds `announced_hash` for the machine.
    pub fn needs_pull(&self, node_id: &str, announced_hash: &[u8; 32]) -> bool {
        self.machines
            .get(node_id)
            .is_none_or(|m| &m.content_hash != announced_hash)
    }

    /// Takes a machine's poke; true when the hub must pull its digest. A poke older than what the hub holds is
    /// ignored. A newer poke whose hash matches what the hub holds (the machine restarted with the same heads, or
    /// went A -> B -> A while the hub missed both changes) moves the held version up to the poke's, so the next
    /// delta follows on instead of reading as a gap.
    pub fn observe_poke(&mut self, poke: &LiveHeadPoke) -> bool {
        let Some(m) = self.machines.get_mut(&poke.node_id) else {
            return true;
        };
        let (held, announced) = (
            (m.store_epoch, m.digest_seq),
            (poke.store_epoch, poke.digest_seq),
        );
        if announced < held {
            return false;
        }
        if m.content_hash != poke.content_hash {
            return true;
        }
        m.store_epoch = poke.store_epoch;
        m.digest_seq = poke.digest_seq;
        false
    }

    /// Forgets a machine (it left the mesh); true when it was held.
    pub fn remove_machine(&mut self, node_id: &str) -> bool {
        self.machines.remove(node_id).is_some()
    }

    /// Every held head with its machine, machines by node id, heads by thread id.
    pub fn rows(&self) -> impl Iterator<Item = (&str, &LiveHead)> {
        self.machines
            .iter()
            .flat_map(|(node, m)| m.heads.values().map(move |h| (node.as_str(), h)))
    }
}

impl From<&LiveHead> for goat2_contracts::FleetLiveHead {
    fn from(h: &LiveHead) -> Self {
        Self {
            thread_id: h.thread_id.clone(),
            title_short: h.title_short.clone(),
            status: match h.status {
                LiveHeadStatus::NeedsYou => goat2_contracts::FleetLiveHeadStatus::NeedsYou,
                LiveHeadStatus::Running => goat2_contracts::FleetLiveHeadStatus::Running,
            },
            provider_instance_id: h.provider_instance_id.clone(),
            parent_thread_id: h.parent_thread_id.clone(),
            launched_by_node_id: h.launched_by_node_id.clone(),
            needs_you_kind: h.needs_you_kind.clone(),
            request_hash: h.request_hash.clone(),
            activity_bucket_30s: h.activity_bucket_30s,
            unread_attention: h.unread_attention,
        }
    }
}

impl MachineLiveHeads {
    /// The fleet feed's view of these heads (`FleetMachine.liveHeads`).
    pub fn to_fleet(&self) -> goat2_contracts::FleetLiveHeads {
        goat2_contracts::FleetLiveHeads {
            store_epoch: self.store_epoch,
            digest_seq: self.digest_seq,
            heads: self.heads.values().map(Into::into).collect(),
            overflow: self.overflow,
            content_hash: hex(&self.content_hash),
        }
    }
}

#[cfg(test)]
#[path = "live_heads_tests.rs"]
mod tests;
