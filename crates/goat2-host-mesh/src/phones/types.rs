//! Public and internal types, error enums, constants, and pure helpers for [`super::Phones`].

use std::collections::BTreeMap;
use std::path::PathBuf;

use goat2_contracts::{
    AUTH_STANDARD_CLIENT_SCOPES, PhoneInviteEndReason, PhonePairingOutcome, PhoneRow,
    PhoneTrustLevel,
};
use goat2_mesh::pen::PenChannel;
use rand::RngCore as _;
use serde::{Deserialize, Serialize};

/// Default GOAT 1 owner scope list (`AuthStandardClientScopes`) granted to paired owner devices.
pub fn default_owner_scopes() -> Vec<String> {
    AUTH_STANDARD_CLIENT_SCOPES
        .iter()
        .map(|scope| (*scope).to_owned())
        .collect()
}

/// A paired phone's trust level as kept on disk: one this build knows, or one a newer host wrote.
/// An unknown level is kept as written, so a host rolled back to this build never drops or rewrites
/// the pairing, and it is never authorized: [super::Phones::session_grant], [super::Phones::lists] and
/// [super::Phones::connect] refuse it until a host that knows the level reads the file again.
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
pub(super) struct PhonesFile {
    pub(super) phones: Vec<StoredPhone>,
    /// Removed phones the offline trust store has not tombstoned yet (neither its journal nor its
    /// database took them): saved with the removal itself, retried at load and with every removal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) offline_unrevoked: Vec<String>,
}

pub(super) enum Store {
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

/// Why answer_phone_pairing was refused.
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

/// How one of this machine's invites stopped pairing; the QR text never leaves [super::Phones::create_invite].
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
pub(super) const ENDED_KEPT: usize = 64;

/// How many invite ends a lagged phone feed can send again (phone_invite_ended).
pub(super) const INVITE_ENDS_KEPT: usize = 64;

/// An invite lives 2 minutes (tight short-lived pairing window, well below Pen's 10-minute cap).
pub(super) const INVITE_LIFETIME_MS: u64 = 2 * 60_000;

/// Called with the ids of the listed phones, or None while the list says nothing about removed ones.
pub type ListChange = Box<dyn Fn(Option<&std::collections::BTreeSet<String>>) + Send + Sync>;

/// 26 lowercase base32 characters from 16 random bytes (a phone id or a pairing id).
pub(super) fn random_id() -> String {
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

pub(super) fn rfc3339_ms(ms: u64) -> String {
    goat2_engine_api::rfc3339_ms(i64::try_from(ms).unwrap_or(i64::MAX))
}

pub(super) fn rows(list: &[StoredPhone], connected: &BTreeMap<String, usize>) -> Vec<PhoneRow> {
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
pub(super) fn qr_direct_from_env() -> bool {
    qr_direct_setting(std::env::var("GOAT2_PHONE_QR_DIRECT").ok().as_deref())
}

/// The switch's value from its text (None: unset).
pub(super) fn qr_direct_setting(value: Option<&str>) -> bool {
    value.is_none_or(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Whether a paired phone with this grant ([super::Phones::session_grant]) may act for the person on this machine.
pub fn may_operate(trust: &PhoneTrustLevel, scopes: &[String]) -> bool {
    *trust == PhoneTrustLevel::Owner && scopes.iter().any(|s| s == "orchestration:operate")
}
