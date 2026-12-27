//! This machine's paired phones (R-D phones slice 3b, docs/design/mesh-phones.md, owner-approved 2026-11-30): a phone
//! is a goat2 service client of this machine, never a mesh member. The list lives in "<data dir>/mesh/phones.json" and
//! is sent to the Pen node with service.clients on every registration of the goat2 service and on every change, so
//! the node admits exactly these phones' Noise keys.
//!
//! The file follows the S16 bindings rules: a file that does not parse is moved aside ("phones.json.unreadable-<unix
//! seconds>") and never overwritten; one that exists but cannot be read or moved aside leaves the store refusing new
//! phones. Adding a phone needs a durable write first (a phone that would vanish at a restart is not added). Removing
//! fails toward revoking (lane E): the phone leaves memory and the node's list at once, and a failed save is reported
//! after. The list's gen (service.clients needs a larger one each time) is kept in "phones.gen" and never below the
//! current time in milliseconds, so a moved-aside phones.json can never send a gen below one the node saw.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use goat2_contracts::{
    AUTH_STANDARD_CLIENT_SCOPES, MAX_PHONE_SCOPES, MAX_PHONES, PhoneInvite, PhoneInviteEndReason,
    PhonePairingOutcome, PhoneRow, PhoneTrustLevel, valid_scope,
};
use goat2_mesh::pen::{
    InviteSecret, OpError, PenChannel, Registration, invite_id, invite_psk, pair_link, pair_qr,
    pair_qr_direct, qr_direct_addrs,
};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

/// Default GOAT 1 owner scope list (`AuthStandardClientScopes`) granted to paired owner devices.
pub fn default_owner_scopes() -> Vec<String> {
    AUTH_STANDARD_CLIENT_SCOPES
        .iter()
        .map(|scope| (*scope).to_owned())
        .collect()
}

/// A paired phone's trust level as kept on disk: one this build knows, or one a newer host wrote.
/// An unknown level is kept as written, so a host rolled back to this build never drops or rewrites
/// the pairing, and it is never authorized: [Phones::session_grant], [Phones::lists] and
/// [Phones::connect] refuse it until a host that knows the level reads the file again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredTrustLevel {
    Known(PhoneTrustLevel),
    /// Written by a newer host (1..=64 bytes).
    Unknown(String),
}

impl Default for StoredTrustLevel {
    fn default() -> Self {
        Self::Known(PhoneTrustLevel::default())
    }
}

impl From<PhoneTrustLevel> for StoredTrustLevel {
    fn from(level: PhoneTrustLevel) -> Self {
        Self::Known(level)
    }
}

impl StoredTrustLevel {
    /// The level when this build knows it; `None` refuses the pairing (fail closed).
    pub fn known(&self) -> Option<PhoneTrustLevel> {
        match self {
            Self::Known(level) => Some(*level),
            Self::Unknown(_) => None,
        }
    }
}

impl Serialize for StoredTrustLevel {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Known(level) => level.serialize(s),
            Self::Unknown(raw) => s.serialize_str(raw),
        }
    }
}

impl<'de> Deserialize<'de> for StoredTrustLevel {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        match PhoneTrustLevel::deserialize(serde::de::value::StrDeserializer::<D::Error>::new(&raw))
        {
            Ok(level) => Ok(Self::Known(level)),
            Err(_) if (1..=64).contains(&raw.len()) => Ok(Self::Unknown(raw)),
            Err(_) => Err(serde::de::Error::custom("invalid phone trust level")),
        }
    }
}

/// One paired phone as kept on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredPhone {
    /// The Pen client list id (26 lowercase base32 characters, made by this host).
    pub id: String,
    /// The phone's Noise key, as Pen admits it (43 base64url characters).
    pub noise_pub: String,
    /// Optional immutable pinned Ed25519 approval signing key (43 base64url characters), bound
    /// during interactive pairing or LocalUiOnly Desktop confirmation and forwarded to Pen via
    /// `service.clients`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_pub: Option<String>,
    pub name: String,
    pub platform: String,
    pub paired_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<String>,
    /// Trust level assigned by this host. Legacy `phones.json` records default to `owner`.
    #[serde(default)]
    pub trust_level: StoredTrustLevel,
    /// Host-authoritative GOAT 1 scopes granted to this paired device.
    /// Legacy records omitting this field default to `AUTH_STANDARD_CLIENT_SCOPES`; an explicit
    /// empty list (`[]`) remains empty and grants zero scopes (fail-closed).
    #[serde(default = "default_owner_scopes")]
    pub scopes: Vec<String>,
    /// Fields a newer host wrote that this build does not read: kept so a save writes them back.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub newer_fields: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PhonesFile {
    phones: Vec<StoredPhone>,
    /// Removed phones the offline trust store has not tombstoned yet (neither its journal nor its
    /// database took them): saved with the removal itself, retried at load and with every removal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    offline_unrevoked: Vec<String>,
}

enum Store {
    /// Tests: memory only, every write succeeds.
    Memory,
    File {
        phones: PathBuf,
        gen_path: PathBuf,
    },
    /// The file exists but could not be read or moved aside: never overwritten, no phone added.
    Broken,
}

/// Why remove_phones reports a failure after revoking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RemoveError {
    #[error("the phones were removed, but the list could not be saved")]
    NotSaved,
    /// The phones left this host's list, but the Pen node did not take the smaller list yet (unreachable or
    /// refused): the host keeps sending it (lane E P2 on 9942f1b53cc). Until the node takes it, the host itself
    /// refuses the removed phones (slice 4's phone router checks its own list).
    #[error("the phones were removed here, but the Pen node did not take the change yet")]
    NotRevokedAtNode,
}

/// What this host needs from its Pen node to make a pairing QR (from the node's snapshot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInfo {
    pub channel: PenChannel,
    pub node_id: String,
    pub noise_pub: [u8; 32],
    /// The node's configured relays, in order (snapshot `relays`).
    pub relays: Vec<String>,
}

/// Why create_phone_invite cannot make an invite now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InviteError {
    #[error("this machine's Pen service is not running")]
    NotAvailable,
    #[error("this machine lists the most phones it can")]
    Full,
    #[error("none of this machine's relays is one a phone may dial")]
    NoRelay,
    /// GOAT2_PHONE_QR_DIRECT on: no relay a phone may dial and no private or Tailscale address either.
    #[error("this machine has no relay a phone may dial and no private or Tailscale address")]
    NoPath,
    #[error("the Pen node did not take the invite")]
    Node,
}

/// Why answer_phone_pairing was refused.
/// Outcome errors for `Phones::admit_account_phone_checked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AccountAdmitError {
    #[error("this machine lists the most phones it can")]
    Full,
    #[error("the phone could not be saved")]
    NotSaved,
    #[error("account or mesh changed before publishing phone grant")]
    EpochChanged,
    #[error("account or mesh changed and rolling back phones.json failed")]
    RollbackFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AnswerError {
    #[error("no such pairing waits")]
    NotFound,
    #[error("the pairing was answered already")]
    AlreadyAnswered,
    #[error("this machine lists the most phones it can")]
    Full,
    #[error("the phone could not be saved")]
    NotSaved,
    #[error("this machine's identity is not known yet")]
    NotAvailable,
}

/// A pairing waiting for the person, as the local UI shows it (phone_pairing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingView {
    pub pairing_id: String,
    pub invite_id: String,
    pub code: String,
    pub name: String,
    pub platform: String,
    pub expires_at: String,
}

/// What the local UI's phone feed hears besides the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingEvent {
    Started(PairingView),
    Ended {
        pairing_id: String,
        outcome: PhonePairingOutcome,
    },
    /// This machine's live invite stopped pairing (phone_invite_ended, #5642). Sent once per invite, after the Ended
    /// events of the pairings that were waiting on it.
    InviteEnded(InviteEnd),
}

/// How one of this machine's invites stopped pairing; the QR text never leaves [Phones::create_invite].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteEnd {
    pub invite_id: String,
    pub reason: PhoneInviteEndReason,
}

/// The answer a pairing's GET /api/pen/pair/result gives (v1 pairingFlow.ts:63-73 PairResponse).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Accepted {
        device_id: String,
    },
    /// 409 with this fixed reason: "declined", "expired" or "full".
    Refused(&'static str),
}

struct Pending {
    view: PairingView,
    noise_pub: String,
    sign_pub: Option<String>,
    replaces: Option<String>,
    started_at_ms: u64,
    decided: watch::Sender<Option<Decision>>,
}

/// Pending LocalUiOnly Desktop confirmation to pin an existing paired phone's Ed25519 approval
/// signing key without re-pairing (5m TTL, serialized against remove/re-pair).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingSignKeyBind {
    pub bind_id: String,
    pub phone_id: String,
    pub phone_name: String,
    pub noise_pub: String,
    pub sign_pub: String,
    pub pairing_gen: u64,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SignKeyBindError {
    #[error("phone is not listed or not an owner pairing")]
    NotListed,
    #[error("invalid approval signing key")]
    InvalidKey,
    #[error("approval signing key is already pinned to a different key")]
    AlreadyBound,
    #[error("no matching pending approval key bind")]
    NotFound,
    #[error("pending approval key bind expired or pairing changed")]
    ExpiredOrChanged,
    #[error("phone list could not be saved")]
    NotSaved,
}

const SIGN_KEY_BIND_TTL_MS: u64 = 5 * 60 * 1000;
const MAX_PENDING_SIGN_KEY_BINDS: usize = 8;

struct LiveInvite {
    id: String,
    expires_at_ms: u64,
    starts: usize,
}

struct AcceptedPairing {
    pairing_id: String,
    noise_pub: String,
    device_id: String,
    replaced: Vec<StoredPhone>,
}

#[derive(Default)]
struct PairingState {
    invite: Option<LiveInvite>,
    pending: BTreeMap<String, Pending>,
    /// The last pairings that ended (bounded): a second answer for one gets already_answered, not not_found.
    ended: std::collections::VecDeque<String>,
    /// Recent accepted pairings (bounded to [ENDED_KEPT]) so a phone-side cancel that races with
    /// desktop approval revokes the losing approval cleanly and restores any replaced phone (#6752).
    accepted_by_pairing: std::collections::VecDeque<AcceptedPairing>,
    /// Pairing ids whose phone cancelled while an approval was starting or in flight (#6752).
    cancelled_by_phone: std::collections::VecDeque<String>,
    /// `(pairing_id, noise_pub)` currently being processed by [Phones::answer] before commit.
    in_flight_answer: Option<(String, String)>,
    /// How recent invites ended, with the time they ended (at most [INVITE_ENDS_KEPT], none older than an invite's
    /// lifetime): a phone feed that fell behind sends them again, so no QR stays on screen for a dead invite.
    invite_ends: std::collections::VecDeque<(u64, InviteEnd)>,
}

impl PairingState {
    fn push_bounded<T>(queue: &mut std::collections::VecDeque<T>, item: T) {
        while queue.len() >= ENDED_KEPT {
            queue.pop_front();
        }
        queue.push_back(item);
    }
    /// Takes the live invite out when it is `invite` and records why it ended. None when `invite` is not live (it
    /// already ended), so every invite ends once.
    fn take_live_invite(
        &mut self,
        invite: &str,
        reason: PhoneInviteEndReason,
        now_ms: u64,
    ) -> Option<InviteEnd> {
        if self.invite.as_ref().is_none_or(|i| i.id != invite) {
            return None;
        }
        self.invite = None;
        let end = InviteEnd {
            invite_id: invite.to_owned(),
            reason,
        };
        self.invite_ends
            .retain(|(at, _)| now_ms.saturating_sub(*at) <= INVITE_LIFETIME_MS);
        while self.invite_ends.len() >= INVITE_ENDS_KEPT {
            self.invite_ends.pop_front();
        }
        self.invite_ends.push_back((now_ms, end.clone()));
        Some(end)
    }
}

/// Why start_pairing refused a pairing request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StartPairingError {
    #[error("the invite is not active")]
    Expired,
    /// Returned when the pending prompt queue is full, the invite's total pairing-start budget
    /// ([`MAX_INVITE_PAIRING_STARTS`]) is exhausted, or the same peer retries within
    /// [`PAIRING_REPLACE_COOLDOWN_MS`]. Maps to HTTP 429 Too Many Requests.
    #[error("too many pairing requests are already pending")]
    QueueFull,
}

/// Maximum number of concurrent pending pairing prompts kept in memory per host.
pub const MAX_PENDING_PAIRINGS: usize = 16;

/// Maximum total pairing starts accepted during one live invite's lifetime.
pub const MAX_INVITE_PAIRING_STARTS: usize = 24;

/// Minimum interval between consecutive pairing starts from the same `noise_pub` when replacing
/// an existing pending prompt.
pub const PAIRING_REPLACE_COOLDOWN_MS: u64 = 2_000;

/// How many ended pairing ids are remembered for already_answered.
const ENDED_KEPT: usize = 64;

/// How many invite ends a lagged phone feed can send again (phone_invite_ended).
const INVITE_ENDS_KEPT: usize = 64;

/// An invite lives 2 minutes (tight short-lived pairing window, well below Pen's 10-minute cap).
const INVITE_LIFETIME_MS: u64 = 2 * 60_000;

/// The relays a phone of this channel may dial (pen/internal/relays, R-A): one URL per line, "#" starts a comment
/// anywhere on the line, blank lines skipped, whitespace (CR included) trimmed.
pub fn allowed_relays(channel: PenChannel) -> Vec<String> {
    let text = match channel {
        PenChannel::Release => include_str!("../../../pen/internal/relays/release.txt"),
        PenChannel::Dev => include_str!("../../../pen/internal/relays/dev.txt"),
    };
    parse_relays(text)
}

fn parse_relays(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A relay's host as both lists compare it: lowercase, without the scheme and :443.
fn relay_host(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("wss://"))?;
    let host = rest.strip_suffix(":443").unwrap_or(rest);
    (!host.is_empty() && !host.contains(['/', '@', ':', '?'])).then(|| host.to_owned())
}

/// 26 lowercase base32 characters from 16 random bytes (a phone id or a pairing id).
fn random_id() -> String {
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    const A: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(26);
    let (mut bits, mut n) = (0u32, 0u32);
    for byte in b {
        bits = (bits << 8) | u32::from(byte);
        n += 8;
        while n >= 5 {
            n -= 5;
            out.push(A[((bits >> n) & 31) as usize] as char);
        }
    }
    out.push(A[((bits << (5 - n)) & 31) as usize] as char);
    out
}

fn rfc3339_ms(ms: u64) -> String {
    goat2_engine_api::rfc3339_ms(i64::try_from(ms).unwrap_or(i64::MAX))
}

/// Called with the ids of the listed phones, or None while the list says nothing about removed ones.
pub type ListChange = Box<dyn Fn(Option<&std::collections::BTreeSet<String>>) + Send + Sync>;

/// Minimum interval between disk writes to persist `lastSeenAt` for repeated connects from the
/// same phone (final disconnects flush promptly so `phones.json` stays current).
const LAST_SEEN_PERSIST_INTERVAL: Duration = Duration::from_secs(60);

/// Coordinated throttled disk persistence state for `lastSeenAt` updates.
/// Lock order: NEVER acquire `list` or `connected` while holding `last_seen_persist`.
#[derive(Default)]
struct LastSeenPersist {
    last_persisted: BTreeMap<String, tokio::time::Instant>,
    dirty_phones: BTreeSet<String>,
    flush_at: Option<tokio::time::Instant>,
    worker_running: bool,
    #[cfg(test)]
    flush_count: u64,
}

/// This machine's phones: the store, the feed the local UI subscribes to, and the current Pen registration.
pub struct Phones {
    store: Store,
    list: Mutex<Vec<StoredPhone>>,
    /// Active phone router WebSocket connection count per phone id (always locked after `list`).
    connected: Mutex<BTreeMap<String, usize>>,
    last_gen: Mutex<u64>,
    feed: watch::Sender<Vec<PhoneRow>>,
    /// Incremented whenever the listed `(id, noise_pub)` set changes (removal or replacement),
    /// so open phone streams immediately notice revocation without waking on connect/disconnect.
    list_rev: watch::Sender<u64>,
    registration: Mutex<Option<Arc<Registration>>>,
    /// One list change (memory, node, disk) at a time.
    change: tokio::sync::Mutex<()>,
    node: Mutex<Option<NodeInfo>>,
    pairing: Mutex<PairingState>,
    events: broadcast::Sender<PairingEvent>,
    /// A list send the node did not take: resent until it does (one retry task at a time).
    resending: std::sync::atomic::AtomicBool,
    /// A list the node did not take asks the Pen service for a new registration (a broken one stays broken; a new
    /// one starts with no clients and gets the list in attach): review of 9942f1b53cc, finding 1b.
    rejoin: tokio::sync::Notify,
    /// GOAT2_PHONE_QR_DIRECT: pairing QRs carry this machine's private and Tailscale addresses (Pen v1.7 "Pairing QR"
    /// version 2), so a phone pairs without a relay. On by default since TestFlight 29938981 (built from goat2
    /// 8112ebb6711c, which dials QR addresses) shipped; 0, false or off turns it off for phones older than that build,
    /// which refuse a version 2 QR as an unknown version.
    qr_direct: std::sync::atomic::AtomicBool,
    /// The list in memory is this machine's own list of phones: read from phones.json, saved since, or a first start
    /// with no list. Only such a list is vouched for at the node (service.clients.vouch, Pen v1.8), which then tells a
    /// phone the list does not name that it is no longer listed (GOAT 1 #3472/#3473). An unreadable or moved-aside
    /// phones.json is not (the phones it named were never removed), until this host saves a list itself.
    own_list: std::sync::atomic::AtomicBool,
    /// Told after every change of the list ([Self::on_list_change]).
    list_change: std::sync::OnceLock<ListChange>,
    /// Guards mesh/phones.room-revocations.json (phones_room_revocations.rs).
    room_revocations: Mutex<()>,
    /// Revocations the journal file could not hold, retried like the journal until Pen takes them.
    room_unjournaled: Mutex<room_revocations::RoomRevocations>,
    /// One journal replay to Pen at a time.
    room_flush: tokio::sync::Mutex<()>,
    /// A background replay task is running.
    room_rotating: std::sync::atomic::AtomicBool,
    /// Pending LocalUiOnly Desktop confirmations for first-time approval signPub pinning on
    /// already-paired phones (eliminating silent TOFU first-bind race).
    sign_key_binds: Mutex<BTreeMap<String, PendingSignKeyBind>>,
    /// The check with six digits. None on a host that does not serve it.
    machine_checks: std::sync::OnceLock<crate::machine_check::MachineChecks>,
    /// Removed phones the offline trust store took neither in its journal nor its database; retried
    /// with every later removal (offline_trust/tombstone.rs).
    offline_unrevoked: Mutex<Vec<String>>,
    /// Throttled persistence for `lastSeenAt` updates from `connect`/`disconnect`.
    last_seen_persist: Mutex<LastSeenPersist>,
    last_seen_wake: tokio::sync::Notify,
    #[cfg(test)]
    last_seen_flushed: tokio::sync::Notify,
}

/// RAII guard for one open phone WebSocket stream: marks the phone connected and updates
/// `last_seen_at` on creation, and decrements the count and refreshes `last_seen_at` on drop.
pub struct PhoneConnectionGuard {
    phones: Arc<Phones>,
    phone_id: String,
}

impl Drop for PhoneConnectionGuard {
    fn drop(&mut self) {
        self.phones.disconnect(&self.phone_id);
    }
}

/// A service.invite op under way: dropped before an answer settled it (an error without an answer, or the caller's
/// future dropped while the op was out), it fails closed through [Phones::invite_outcome_unknown].
struct InviteInFlight {
    phones: Arc<Phones>,
    settled: bool,
}

impl Drop for InviteInFlight {
    fn drop(&mut self) {
        if !self.settled {
            self.phones.invite_outcome_unknown();
        }
    }
}

fn rows(list: &[StoredPhone], connected: &BTreeMap<String, usize>) -> Vec<PhoneRow> {
    let mut rows: Vec<PhoneRow> = list
        .iter()
        .map(|p| PhoneRow {
            id: p.id.clone(),
            name: p.name.clone(),
            platform: p.platform.clone(),
            paired_at: p.paired_at.clone(),
            last_seen_at: p.last_seen_at.clone(),
            connected: connected.get(&p.id).copied().unwrap_or(0) > 0,
        })
        .collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    rows
}

/// GOAT2_PHONE_QR_DIRECT: on unless it reads 0, false or off (any case, trimmed), as GOAT2_SOFT_DELETE_RECEIPTS reads its
/// opt-out; unset is on.
fn qr_direct_from_env() -> bool {
    qr_direct_setting(std::env::var("GOAT2_PHONE_QR_DIRECT").ok().as_deref())
}

/// The switch's value from its text (None: unset).
fn qr_direct_setting(value: Option<&str>) -> bool {
    value.is_none_or(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Whether a paired phone with this grant ([Phones::session_grant]) may act for the person on this machine.
pub fn may_operate(trust: &PhoneTrustLevel, scopes: &[String]) -> bool {
    *trust == PhoneTrustLevel::Owner && scopes.iter().any(|s| s == "orchestration:operate")
}

impl Phones {
    /// Reads "<data dir>/mesh/phones.json" (see the module doc for an unreadable file).
    pub fn load(data_dir: &Path) -> Self {
        let dir = data_dir.join("mesh");
        let path = dir.join("phones.json");
        let gen_path = dir.join("phones.gen");
        // a list written by an older build may be 0644: the phones' keys are owner-only from here on
        owner_only(&path);
        owner_only(&gen_path);
        let mut offline_unrevoked = Vec::new();
        let (list, store) = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<PhonesFile>(&bytes) {
                Ok(file)
                    if file.phones.len() <= MAX_PHONES && file.phones.iter().all(valid_stored) =>
                {
                    offline_unrevoked = file.offline_unrevoked;
                    (
                        file.phones,
                        Store::File {
                            phones: path,
                            gen_path,
                        },
                    )
                }
                _ => {
                    let aside = path.with_file_name(format!("phones.json.unreadable-{}", now_ms()));
                    match std::fs::rename(&path, &aside) {
                        Ok(()) => {
                            owner_only(&aside);
                            tracing::warn!(aside = %aside.display(), "the phone list did not parse; moved aside, starting with no phones");
                            (
                                Vec::new(),
                                Store::File {
                                    phones: path,
                                    gen_path,
                                },
                            )
                        }
                        Err(e) => {
                            tracing::warn!(%e, "the phone list did not parse and could not be moved aside; no phone is added until it can be");
                            (Vec::new(), Store::Broken)
                        }
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
                Vec::new(),
                Store::File {
                    phones: path,
                    gen_path,
                },
            ),
            Err(e) => {
                tracing::warn!(%e, "the phone list could not be read; no phone is added until it can be");
                (Vec::new(), Store::Broken)
            }
        };
        // A moved-aside list stays the reason for an empty one across restarts until this host saves phones.json.
        let own_list = match &store {
            Store::File { phones, .. } => phones.exists() || !moved_aside_in(&dir),
            Store::Memory | Store::Broken => false,
        };
        let last_gen = match &store {
            Store::File { gen_path, .. } => std::fs::read_to_string(gen_path)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0),
            _ => 0,
        };
        let phones = Self::with(store, list, last_gen);
        phones
            .own_list
            .store(own_list, std::sync::atomic::Ordering::SeqCst);
        for id in phones.offline_marker_ids() {
            if !offline_unrevoked.contains(&id) {
                offline_unrevoked.push(id);
            }
        }
        if !offline_unrevoked.is_empty() {
            *phones
                .offline_unrevoked
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = offline_unrevoked;
            if phones.tombstone_offline_trust_with_retry(Vec::new(), now_ms())
                && let Err(e) = phones.save()
            {
                tracing::warn!(%e, "phones.json still names offline revocations that have landed; they are applied again harmlessly");
            }
        }
        phones
    }

    /// A list kept in memory only (tests).
    pub fn in_memory() -> Self {
        let phones = Self::with(Store::Memory, Vec::new(), 0);
        phones
            .own_list
            .store(true, std::sync::atomic::Ordering::SeqCst);
        phones
    }

    fn with(store: Store, list: Vec<StoredPhone>, last_gen: u64) -> Self {
        let connected = BTreeMap::new();
        let (feed, _) = watch::channel(rows(&list, &connected));
        let (list_rev, _) = watch::channel(0u64);
        Self {
            store,
            list: Mutex::new(list),
            connected: Mutex::new(connected),
            last_gen: Mutex::new(last_gen),
            feed,
            list_rev,
            list_change: std::sync::OnceLock::new(),
            registration: Mutex::new(None),
            change: tokio::sync::Mutex::new(()),
            node: Mutex::new(None),
            pairing: Mutex::new(PairingState::default()),
            events: broadcast::channel(64).0,
            resending: std::sync::atomic::AtomicBool::new(false),
            rejoin: tokio::sync::Notify::new(),
            qr_direct: std::sync::atomic::AtomicBool::new(qr_direct_from_env()),
            own_list: std::sync::atomic::AtomicBool::new(false),
            room_revocations: Mutex::new(()),
            room_unjournaled: Mutex::new(Default::default()),
            room_flush: tokio::sync::Mutex::new(()),
            room_rotating: std::sync::atomic::AtomicBool::new(false),
            sign_key_binds: Mutex::new(BTreeMap::new()),
            machine_checks: std::sync::OnceLock::new(),
            offline_unrevoked: Mutex::new(Vec::new()),
            last_seen_persist: Mutex::new(LastSeenPersist::default()),
            last_seen_wake: tokio::sync::Notify::new(),
            #[cfg(test)]
            last_seen_flushed: tokio::sync::Notify::new(),
        }
    }

    /// Whether pairing QRs carry this machine's direct addresses (GOAT2_PHONE_QR_DIRECT).
    pub fn qr_direct(&self) -> bool {
        self.qr_direct.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Turns direct addresses in pairing QRs on or off (the host's own setting and tests; the env sets the default).
    pub fn set_qr_direct(&self, on: bool) {
        self.qr_direct
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Resolves when a list send failed: the Pen service ends its run and registers again.
    pub async fn rejoin_wanted(&self) {
        self.rejoin.notified().await
    }

    /// The phone list as the local UI sees it (subscribe_phones), now and on every change.
    pub fn subscribe(&self) -> watch::Receiver<Vec<PhoneRow>> {
        self.feed.subscribe()
    }

    /// Fires whenever the listed `(id, noise_pub)` set changes (removal or replacement), so open
    /// phone router streams can terminate immediately when their phone is revoked.
    pub fn watch_membership(&self) -> watch::Receiver<u64> {
        self.list_rev.subscribe()
    }

    /// Marks one open stream for a listed `(id, noise_pub)` phone, recording `last_seen_at` and
    /// returning a RAII guard that updates `connected` and `last_seen_at` on drop. Returns `None`
    /// if the phone is not currently listed.
    pub fn connect(self: &Arc<Self>, id: &str, noise_pub: &str) -> Option<PhoneConnectionGuard> {
        let snapshot = {
            let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let phone = list.iter_mut().find(|p| {
                p.id == id && p.noise_pub == noise_pub && p.trust_level.known().is_some()
            })?;
            phone.last_seen_at = Some(rfc3339_ms(now_ms()));
            let mut connected = self.connected.lock().unwrap_or_else(|p| p.into_inner());
            *connected.entry(id.to_owned()).or_insert(0) += 1;
            rows(&list, &connected)
        };
        self.feed.send_replace(snapshot);
        self.schedule_last_seen_persist(id, false);
        Some(PhoneConnectionGuard {
            phones: self.clone(),
            phone_id: id.to_owned(),
        })
    }

    fn disconnect(self: &Arc<Self>, id: &str) {
        let (snapshot, final_close) = {
            let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let mut connected = self.connected.lock().unwrap_or_else(|p| p.into_inner());
            let final_close = match connected.get_mut(id) {
                Some(count) if *count <= 1 => {
                    connected.remove(id);
                    true
                }
                Some(count) => {
                    *count -= 1;
                    false
                }
                None => true,
            };
            let snapshot = if let Some(phone) = list.iter_mut().find(|p| p.id == id) {
                phone.last_seen_at = Some(rfc3339_ms(now_ms()));
                Some(rows(&list, &connected))
            } else {
                None
            };
            (snapshot, final_close)
        };
        if let Some(snapshot) = snapshot {
            self.feed.send_replace(snapshot);
            self.schedule_last_seen_persist(id, final_close);
        }
    }

    /// Schedules throttled persistence of `lastSeenAt` to `phones.json` without blocking the caller.
    /// Repeated connects from the same phone coalesce to at most one write per
    /// [`LAST_SEEN_PERSIST_INTERVAL`] (60s); a final disconnect (`immediate = true`) flushes promptly.
    /// Never runs when `own_list` is false (e.g. after an unreadable `phones.json` was moved aside).
    fn schedule_last_seen_persist(self: &Arc<Self>, id: &str, immediate: bool) {
        if !matches!(self.store, Store::File { .. })
            || !self.own_list.load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let now = tokio::time::Instant::now();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let spawn = {
                let mut state = self
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                state.dirty_phones.insert(id.to_owned());
                let target = if immediate {
                    now
                } else {
                    match state.last_persisted.get(id) {
                        Some(&prev)
                            if now.saturating_duration_since(prev) < LAST_SEEN_PERSIST_INTERVAL =>
                        {
                            prev + LAST_SEEN_PERSIST_INTERVAL
                        }
                        _ => now,
                    }
                };
                state.flush_at = Some(state.flush_at.map_or(target, |cur| cur.min(target)));
                if state.worker_running {
                    false
                } else {
                    state.worker_running = true;
                    true
                }
            };
            if spawn {
                let weak = Arc::downgrade(self);
                handle.spawn(async move {
                    Phones::run_last_seen_flusher(weak).await;
                });
            }
            self.last_seen_wake.notify_one();
            return;
        }
        // Outside a Tokio runtime (synchronous unit tests): best-effort throttled persist without
        // blocking on `change` or setting `worker_running`.
        let due = {
            let state = self
                .last_seen_persist
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            immediate
                || state.last_persisted.get(id).is_none_or(|&prev| {
                    now.saturating_duration_since(prev) >= LAST_SEEN_PERSIST_INTERVAL
                })
        };
        if !due {
            return;
        }
        let Ok(_change) = self.change.try_lock() else {
            return;
        };
        if !self.own_list.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Err(e) = self.save() {
            tracing::warn!(%e, "phone lastSeenAt could not be saved");
        }
        let live_ids: BTreeSet<String> = self
            .list
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|p| p.id.clone())
            .collect();
        let mut state = self
            .last_seen_persist
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state.last_persisted.retain(|k, _| live_ids.contains(k));
        if live_ids.contains(id) {
            state.last_persisted.insert(id.to_owned(), now);
        }
    }

    async fn run_last_seen_flusher(weak: std::sync::Weak<Self>) {
        loop {
            let Some(phones) = weak.upgrade() else {
                return;
            };
            let wait_until = {
                let mut state = phones
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if !phones.own_list.load(std::sync::atomic::Ordering::SeqCst) {
                    state.dirty_phones.clear();
                    state.flush_at = None;
                    state.worker_running = false;
                    return;
                }
                match state.flush_at {
                    None => {
                        state.worker_running = false;
                        return;
                    }
                    Some(deadline) => {
                        let now = tokio::time::Instant::now();
                        if now < deadline { Some(deadline) } else { None }
                    }
                }
            };
            if let Some(deadline) = wait_until {
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => {}
                    () = phones.last_seen_wake.notified() => {}
                }
                continue;
            }
            // Serialize disk writes with pairing/revocation mutations under `change`.
            let _change = phones.change.lock().await;
            if !phones.own_list.load(std::sync::atomic::Ordering::SeqCst) {
                let mut state = phones
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                state.dirty_phones.clear();
                state.flush_at = None;
                continue;
            }
            // Atomically claim the dirty batch BEFORE `save()` snapshots `self.list` so any
            // connect/disconnect arriving while `fsync` is in flight schedules a follow-up write.
            let flushed_ids = {
                let mut state = phones
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if state.dirty_phones.is_empty() {
                    state.flush_at = None;
                    continue;
                }
                state.flush_at = None;
                std::mem::take(&mut state.dirty_phones)
            };
            let save_phones = Arc::clone(&phones);
            match tokio::task::spawn_blocking(move || save_phones.save()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(%e, "phone lastSeenAt could not be saved"),
                Err(e) => tracing::warn!(%e, "phone lastSeenAt save task failed"),
            }
            // Lock order: read live ids from `list` BEFORE locking `last_seen_persist`.
            let live_ids: BTreeSet<String> = phones
                .list
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .map(|p| p.id.clone())
                .collect();
            let finished_at = tokio::time::Instant::now();
            {
                let mut state = phones
                    .last_seen_persist
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                state.last_persisted.retain(|id, _| live_ids.contains(id));
                for id in flushed_ids {
                    if live_ids.contains(&id) {
                        state.last_persisted.insert(id, finished_at);
                    }
                }
                #[cfg(test)]
                {
                    state.flush_count += 1;
                }
            }
            #[cfg(test)]
            phones.last_seen_flushed.notify_waiters();
        }
    }

    /// Tests: current number of completed background `lastSeenAt` flushes.
    #[cfg(test)]
    fn last_seen_flush_count(&self) -> u64 {
        self.last_seen_persist
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .flush_count
    }

    /// Tests: waits until at least one background `lastSeenAt` flush completes beyond `prev`.
    #[cfg(test)]
    async fn wait_last_seen_flush_after(&self, prev: u64) -> u64 {
        loop {
            let notified = self.last_seen_flushed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let cur = self.last_seen_flush_count();
            if cur > prev {
                return cur;
            }
            notified.await;
        }
    }

    pub fn rows(&self) -> Vec<PhoneRow> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        let connected = self.connected.lock().unwrap_or_else(|p| p.into_inner());
        rows(&list, &connected)
    }

    /// The next gen: above every gen sent before and never below the time in milliseconds; kept on disk.
    fn next_gen(&self) -> u64 {
        let mut last = self.last_gen.lock().unwrap_or_else(|p| p.into_inner());
        let next = (*last + 1).max(now_ms()).min((1 << 53) - 1);
        *last = next;
        if let Store::File { gen_path, .. } = &self.store
            && let Err(e) = write_atomic(gen_path, next.to_string().as_bytes())
        {
            tracing::warn!(%e, "the phone list gen could not be saved (the time floor keeps it rising)");
        }
        next
    }

    fn client_entries(&self) -> Vec<goat2_mesh::pen::ServiceClientEntry> {
        // Every row, unknown trust levels included: the node keeps admitting the phone's Noise key (a
        // vouched list that dropped it would tell the phone it is no longer paired), and this host refuses
        // the delivery itself ([Phones::lists]). Forward pinned `sign_pub` so Pen holds the authoritative
        // approval signer pin per phone.
        self.list
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|p| goat2_mesh::pen::ServiceClientEntry {
                id: p.id.clone(),
                noise_pub: p.noise_pub.clone(),
                sign_pub: p.sign_pub.clone(),
            })
            .collect()
    }

    /// Sends the current list to the node, when a registration is attached. True when the node took it (or no
    /// registration exists: the next one gets the list in attach). A list that is this machine's own is then vouched
    /// for (Pen v1.8): the node tells a phone it does not name that it is no longer listed, which the phone acts on
    /// (GOAT 1 #3472/#3473). Any other list stays unvouched, so the node refuses its phones with the plain 4401 they
    /// recheck (#3584). A node older than 1.8 refuses the vouch and changes nothing.
    async fn send(&self) -> bool {
        let registration = self
            .registration
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(registration) = registration else {
            return true;
        };
        let generation = self.next_gen();
        match registration
            .set_clients_with_pins(generation, &self.client_entries())
            .await
        {
            Ok(()) => {
                if !self.own_list.load(std::sync::atomic::Ordering::SeqCst) {
                    return true;
                }
                // The list was taken either way. Without the vouch the node gives the plain 4401, as before v1.8; a vouch
                // left unanswered marks the registration broken, and the next op on it registers again.
                match registration.vouch_clients(generation).await {
                    Ok(()) | Err(OpError::Refused) => {}
                    Err(e) => {
                        tracing::warn!(%e, "the Pen node did not answer the phone list's vouch")
                    }
                }
                true
            }
            Err(e) => {
                tracing::warn!(%e, "the phone list did not reach the Pen node; registering again and sending it again");
                self.rejoin.notify_one();
                false
            }
        }
    }

    /// Keeps sending the list while the node does not take it and a registration exists (1 s, doubling to 30 s);
    /// a new registration gets it in attach anyway.
    fn resend_later(self: &Arc<Self>) {
        use std::sync::atomic::Ordering;
        if self.resending.swap(true, Ordering::SeqCst) {
            return;
        }
        let phones = self.clone();
        tokio::spawn(async move {
            let mut wait = std::time::Duration::from_secs(1);
            loop {
                tokio::time::sleep(wait).await;
                let _change = phones.change.lock().await;
                if phones.send().await {
                    break;
                }
                wait = (wait * 2).min(std::time::Duration::from_secs(30));
            }
            phones.resending.store(false, Ordering::SeqCst);
        });
    }

    /// A new registration of the goat2 service: it starts with an empty list, so the current one goes out at once.
    pub async fn attach(self: &Arc<Self>, registration: Arc<Registration>) {
        let _change = self.change.lock().await;
        *self.registration.lock().unwrap_or_else(|p| p.into_inner()) = Some(registration);
        if !self.send().await {
            self.resend_later();
        }
        // Pen is up: replay removals whose account room key rotation it has not taken yet.
        self.flush_room_revocations_later();
    }

    /// The registration ended (its run returned or was aborted): its invite and waiting pairings end with it.
    pub fn detach(&self) {
        *self.registration.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *self.node.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let (ended, invite_end): (Vec<String>, Option<InviteEnd>) = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let live = state.invite.as_ref().map(|i| i.id.clone());
            let invite_end = live.and_then(|live| {
                state.take_live_invite(&live, PhoneInviteEndReason::Ended, now_ms())
            });
            (state.pending.keys().cloned().collect(), invite_end)
        };
        for id in ended {
            self.end(
                &id,
                Decision::Refused("expired"),
                PhonePairingOutcome::Expired,
            );
        }
        if let Some(end) = invite_end {
            self.announce_invite_end(end);
        }
    }

    /// The node as its latest snapshot shows it (the Pen service sets it on every snapshot).
    pub fn set_node(&self, node: Option<NodeInfo>) {
        *self.node.lock().unwrap_or_else(|p| p.into_inner()) = node;
    }

    /// Tests: the node as the Pen service last set it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn node_for_test(&self) -> Option<NodeInfo> {
        self.node.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Tests: an invite of this id is this machine's live one (as create_invite leaves it), with no Pen node.
    #[cfg(any(test, feature = "test-support"))]
    pub fn live_invite_for_test(&self, id: &str) {
        self.pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .invite = Some(LiveInvite {
            id: id.to_owned(),
            expires_at_ms: now_ms() + INVITE_LIFETIME_MS,
            starts: 0,
        });
    }

    /// Installs the one listener for changes of the list, and calls it once with the list as it is now. It runs before
    /// the change is reported as done, so a removed phone's secrets are blocked by then.
    pub fn on_list_change(&self, listener: ListChange) {
        if self.list_change.set(listener).is_ok() {
            self.tell_list_change();
        }
    }

    fn tell_list_change(&self) {
        let Some(listener) = self.list_change.get() else {
            return;
        };
        if !self.own_list.load(std::sync::atomic::Ordering::SeqCst) {
            return listener(None);
        }
        let ids = {
            let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            list.iter().map(|phone| phone.id.clone()).collect()
        };
        listener(Some(&ids));
    }

    fn list_changed(&self) {
        self.list_rev.send_modify(|n| *n = n.wrapping_add(1));
        self.tell_list_change();
    }

    /// Returns the live trust level and host-authoritative scopes for `(id, noise_pub)`, or `None`
    /// if the device is not currently listed (unpaired or revoked).
    pub fn session_grant(
        &self,
        id: &str,
        noise_pub: &str,
    ) -> Option<(PhoneTrustLevel, Vec<String>)> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter()
            .find(|p| p.id == id && p.noise_pub == noise_pub)
            .and_then(|p| Some((p.trust_level.known()?, p.scopes.clone())))
    }

    /// Tests: insert a paired phone directly in memory without a Pen pairing handshake.
    #[cfg(any(test, feature = "test-support"))]
    pub fn add_phone_for_test(&self, id: &str, noise_pub: &str) {
        self.add_phone_with_grant_for_test(
            id,
            noise_pub,
            PhoneTrustLevel::Owner,
            default_owner_scopes(),
        );
    }

    /// Tests: insert a paired phone with an explicit trust level and scope list.
    #[cfg(any(test, feature = "test-support"))]
    pub fn add_phone_with_grant_for_test(
        &self,
        id: &str,
        noise_pub: &str,
        trust_level: PhoneTrustLevel,
        scopes: Vec<String>,
    ) {
        let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.retain(|p| p.id != id);
        list.push(StoredPhone {
            id: id.to_owned(),
            noise_pub: noise_pub.to_owned(),
            sign_pub: None,
            name: "Test Phone".to_owned(),
            platform: "ios".to_owned(),
            paired_at: rfc3339_ms(now_ms()),
            last_seen_at: None,
            trust_level: trust_level.into(),
            scopes,
            newer_fields: serde_json::Map::new(),
        });
        drop(list);
        self.list_changed();
        self.feed.send_replace(self.rows());
    }

    /// remove_phones: the listed phones leave memory and the node's list at once (its sessions close), then the list
    /// is saved; ids not listed are ignored. Fails toward revoking: a node that did not take the list is reported
    /// (and the list is sent again until it does), then a save failure.
    pub async fn remove(self: &Arc<Self>, ids: &[String]) -> Result<(), RemoveError> {
        let _change = self.change.lock().await;
        let removed_at = now_ms();
        let (revoked, removed_ids): (room_revocations::RoomRevocations, Vec<String>) = {
            let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let listed = || list.iter().filter(|p| ids.contains(&p.id));
            (
                listed()
                    .map(|p| (p.noise_pub.clone(), removed_at))
                    .collect(),
                listed().map(|p| p.id.clone()).collect(),
            )
        };
        // Journal first (phones_room_revocations.rs): a crash after the list changed never loses the
        // mesh-wide account room key rotation. A journal that cannot be written does not hold the
        // removal back: the revocations are retried from memory and the removal reports NotSaved.
        let journaled = revoked.is_empty()
            || {
                let res = self.journal_room_revocations(&revoked);
                if let Err(e) = &res {
                    tracing::warn!(%e, "removed phones could not be journaled for the account room key rotation");
                }
                res.is_ok()
            };
        // The offline trust store refuses the removed phones from here on (offline_trust/tombstone.rs):
        // their queued envelopes and uplink keys are wiped before the list changes.
        let tombstoned = self.tombstone_offline_trust_with_retry(removed_ids, removed_at);
        let removed = {
            let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let before = list.len();
            list.retain(|p| !ids.contains(&p.id));
            before != list.len()
        };
        if removed {
            let mut binds = self
                .sign_key_binds
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            binds.retain(|_, b| !ids.contains(&b.phone_id));
            drop(binds);
            self.flush_room_revocations_later();
        }
        if !removed {
            // nothing left to drop here; still say so while the node has not taken the last list
            // or an earlier removal's offline revocation has not landed
            if !tombstoned {
                return Err(RemoveError::NotSaved);
            }
            return if self.resending.load(std::sync::atomic::Ordering::SeqCst) {
                Err(RemoveError::NotRevokedAtNode)
            } else {
                Ok(())
            };
        }
        self.list_changed();
        self.feed.send_replace(self.rows());
        let at_node = self.send().await;
        let saved = self.save().map_err(|e| {
            tracing::warn!(%e, "removed phones could not be saved; they stay removed until a restart reads the old list");
        });
        if !at_node {
            self.resend_later();
            return Err(RemoveError::NotRevokedAtNode);
        }
        if !journaled || !tombstoned {
            return Err(RemoveError::NotSaved);
        }
        saved.map_err(|()| RemoveError::NotSaved)
    }

    /// When a listed phone was paired here (RFC 3339): Pen refuses it the account room key only for
    /// a mesh-wide revocation at or after this time, so a removed phone that was paired again is served.
    pub fn paired_at(&self, id: &str, noise_pub: &str) -> Option<String> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter()
            .find(|p| p.id == id && p.noise_pub == noise_pub)
            .map(|p| p.paired_at.clone())
    }

    /// Pinned Ed25519 approval signing key for a listed phone, if bound.
    pub fn sign_pub_for(&self, id: &str, noise_pub: &str) -> Option<String> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter()
            .find(|p| p.id == id && p.noise_pub == noise_pub)
            .and_then(|p| p.sign_pub.clone())
    }

    /// The name of a phone that is still listed.
    pub fn name_for(&self, id: &str, noise_pub: &str) -> Option<String> {
        let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
        list.iter()
            .find(|p| p.id == id && p.noise_pub == noise_pub)
            .map(|p| p.name.clone())
    }

    /// Lets phones check this machine with six digits. False: that was set already.
    pub fn serve_machine_checks(&self, checks: crate::machine_check::MachineChecks) -> bool {
        self.machine_checks.set(checks).is_ok()
    }

    pub fn machine_checks(&self) -> Option<&crate::machine_check::MachineChecks> {
        self.machine_checks.get()
    }

    /// Current phone-list generation counter (used to bind pending sign-key confirmations).
    pub fn current_pairing_gen(&self) -> u64 {
        *self.last_gen.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Queues a LocalUiOnly Desktop confirmation to pin `sign_pub` on an existing owner phone
    /// (eliminating silent TOFU first-bind substitution). Never auto-binds silently.
    pub fn request_sign_key_bind(
        &self,
        phone_id: &str,
        noise_pub: &str,
        sign_pub: String,
    ) -> Result<PendingSignKeyBind, SignKeyBindError> {
        if goat2_mesh::pen::decode_key32(&sign_pub).is_none() {
            return Err(SignKeyBindError::InvalidKey);
        }
        let now = now_ms();
        let phone_name = {
            let list = self.list.lock().unwrap_or_else(|p| p.into_inner());
            let phone = list
                .iter()
                .find(|p| {
                    p.id == phone_id
                        && p.noise_pub == noise_pub
                        && p.trust_level.known() == Some(PhoneTrustLevel::Owner)
                })
                .ok_or(SignKeyBindError::NotListed)?;
            if let Some(existing) = &phone.sign_pub {
                if existing != &sign_pub {
                    return Err(SignKeyBindError::AlreadyBound);
                }
                return Ok(PendingSignKeyBind {
                    bind_id: String::new(),
                    phone_id: phone.id.clone(),
                    phone_name: phone.name.clone(),
                    noise_pub: phone.noise_pub.clone(),
                    sign_pub,
                    pairing_gen: self.current_pairing_gen(),
                    created_at_ms: now,
                    expires_at_ms: now,
                });
            }
            phone.name.clone()
        };
        let pairing_gen = self.current_pairing_gen();
        let mut binds = self
            .sign_key_binds
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        binds.retain(|_, b| b.expires_at_ms > now);
        // Replace any prior pending bind for this same phone_id.
        binds.retain(|_, b| b.phone_id != phone_id);
        if binds.len() >= MAX_PENDING_SIGN_KEY_BINDS {
            let oldest = binds
                .iter()
                .min_by_key(|(_, b)| b.created_at_ms)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                binds.remove(&k);
            }
        }
        let entry = PendingSignKeyBind {
            bind_id: random_id(),
            phone_id: phone_id.to_owned(),
            phone_name,
            noise_pub: noise_pub.to_owned(),
            sign_pub,
            pairing_gen,
            created_at_ms: now,
            expires_at_ms: now.saturating_add(SIGN_KEY_BIND_TTL_MS),
        };
        binds.insert(entry.bind_id.clone(), entry.clone());
        Ok(entry)
    }

    /// Lists non-expired pending LocalUiOnly sign-key bind confirmations.
    pub fn pending_sign_key_binds(&self) -> Vec<PendingSignKeyBind> {
        let now = now_ms();
        let mut binds = self
            .sign_key_binds
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        binds.retain(|_, b| b.expires_at_ms > now);
        let mut out: Vec<_> = binds.values().cloned().collect();
        out.sort_by_key(|b| b.created_at_ms);
        out
    }

    /// LocalUiOnly Desktop approve/deny of a pending approval sign-key pin.
    /// Serialized under `self.change` against `remove` / re-pair, checks exact `(phone_id,
    /// noise_pub, pairing_gen)` and immutability, saves durably, and pushes `service.clients`.
    pub async fn answer_sign_key_bind(
        self: &Arc<Self>,
        bind_id: &str,
        accept: bool,
    ) -> Result<PendingSignKeyBind, SignKeyBindError> {
        let _change = self.change.lock().await;
        let now = now_ms();
        let pending = {
            let mut binds = self
                .sign_key_binds
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            binds.retain(|_, b| b.expires_at_ms > now);
            binds.remove(bind_id).ok_or(SignKeyBindError::NotFound)?
        };
        if !accept {
            return Ok(pending);
        }
        if self.current_pairing_gen() != pending.pairing_gen {
            return Err(SignKeyBindError::ExpiredOrChanged);
        }
        let previous = self.list.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut next = previous.clone();
        let Some(phone) = next.iter_mut().find(|p| {
            p.id == pending.phone_id
                && p.noise_pub == pending.noise_pub
                && p.trust_level.known() == Some(PhoneTrustLevel::Owner)
        }) else {
            return Err(SignKeyBindError::ExpiredOrChanged);
        };
        if let Some(existing) = &phone.sign_pub {
            if existing != &pending.sign_pub {
                return Err(SignKeyBindError::AlreadyBound);
            }
            return Ok(pending);
        }
        phone.sign_pub = Some(pending.sign_pub.clone());
        *self.list.lock().unwrap_or_else(|p| p.into_inner()) = next;
        if let Err(e) = self.save() {
            *self.list.lock().unwrap_or_else(|p| p.into_inner()) = previous;
            tracing::warn!(%e, "phone approval sign_pub could not be saved; rolled back");
            return Err(SignKeyBindError::NotSaved);
        }
        if !self.send().await {
            self.resend_later();
        }
        Ok(pending)
    }

    /// Whether this host lists the phone now with a trust level it knows (slice 4 checks every phone
    /// delivery against it); a row from a newer host's trust level is listed but never admitted.
    pub fn lists(&self, id: &str, noise_pub: &str) -> bool {
        self.list
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|p| p.id == id && p.noise_pub == noise_pub && p.trust_level.known().is_some())
    }

    /// The pairing feed besides the list: every pairing that starts or ends from now on.
    pub fn pairing_events(&self) -> broadcast::Receiver<PairingEvent> {
        self.events.subscribe()
    }

    /// The pairings waiting now (replayed to a new subscribe_phones, after the list).
    pub fn waiting(&self) -> Vec<PairingView> {
        self.pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending
            .values()
            .filter(|p| p.decided.borrow().is_none())
            .map(|p| p.view.clone())
            .collect()
    }

    /// create_phone_invite: a new Pen service invite on the current registration (it replaces this machine's live
    /// one, whose waiting pairings end as expired) and the QR text for it. The secret leaves this function only
    /// inside the QR text.
    pub async fn create_invite(self: &Arc<Self>) -> Result<PhoneInvite, InviteError> {
        let _change = self.change.lock().await;
        if self.list.lock().unwrap_or_else(|p| p.into_inner()).len() >= MAX_PHONES {
            return Err(InviteError::Full);
        }
        let registration = self
            .registration
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or(InviteError::NotAvailable)?;
        let node = self
            .node
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or(InviteError::NotAvailable)?;
        // the link scheme registered by GOAT 2 Mobile for this channel
        let scheme = match node.channel {
            PenChannel::Release => "goat2",
            PenChannel::Dev => "goat2-dev",
        };
        let allowed: Vec<String> = allowed_relays(node.channel)
            .iter()
            .filter_map(|r| relay_host(r))
            .collect();
        let mut relays: Vec<&str> = Vec::new();
        for r in &node.relays {
            if relay_host(r).is_some_and(|h| allowed.contains(&h))
                && !relays.iter().any(|k| relay_host(k) == relay_host(r))
            {
                relays.push(r);
            }
        }
        relays.truncate(2);
        let direct_on = self.qr_direct();
        if relays.is_empty() && !direct_on {
            return Err(InviteError::NoRelay);
        }
        let secret = InviteSecret::random();
        let id = invite_id(node.channel, &secret);
        let psk = invite_psk(
            node.channel,
            &secret,
            &node.node_id,
            &node.noise_pub,
            crate::pen_service::SERVICE,
        );
        let expires_at_ms = now_ms() + INVITE_LIFETIME_MS;
        let qr = if direct_on {
            // Only the invite answer names the node's addresses (Pen v1.7), so the invite is armed first. A node older
            // than 1.7 names none and the QR stays version 1, which every phone reads.
            let candidates = self
                .arm_invite(&registration, &id, &psk, expires_at_ms)
                .await?;
            match pair_qr_direct(
                &node.node_id,
                &node.noise_pub,
                &secret,
                (expires_at_ms / 1000) as u32,
                &relays,
                &qr_direct_addrs(&candidates),
            ) {
                Ok(qr) => qr,
                Err(_) => {
                    // No path a phone could take. The armed invite replaced the live one at the node, so that one's
                    // waiting pairings end here, and the new one (whose secret dies with this call) is dropped there.
                    // The live QR ends as "ended", not "replaced": no newer code shows, only this call's error.
                    let live = self
                        .pairing
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .invite
                        .as_ref()
                        .map(|i| i.id.clone());
                    if let Some(live) = live {
                        self.expire_invite(&live, PhoneInviteEndReason::Ended);
                    }
                    if let Err(err) = registration.cancel_invite(&id).await {
                        tracing::warn!(
                            ?err,
                            "the Pen node did not take the cancel of an invite no QR shows; it expires there"
                        );
                    }
                    return Err(if relays.is_empty() {
                        InviteError::NoPath
                    } else {
                        InviteError::NoRelay
                    });
                }
            }
        } else {
            let qr = pair_qr(
                &node.node_id,
                &node.noise_pub,
                &secret,
                (expires_at_ms / 1000) as u32,
                &relays,
            )
            .map_err(|_| InviteError::NoRelay)?;
            self.arm_invite(&registration, &id, &psk, expires_at_ms)
                .await?;
            qr
        };
        // the replaced invite cannot pair any more: its waiting pairings end
        let (replaced, replaced_invite): (Vec<String>, Option<InviteEnd>) = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let replaced_invite = state
                .invite
                .as_ref()
                .map(|i| i.id.clone())
                .filter(|live| *live != id)
                .and_then(|live| {
                    state.take_live_invite(&live, PhoneInviteEndReason::Replaced, now_ms())
                });
            state.invite = Some(LiveInvite {
                id: id.clone(),
                expires_at_ms,
                starts: 0,
            });
            let replaced = state
                .pending
                .iter()
                .filter(|(_, p)| p.view.invite_id != id)
                .map(|(k, _)| k.clone())
                .collect();
            (replaced, replaced_invite)
        };
        for pairing in replaced {
            self.end(
                &pairing,
                Decision::Refused("expired"),
                PhonePairingOutcome::Expired,
            );
        }
        if let Some(end) = replaced_invite {
            self.announce_invite_end(end);
        }
        // the invite ends at its expiry with every pairing still waiting on it
        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_millis(expires_at_ms.saturating_sub(now_ms()));
        let phones = self.clone();
        let invite = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            phones.expire_invite(&invite, PhoneInviteEndReason::Expired);
        });
        Ok(PhoneInvite {
            invite_id: id,
            qr: pair_link(scheme, &qr),
            expires_at: rfc3339_ms(expires_at_ms),
        })
    }

    /// cancel_phone_invite (R-E's Cancel, and leaving the pairing dialog): the live invite stops pairing at once and
    /// every pairing still waiting on it ends as expired. It ends here first, so this host refuses a pairing on it
    /// even when the Pen node cannot be told (fails toward revoking); then the node forgets it (service.invite.cancel).
    /// An id that is not the live invite (expired, replaced or cancelled already) changes nothing and succeeds.
    /// The host is the authority (as in GOAT 1, penPhonePairing.ts:323-325): when the node does not take the cancel the
    /// invite is still dead here, so that is logged and the cancel succeeds; the node drops the invite at its expiry.
    pub async fn cancel_invite(self: &Arc<Self>, invite: &str) -> Result<(), InviteError> {
        let _change = self.change.lock().await;
        let live = self
            .pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .invite
            .as_ref()
            .is_some_and(|i| i.id == invite);
        if !live {
            return Ok(());
        }
        self.expire_invite(invite, PhoneInviteEndReason::Cancelled);
        let registration = self
            .registration
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(registration) = registration
            && let Err(err) = registration.cancel_invite(invite).await
        {
            tracing::warn!(%invite, ?err, "the Pen node did not take the invite cancel; it is refused here and expires at the node");
        }
        Ok(())
    }

    /// `invite` stops pairing: its waiting pairings end, then (when it was the live invite) phone_invite_ended says why.
    fn expire_invite(&self, invite: &str, reason: PhoneInviteEndReason) {
        if let Some(end) = self.expire_invite_inner(invite, reason) {
            self.announce_invite_end(end);
        }
    }

    /// The local UI hears that an invite ended (sent after the pairing lock is released).
    fn announce_invite_end(&self, end: InviteEnd) {
        let _ = self.events.send(PairingEvent::InviteEnded(end));
    }

    /// The invite ends the host still keeps (the last [INVITE_ENDS_KEPT], none older than an invite's lifetime), oldest
    /// first: a phone feed that fell behind sends them again (phone_invite_ended).
    pub fn recent_invite_ends(&self) -> Vec<InviteEnd> {
        let now = now_ms();
        self.pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .invite_ends
            .iter()
            .filter(|(at, _)| now.saturating_sub(*at) <= INVITE_LIFETIME_MS)
            .map(|(_, end)| end.clone())
            .collect()
    }

    /// service.invite on the node, failing closed when its outcome is unknown. The node replaces its live invite when
    /// it takes the op, so an op that ended without an answer (no answer in time, a broken or ended registration, an
    /// answer that is not this op's, or this future dropped while the op was out) may have replaced it: the live invite
    /// ends here too, with every pairing still waiting on it, and the Pen service registers again (a broken
    /// registration takes no more ops). A refusal is an answer: nothing changed at the node, so nothing changes here.
    /// Review of decc187b1, P2.
    async fn arm_invite(
        self: &Arc<Self>,
        registration: &Registration,
        id: &str,
        psk: &[u8; 32],
        expires_at_ms: u64,
    ) -> Result<Vec<String>, InviteError> {
        let mut in_flight = InviteInFlight {
            phones: self.clone(),
            settled: false,
        };
        let result = registration.invite(id, psk, expires_at_ms).await;
        in_flight.settled = matches!(result, Ok(_) | Err(OpError::Refused | OpError::Invalid(_)));
        result.map_err(|_| InviteError::Node)
    }

    /// The live invite ends here as if replaced, and the Pen service registers again (see [Phones::arm_invite]).
    fn invite_outcome_unknown(&self) {
        let live = self
            .pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .invite
            .as_ref()
            .map(|i| i.id.clone());
        if let Some(live) = live {
            // Ended, not replaced: the host does not know whether the node took the newer invite.
            self.expire_invite(&live, PhoneInviteEndReason::Ended);
        }
        tracing::warn!(
            "a phone invite op on the Pen node ended without an answer; its live invite ended here and the registration starts again"
        );
        self.rejoin.notify_one();
    }

    /// Ends `invite`'s waiting pairings and takes it out when it is live; returns its end for the caller to announce
    /// after any further pairing end (burn-on-accept announces after the accepted pairing's own end).
    fn expire_invite_inner(&self, invite: &str, reason: PhoneInviteEndReason) -> Option<InviteEnd> {
        let (ended, invite_end): (Vec<String>, Option<InviteEnd>) = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let invite_end = state.take_live_invite(invite, reason, now_ms());
            let ended = state
                .pending
                .iter()
                .filter(|(_, p)| p.view.invite_id == invite)
                .map(|(k, _)| k.clone())
                .collect();
            (ended, invite_end)
        };
        for id in ended {
            self.end(
                &id,
                Decision::Refused("expired"),
                PhonePairingOutcome::Expired,
            );
        }
        invite_end
    }

    /// A phone's POST /api/pen/pair on the current invite: a pairing waits for the person (phone_pairing).
    /// Fails with [StartPairingError::Expired] when the invite is not this machine's active live invite
    /// or has already expired, or [StartPairingError::QueueFull] when [MAX_PENDING_PAIRINGS] are already waiting.
    pub fn start_pairing(
        &self,
        invite: &str,
        noise_pub: &str,
        code: String,
        name: String,
        platform: String,
        replaces: Option<String>,
    ) -> Result<(String, watch::Receiver<Option<Decision>>), StartPairingError> {
        self.start_pairing_with_sign_pub(invite, noise_pub, None, code, name, platform, replaces)
    }

    /// Starts a pairing carrying an already-verified optional Ed25519 approval `sign_pub`
    /// (`PhoneBindPairV1` proved over this Noise pairing handshake).
    // discipline-allow: suppression-reason mirrors existing start_pairing_at signature with optional verified sign_pub
    #[allow(clippy::too_many_arguments)]
    pub fn start_pairing_with_sign_pub(
        &self,
        invite: &str,
        noise_pub: &str,
        sign_pub: Option<String>,
        code: String,
        name: String,
        platform: String,
        replaces: Option<String>,
    ) -> Result<(String, watch::Receiver<Option<Decision>>), StartPairingError> {
        self.start_pairing_with_sign_pub_at(
            invite,
            noise_pub,
            sign_pub,
            code,
            name,
            platform,
            replaces,
            now_ms(),
        )
    }

    /// Fail-closed pairing start checked against an explicit wall-clock timestamp `now_ms`.
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    fn start_pairing_at(
        &self,
        invite: &str,
        noise_pub: &str,
        code: String,
        name: String,
        platform: String,
        replaces: Option<String>,
        now_ms: u64,
    ) -> Result<(String, watch::Receiver<Option<Decision>>), StartPairingError> {
        self.start_pairing_with_sign_pub_at(
            invite, noise_pub, None, code, name, platform, replaces, now_ms,
        )
    }

    // discipline-allow: suppression-reason mirrors existing start_pairing_at signature with optional verified sign_pub
    #[allow(clippy::too_many_arguments)]
    fn start_pairing_with_sign_pub_at(
        &self,
        invite: &str,
        noise_pub: &str,
        sign_pub: Option<String>,
        code: String,
        name: String,
        platform: String,
        replaces: Option<String>,
        now_ms: u64,
    ) -> Result<(String, watch::Receiver<Option<Decision>>), StartPairingError> {
        let (view, rx, replaced_prev) = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let (expires_at_ms, starts) = state
                .invite
                .as_ref()
                .filter(|i| i.id == invite && i.expires_at_ms > now_ms)
                .map(|i| (i.expires_at_ms, i.starts))
                .ok_or(StartPairingError::Expired)?;
            if starts >= MAX_INVITE_PAIRING_STARTS {
                return Err(StartPairingError::QueueFull);
            }
            // Deduplicate retries from the same phone key: enforce a per-peer cooldown before
            // replacing its existing pending prompt so an attacker cannot flood approval cards.
            let prev_entry = state
                .pending
                .iter()
                .find(|(_, p)| p.noise_pub == noise_pub)
                .map(|(id, p)| (id.clone(), p.started_at_ms));
            if let Some((_, prev_started_at_ms)) = prev_entry
                && now_ms < prev_started_at_ms.saturating_add(PAIRING_REPLACE_COOLDOWN_MS)
            {
                return Err(StartPairingError::QueueFull);
            }
            let replaced_prev = prev_entry.and_then(|(id, _)| state.pending.remove(&id));
            if state.pending.len() >= MAX_PENDING_PAIRINGS {
                if let Some(prev) = replaced_prev {
                    state.pending.insert(prev.view.pairing_id.clone(), prev);
                }
                return Err(StartPairingError::QueueFull);
            }
            if let Some(live) = state.invite.as_mut() {
                live.starts = live.starts.saturating_add(1);
            }
            let view = PairingView {
                pairing_id: random_id(),
                invite_id: invite.to_owned(),
                code,
                name,
                platform,
                expires_at: rfc3339_ms(expires_at_ms),
            };
            let (decided, rx) = watch::channel(None);
            state.pending.insert(
                view.pairing_id.clone(),
                Pending {
                    view: view.clone(),
                    noise_pub: noise_pub.to_owned(),
                    sign_pub,
                    replaces,
                    started_at_ms: now_ms,
                    decided,
                },
            );
            (view, rx, replaced_prev)
        };
        if let Some(prev) = replaced_prev {
            let _ = prev.decided.send(Some(Decision::Refused("replaced")));
            let _ = self.events.send(PairingEvent::Ended {
                pairing_id: prev.view.pairing_id,
                outcome: PhonePairingOutcome::Expired,
            });
        }
        let id = view.pairing_id.clone();
        let _ = self.events.send(PairingEvent::Started(view));
        Ok((id, rx))
    }

    /// Ends a waiting pairing once: its phone gets the decision, the local UI phone_pairing_ended.
    fn end(&self, pairing_id: &str, decision: Decision, outcome: PhonePairingOutcome) -> bool {
        let pending = self
            .pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending
            .remove(pairing_id);
        let Some(pending) = pending else { return false };
        self.finish(pairing_id, pending, decision, outcome);
        true
    }

    /// A pairing taken out of the waiting set ends: its phone's answer, phone_pairing_ended, remembered as answered.
    fn finish(
        &self,
        pairing_id: &str,
        pending: Pending,
        decision: Decision,
        outcome: PhonePairingOutcome,
    ) {
        {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            if state.ended.len() >= ENDED_KEPT {
                state.ended.pop_front();
            }
            state.ended.push_back(pairing_id.to_owned());
        }
        pending.decided.send_replace(Some(decision));
        let _ = self.events.send(PairingEvent::Ended {
            pairing_id: pairing_id.to_owned(),
            outcome,
        });
    }

    /// Phone-side cancel for a pairing started on `noise_pub`'s Noise session (#6752).
    ///
    /// Serialized with [Phones::answer] under `self.change`:
    /// - If the pairing is still waiting, removes it from `pending`, marks it ended so any later
    ///   approval is refused with [AnswerError::AlreadyAnswered], and notifies the desktop UI.
    /// - If an approval raced and won `self.change` right before this cancel, revokes the stored
    ///   phone created by that exact `(pairing_id, noise_pub)` so no orphaned entry remains.
    pub async fn cancel_pairing(self: &Arc<Self>, pairing_id: &str, noise_pub: &str) -> bool {
        {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let matches_pending = state
                .pending
                .get(pairing_id)
                .is_some_and(|p| p.noise_pub == noise_pub);
            let matches_in_flight = state
                .in_flight_answer
                .as_ref()
                .is_some_and(|(id, np)| id == pairing_id && np == noise_pub);
            if (matches_pending || matches_in_flight)
                && !state.cancelled_by_phone.iter().any(|id| id == pairing_id)
            {
                PairingState::push_bounded(&mut state.cancelled_by_phone, pairing_id.to_owned());
            }
        }
        let _change = self.change.lock().await;
        enum CancelAction {
            Pending(Box<Pending>),
            RevokeAccepted(Box<AcceptedPairing>),
            None,
        }
        let action = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            if state
                .pending
                .get(pairing_id)
                .is_some_and(|p| p.noise_pub == noise_pub)
            {
                match state.pending.remove(pairing_id) {
                    Some(pending) => CancelAction::Pending(Box::new(pending)),
                    None => CancelAction::None,
                }
            } else if let Some(pos) = state
                .accepted_by_pairing
                .iter()
                .position(|a| a.pairing_id == pairing_id && a.noise_pub == noise_pub)
            {
                match state.accepted_by_pairing.remove(pos) {
                    Some(accepted) => CancelAction::RevokeAccepted(Box::new(accepted)),
                    None => CancelAction::None,
                }
            } else {
                CancelAction::None
            }
        };
        match action {
            CancelAction::Pending(pending) => {
                self.finish(
                    pairing_id,
                    *pending,
                    Decision::Refused("cancelled"),
                    PhonePairingOutcome::Expired,
                );
                true
            }
            CancelAction::RevokeAccepted(accepted) => {
                let removed_at = now_ms();
                let (removed, revoke_noise_pub) = {
                    let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
                    let before = list.len();
                    list.retain(|p| {
                        !(p.id == accepted.device_id && p.noise_pub == accepted.noise_pub)
                    });
                    let removed = list.len() != before;
                    if removed {
                        for prior in &accepted.replaced {
                            if list.len() < MAX_PHONES
                                && !list
                                    .iter()
                                    .any(|p| p.id == prior.id || p.noise_pub == prior.noise_pub)
                            {
                                list.push(prior.clone());
                            }
                        }
                    }
                    let still_listed_pub = list.iter().any(|p| p.noise_pub == accepted.noise_pub);
                    (removed, removed && !still_listed_pub)
                };
                if !removed {
                    return false;
                }
                if revoke_noise_pub {
                    let revoked: room_revocations::RoomRevocations =
                        [(accepted.noise_pub.clone(), removed_at)]
                            .into_iter()
                            .collect();
                    if let Err(e) = self.journal_room_revocations(&revoked) {
                        tracing::warn!(%e, "cancelled pairing's raced revocation could not be journaled");
                    }
                }
                let _ = self.tombstone_offline_trust_with_retry(
                    vec![accepted.device_id.clone()],
                    removed_at,
                );
                {
                    let mut binds = self
                        .sign_key_binds
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    binds.retain(|_, b| b.phone_id != accepted.device_id);
                }
                if revoke_noise_pub {
                    self.flush_room_revocations_later();
                }
                // Fail toward revoking (matching Phones::remove): keep memory & Pen revoked even
                // if persisting phones.json fails.
                self.list_changed();
                self.feed.send_replace(self.rows());
                if !self.send().await {
                    self.resend_later();
                }
                if let Err(e) = self.save() {
                    tracing::warn!(%e, "cancelled pairing's raced revocation could not be saved; it stays revoked in memory and at Pen");
                }
                true
            }
            CancelAction::None => false,
        }
    }

    /// answer_phone_pairing: decline ends the pairing; accept lists the phone (durable write first; it replaces the
    /// phone its pairing named), sends the list to the node and answers the phone 200 with this machine's
    /// environment id and label (the same values the phone router's first frame carries).
    pub async fn answer(
        self: &Arc<Self>,
        pairing_id: &str,
        accept: bool,
    ) -> Result<(), AnswerError> {
        let _change = self.change.lock().await;
        struct ClearInFlight<'a>(&'a Mutex<PairingState>);
        impl Drop for ClearInFlight<'_> {
            fn drop(&mut self) {
                self.0
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .in_flight_answer = None;
            }
        }
        // claimed out of the waiting set, so an expiry, a replaced invite or a detach meanwhile cannot end it under
        // this answer (it would list the phone and tell it "expired")
        let pending = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            match state.pending.remove(pairing_id) {
                Some(pending) => {
                    state.in_flight_answer =
                        Some((pairing_id.to_owned(), pending.noise_pub.clone()));
                    pending
                }
                None if state.ended.iter().any(|e| e == pairing_id) => {
                    return Err(AnswerError::AlreadyAnswered);
                }
                None => return Err(AnswerError::NotFound),
            }
        };
        let _clear_in_flight = ClearInFlight(&self.pairing);
        let (noise_pub, sign_pub, view, replaces) = (
            pending.noise_pub.clone(),
            pending.sign_pub.clone(),
            pending.view.clone(),
            pending.replaces.clone(),
        );
        if !accept {
            self.finish(
                pairing_id,
                pending,
                Decision::Refused("declined"),
                PhonePairingOutcome::Declined,
            );
            return Ok(());
        }
        // If the phone cancelled right as this approval started, refuse without storing the phone.
        if self
            .pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .cancelled_by_phone
            .iter()
            .any(|id| id == pairing_id)
        {
            self.finish(
                pairing_id,
                pending,
                Decision::Refused("cancelled"),
                PhonePairingOutcome::Expired,
            );
            return Err(AnswerError::AlreadyAnswered);
        }
        let previous = self.list.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut next = Vec::with_capacity(previous.len() + 1);
        let mut replaced = Vec::new();
        for p in &previous {
            if replaces.as_deref() == Some(p.id.as_str()) || p.noise_pub == noise_pub {
                replaced.push(p.clone());
            } else {
                next.push(p.clone());
            }
        }
        if next.len() >= MAX_PHONES {
            self.finish(
                pairing_id,
                pending,
                Decision::Refused("full"),
                PhonePairingOutcome::Full,
            );
            return Err(AnswerError::Full);
        }
        let id = random_id();
        next.push(StoredPhone {
            id: id.clone(),
            noise_pub: noise_pub.clone(),
            sign_pub,
            name: view.name,
            platform: view.platform,
            paired_at: rfc3339_ms(now_ms()),
            last_seen_at: None,
            trust_level: PhoneTrustLevel::Owner.into(),
            scopes: default_owner_scopes(),
            newer_fields: serde_json::Map::new(),
        });
        *self.list.lock().unwrap_or_else(|p| p.into_inner()) = next;
        if let Err(e) = self.save() {
            // a phone that would vanish at a restart is not added: memory goes back, the pairing keeps waiting (or
            // ends as expired when its invite went meanwhile)
            *self.list.lock().unwrap_or_else(|p| p.into_inner()) = previous;
            tracing::warn!(%e, "a paired phone could not be saved; not added");
            let gone = {
                let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
                if state
                    .invite
                    .as_ref()
                    .is_some_and(|i| i.id == view.invite_id)
                {
                    state.pending.insert(pairing_id.to_owned(), pending);
                    None
                } else {
                    Some(pending)
                }
            };
            if let Some(pending) = gone {
                self.finish(
                    pairing_id,
                    pending,
                    Decision::Refused("expired"),
                    PhonePairingOutcome::Expired,
                );
            }
            return Err(AnswerError::NotSaved);
        }
        {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            PairingState::push_bounded(
                &mut state.accepted_by_pairing,
                AcceptedPairing {
                    pairing_id: pairing_id.to_owned(),
                    noise_pub,
                    device_id: id.clone(),
                    replaced,
                },
            );
        }
        // Single-use invite burn-on-accept: invalidate the live invite and expire any remaining
        // pending pairings on that invite locally first so the invite cannot be replayed even if
        // the Pen node is unreachable, then best-effort cancel the invite at the node after the
        // updated client list is sent.
        let was_live = {
            let state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            state
                .invite
                .as_ref()
                .is_some_and(|i| i.id == view.invite_id)
        };
        let used = self.expire_invite_inner(&view.invite_id, PhoneInviteEndReason::Used);
        self.list_changed();
        self.feed.send_replace(self.rows());
        if !self.send().await {
            self.resend_later();
        }
        self.finish(
            pairing_id,
            pending,
            Decision::Accepted { device_id: id },
            PhonePairingOutcome::Accepted,
        );
        if let Some(end) = used {
            self.announce_invite_end(end);
        }
        if was_live {
            let registration = self
                .registration
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if let Some(registration) = registration
                && let Err(err) = registration.cancel_invite(&view.invite_id).await
            {
                tracing::warn!(
                    invite = %view.invite_id,
                    ?err,
                    "the Pen node did not take the invite cancel after pairing accept; it is refused here and expires at the node"
                );
            }
        }
        Ok(())
    }

    /// Admits a mobile OAuth phone after explicit Desktop approval (T6): verifies `verify_epoch`
    /// BEFORE persisting and again BEFORE publishing `service.clients` to Pen so a racing logout
    /// or mesh replacement never grants live Pen access, and reports any rollback failure explicitly.
    pub async fn admit_account_phone_checked<F, Fut>(
        self: &Arc<Self>,
        noise_pub: String,
        name: String,
        platform: String,
        mut verify_epoch: F,
    ) -> Result<String, AccountAdmitError>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        if goat2_mesh::pen::decode_key32(&noise_pub).is_none() {
            return Err(AccountAdmitError::NotSaved);
        }
        let clean_name: String = name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        let clean_name = if clean_name.is_empty() {
            "Phone".to_owned()
        } else {
            clean_name
        };
        let clean_platform = match platform.trim().to_ascii_lowercase().as_str() {
            "ios" => "ios".to_owned(),
            "android" => "android".to_owned(),
            _ => "mobile".to_owned(),
        };

        let _change = self.change.lock().await;
        // Verify daemon account/mesh/acctGen epoch BEFORE mutating memory or phones.json so
        // no tentative unverified grant is ever visible to concurrent readers or disk crash recovery.
        if !verify_epoch().await {
            return Err(AccountAdmitError::EpochChanged);
        }
        let previous = self.list.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut next: Vec<StoredPhone> = previous
            .iter()
            .filter(|p| p.noise_pub != noise_pub)
            .cloned()
            .collect();
        if next.len() >= MAX_PHONES {
            return Err(AccountAdmitError::Full);
        }
        let id = random_id();
        next.push(StoredPhone {
            id: id.clone(),
            noise_pub,
            sign_pub: None,
            name: clean_name,
            platform: clean_platform,
            paired_at: rfc3339_ms(now_ms()),
            last_seen_at: None,
            trust_level: PhoneTrustLevel::Owner.into(),
            scopes: default_owner_scopes(),
            newer_fields: serde_json::Map::new(),
        });
        *self.list.lock().unwrap_or_else(|p| p.into_inner()) = next;
        if let Err(e) = self.save() {
            *self.list.lock().unwrap_or_else(|p| p.into_inner()) = previous;
            tracing::warn!(%e, "approved OAuth phone could not be saved; not added");
            return Err(AccountAdmitError::NotSaved);
        }
        self.list_changed();
        self.feed.send_replace(self.rows());
        if !self.send().await {
            self.resend_later();
        }
        Ok(id)
    }

    /// Admits a mobile OAuth phone after explicit Desktop approval (T6).
    pub async fn admit_account_phone(
        self: &Arc<Self>,
        noise_pub: String,
        name: String,
        platform: String,
    ) -> Result<String, AnswerError> {
        self.admit_account_phone_checked(noise_pub, name, platform, || async { true })
            .await
            .map_err(|err| match err {
                AccountAdmitError::Full => AnswerError::Full,
                _ => AnswerError::NotSaved,
            })
    }

    fn save(&self) -> std::io::Result<()> {
        let path = match &self.store {
            Store::Memory => return Ok(()),
            Store::Broken => {
                return Err(std::io::Error::other("the phone list file is unreadable"));
            }
            Store::File { phones, .. } => phones,
        };
        self.secure_offline_marker()?;
        let phones = self.list.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let offline_unrevoked = self
            .offline_unrevoked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let file = PhonesFile {
            phones,
            offline_unrevoked,
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)?;
        // saved by this host: its own list from now on, also after a restart (phones.json exists again)
        if !self
            .own_list
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            self.tell_list_change();
        }
        Ok(())
    }
}

/// Whether a phones.json that did not parse was moved aside in dir (phones.json.unreadable-<ms>).
fn moved_aside_in(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("phones.json.unreadable-")
        })
    })
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use crate::secrets::store::{replace_file, set_mode, write_exclusive};
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    set_mode(dir, 0o700)?;
    // owner-only like the secret store (secrets/store.rs set): the temp is created exclusively with mode 0600 (never
    // following or reusing a path), synced, then renamed over the name and the folder synced; an add relies on the
    // write being durable. One temp name per file (phones.json.tmp, phones.gen.tmp); one left by a crash goes first
    // (removing a link removes the link, not what it points at), or every later write would fail.
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    match std::fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    // replace_file waits out a reader that holds the file without delete sharing on Windows
    // (docs/design/windows-landmine-audit.md atomic-rename-loses-to-scanner).
    if let Err(e) = write_exclusive(&tmp, bytes, true).and_then(|()| replace_file(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // Windows cannot open a folder as a file (ERROR_ACCESS_DENIED), and NTFS journals the rename
    // (docs/design/windows-landmine-audit.md WA-1).
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// An existing file of the phone store made owner-only (0600); a missing one is fine.
fn owner_only(path: &Path) {
    match crate::secrets::store::set_mode(path, 0o600) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(%e, path = %path.display(), "a phone store file could not be made owner-only");
        }
        _ => {}
    }
}

/// A stored phone the node would take (service.clients' rules): a refused entry would stop every list send.
fn valid_stored(p: &StoredPhone) -> bool {
    let mut seen_scopes = std::collections::BTreeSet::new();
    p.id.len() == 26
        && p.id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
        && goat2_mesh::pen::decode_key32(&p.noise_pub).is_some()
        && p.sign_pub
            .as_deref()
            .is_none_or(|s| goat2_mesh::pen::decode_key32(s).is_some())
        && p.scopes.len() <= MAX_PHONE_SCOPES
        && p.scopes
            .iter()
            .all(|scope| valid_scope(scope) && seen_scopes.insert(scope.as_str()))
}

#[path = "phones_room_revocations.rs"]
mod room_revocations;

#[cfg(test)]
#[path = "phones_tests.rs"]
mod tests;
