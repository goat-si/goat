//! human_approval/1: a machine's signed offer, a person's signed answer, and the task lease such an answer can open.
//!
//! These are the wire types, their bounds and the exact bytes each side signs. Keys, clocks, single use and leases are
//! checked by the machine that made the offer (goat2-host-mcp human_approval_lease). Byte fields are lowercase hex in
//! JSON.
//!
//! A machine asks its own person with control.run (goat2-host-mcp-dispatch mcp/control_plane/approval.rs). It does not
//! advertise [HUMAN_APPROVAL_PROTOCOL] to other machines, which cannot answer for it.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use ts_rs::TS;

use crate::{RunId, ThreadId};

pub const HUMAN_APPROVAL_PROTOCOL: &str = "human_approval/1";
/// The action of an offer whose approval opens a [ScopedTaskLease].
pub const LEASE_ACTION: &str = "human_approval.lease";

pub const MAX_APPROVAL_ID_CHARS: usize = 128;
/// Room for the action in one audit identifier, next to the event and an id.
pub const MAX_APPROVAL_ACTION_CHARS: usize = 56;
pub const MAX_DISPLAY_FIELDS: usize = 64;
pub const MAX_DISPLAY_LABEL_CHARS: usize = 64;
pub const MAX_DISPLAY_VALUE_CHARS: usize = 512;
pub const MAX_AGENT_REASON_CHARS: usize = 500;
pub const MAX_LEASE_GRANTS: usize = 32;
/// Largest integer every client can read exactly.
pub const MAX_APPROVAL_INTEGER: u64 = (1 << 53) - 1;
const MAX_ARGS_BYTES: usize = 64 * 1024;
const MAX_ARGS_DEPTH: usize = 32;

const PURPOSE_OFFER: &str = "goat2.human-approval.v1.offer";
const PURPOSE_OFFER_SIGNATURE: &str = "goat2.human-approval.v1.offer-signature";
const PURPOSE_APPROVAL: &str = "goat2.human-approval.v1.approval";
const PURPOSE_LEASE: &str = "goat2.human-approval.v1.lease";
const PURPOSE_ARGS: &str = "goat2.human-approval.v1.args";

/// A value that must not be signed or accepted. Names the field, never its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalFormatError(pub &'static str);

impl std::fmt::Display for ApprovalFormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "human approval field is invalid: {}", self.0)
    }
}

impl std::error::Error for ApprovalFormatError {}

/// How much an action can change. Only the target machine's own policy assigns it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
pub enum ApprovalRiskClass {
    R1,
    R2,
    R3,
    /// Approved one call at a time. Never part of a lease.
    R4,
}

/// Who started the work that asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestOrigin {
    PersonStarted,
    Unattended,
    /// The machine could not tell, or a newer peer sent a value this build does not know.
    #[serde(other)]
    Unknown,
}

impl RequestOrigin {
    /// Everything that is not known to be started by a person is an agent.
    pub fn is_agent(self) -> bool {
        self != Self::PersonStarted
    }

    fn tag(self) -> &'static [u8] {
        match self {
            Self::PersonStarted => b"person_started",
            Self::Unattended => b"unattended",
            Self::Unknown => b"unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalRequester {
    pub machine: String,
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub origin: RequestOrigin,
}

/// One line the person reads. The target machine writes both parts from the arguments it will run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalDisplayField {
    pub label: String,
    pub value: String,
}

/// What the target machine asks a person to approve. It signs every field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionOffer {
    pub offer_id: String,
    pub target_node_id: String,
    pub target_key_id: String,
    /// Changes each time the target's approval gate starts.
    pub boot_id: String,
    pub action: String,
    #[serde(with = "hex_bytes")]
    #[ts(type = "string")]
    #[schemars(with = "String")]
    pub canonical_args_hash: [u8; 32],
    pub state_revision: u64,
    pub risk_class: ApprovalRiskClass,
    pub display_fields: Vec<ApprovalDisplayField>,
    /// The agent's own words. A client shows them apart from display_fields and marks them as unverified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unverified_agent_reason: Option<String>,
    /// Digest of where a sealed secret may go.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "hex_bytes_opt"
    )]
    #[ts(optional, type = "string")]
    #[schemars(with = "Option<String>")]
    pub sink_digest: Option<[u8; 32]>,
    pub requester: ApprovalRequester,
    #[serde(with = "hex_bytes")]
    #[ts(type = "string")]
    #[schemars(with = "String")]
    pub nonce: [u8; 16],
    /// Unix milliseconds on the target's clock.
    pub expires_at_ms: i64,
    /// The target's Ed25519 signature over [ActionOffer::signing_bytes].
    #[serde(with = "hex_signature")]
    #[ts(type = "string")]
    #[schemars(with = "String")]
    pub signature: Vec<u8>,
}

impl ActionOffer {
    /// Bounds of every field except the signature.
    pub fn validate(&self) -> Result<(), ApprovalFormatError> {
        check_identifier("offerId", &self.offer_id, MAX_APPROVAL_ID_CHARS)?;
        check_identifier("targetNodeId", &self.target_node_id, MAX_APPROVAL_ID_CHARS)?;
        check_identifier("targetKeyId", &self.target_key_id, MAX_APPROVAL_ID_CHARS)?;
        check_identifier("bootId", &self.boot_id, MAX_APPROVAL_ID_CHARS)?;
        check_identifier("action", &self.action, MAX_APPROVAL_ACTION_CHARS)?;
        self.requester.validate()?;
        if self.state_revision > MAX_APPROVAL_INTEGER {
            return Err(ApprovalFormatError("stateRevision"));
        }
        check_time("expiresAtMs", self.expires_at_ms)?;
        check_display_fields(&self.display_fields)?;
        if let Some(reason) = &self.unverified_agent_reason {
            check_visible("unverifiedAgentReason", reason, MAX_AGENT_REASON_CHARS)?;
        }
        Ok(())
    }

    /// SHA-256 over every field except the signature. The person's device signs this value.
    pub fn offer_hash(&self) -> [u8; 32] {
        let mut t = Transcript::new(PURPOSE_OFFER);
        t.field(1, Some(self.offer_id.as_bytes()));
        t.field(2, Some(self.target_node_id.as_bytes()));
        t.field(3, Some(self.target_key_id.as_bytes()));
        t.field(4, Some(self.boot_id.as_bytes()));
        t.field(5, Some(self.action.as_bytes()));
        t.field(6, Some(&self.canonical_args_hash));
        t.field(7, Some(&self.state_revision.to_be_bytes()));
        t.field(8, Some(&[self.risk_class as u8 + 1]));
        t.count(9, self.display_fields.len());
        for field in &self.display_fields {
            t.sized(field.label.as_bytes());
            t.sized(field.value.as_bytes());
        }
        t.field(
            10,
            self.unverified_agent_reason.as_deref().map(str::as_bytes),
        );
        t.field(11, self.sink_digest.as_ref().map(|d| d.as_slice()));
        t.field(12, Some(self.requester.machine.as_bytes()));
        t.field(13, Some(self.requester.thread_id.as_str().as_bytes()));
        t.field(14, Some(self.requester.run_id.as_str().as_bytes()));
        t.field(15, Some(self.requester.origin.tag()));
        t.field(16, Some(&self.nonce));
        t.field(17, Some(&self.expires_at_ms.to_be_bytes()));
        t.hash()
    }

    /// The bytes the target signs.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut t = Transcript::new(PURPOSE_OFFER_SIGNATURE);
        t.field(1, Some(&self.offer_hash()));
        t.0
    }
}

impl ApprovalRequester {
    pub fn validate(&self) -> Result<(), ApprovalFormatError> {
        check_identifier("requester.machine", &self.machine, MAX_APPROVAL_ID_CHARS)?;
        check_identifier(
            "requester.threadId",
            self.thread_id.as_str(),
            MAX_APPROVAL_ID_CHARS,
        )?;
        check_identifier(
            "requester.runId",
            self.run_id.as_str(),
            MAX_APPROVAL_ID_CHARS,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HumanApprovalDecision {
    Approve,
    Reject,
}

/// How the signing key is released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UvMethod {
    /// Explicit in-app confirmation on the unlocked paired device (owner decision 2026-12-29:
    /// sufficient user presence for R1–R4 remote approvals; Face ID / Touch ID hardware binding
    /// is permanently retired).
    InAppConfirmation,
    /// Legacy wire variant (owner decision 2026-12-29 permanently retired mandatory biometric
    /// hardware binding; kept for wire compatibility with existing test vectors).
    BiometryCurrentSet,
    /// Legacy Android key-store auth-per-use variant (kept for wire compatibility).
    AndroidAuthPerUse,
    /// The key signs without asking. It proves which device answered, and says nothing about a person.
    DeviceKey,
}

impl UvMethod {
    pub fn proves_user_presence(self) -> bool {
        match self {
            Self::InAppConfirmation | Self::BiometryCurrentSet | Self::AndroidAuthPerUse => true,
            Self::DeviceKey => false,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::InAppConfirmation => "in_app_confirmation",
            Self::BiometryCurrentSet => "biometry_current_set",
            Self::AndroidAuthPerUse => "android_auth_per_use",
            Self::DeviceKey => "device_key",
        }
    }
}

/// A person's answer to one offer, signed on their device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionApproval {
    #[serde(with = "hex_bytes")]
    #[ts(type = "string")]
    #[schemars(with = "String")]
    pub offer_hash: [u8; 32],
    pub decision: HumanApprovalDecision,
    /// [approval_key_id] of the signing key.
    pub approver_key_id: String,
    pub uv_method: UvMethod,
    /// Ed25519 signature over [ActionApproval::signing_bytes].
    #[serde(with = "hex_signature")]
    #[ts(type = "string")]
    #[schemars(with = "String")]
    pub signature: Vec<u8>,
}

impl ActionApproval {
    /// The bytes the person's device signs.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut t = Transcript::new(PURPOSE_APPROVAL);
        t.field(1, Some(&self.offer_hash));
        t.field(
            2,
            Some(match self.decision {
                HumanApprovalDecision::Approve => b"approve",
                HumanApprovalDecision::Reject => b"reject",
            }),
        );
        t.field(3, Some(self.approver_key_id.as_bytes()));
        t.field(4, Some(self.uv_method.as_str().as_bytes()));
        t.0
    }
}

/// One exact thing a lease allows.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeaseKey {
    pub node_id: String,
    pub action: String,
    /// What the action touches, named by the target machine from the arguments.
    pub subject: String,
}

/// One entry of [ScopedTaskLease::grants] on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeaseGrant {
    pub key: LeaseKey,
    pub uses: u8,
}

/// Everything the approval of a lease covers. The person reads the grants and the time limit. plan_hash only ties the
/// lease to a plan, whose text is not part of the offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseTerms {
    pub lease_id: String,
    pub plan_hash: [u8; 32],
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub grants: BTreeMap<LeaseKey, u8>,
    pub expires_at_ms: i64,
}

impl LeaseTerms {
    pub fn validate(&self) -> Result<(), ApprovalFormatError> {
        check_identifier("leaseId", &self.lease_id, MAX_APPROVAL_ID_CHARS)?;
        check_identifier("threadId", self.thread_id.as_str(), MAX_APPROVAL_ID_CHARS)?;
        check_identifier("runId", self.run_id.as_str(), MAX_APPROVAL_ID_CHARS)?;
        check_time("expiresAtMs", self.expires_at_ms)?;
        if self.grants.is_empty() || self.grants.len() > MAX_LEASE_GRANTS {
            return Err(ApprovalFormatError("grants"));
        }
        for (key, uses) in &self.grants {
            check_identifier("grants.nodeId", &key.node_id, MAX_APPROVAL_ID_CHARS)?;
            check_identifier("grants.action", &key.action, MAX_APPROVAL_ACTION_CHARS)?;
            check_text("grants.subject", &key.subject, MAX_DISPLAY_VALUE_CHARS)?;
            if *uses == 0 {
                return Err(ApprovalFormatError("grants.uses"));
            }
        }
        Ok(())
    }

    /// The canonical_args_hash of the offer that opens this lease.
    pub fn terms_hash(&self) -> [u8; 32] {
        let mut t = Transcript::new(PURPOSE_LEASE);
        t.field(1, Some(self.lease_id.as_bytes()));
        t.field(2, Some(&self.plan_hash));
        t.field(3, Some(self.thread_id.as_str().as_bytes()));
        t.field(4, Some(self.run_id.as_str().as_bytes()));
        t.count(5, self.grants.len());
        for (key, uses) in &self.grants {
            t.sized(key.node_id.as_bytes());
            t.sized(key.action.as_bytes());
            t.sized(key.subject.as_bytes());
            t.0.push(*uses);
        }
        t.field(6, Some(&self.expires_at_ms.to_be_bytes()));
        t.hash()
    }

    pub fn approved_by(self, approver_sig: ActionApproval) -> ScopedTaskLease {
        ScopedTaskLease {
            lease_id: self.lease_id,
            plan_hash: self.plan_hash,
            thread_id: self.thread_id,
            run_id: self.run_id,
            grants: self.grants,
            approver_sig,
            expires_at_ms: self.expires_at_ms,
        }
    }
}

/// A person's approval of a counted set of actions for one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopedTaskLease {
    pub lease_id: String,
    #[serde(with = "hex_bytes")]
    #[ts(type = "string")]
    #[schemars(with = "String")]
    pub plan_hash: [u8; 32],
    pub thread_id: ThreadId,
    pub run_id: RunId,
    /// Uses left to give out when the lease starts. A list on the wire, each key at most once.
    #[serde(with = "grant_list")]
    #[ts(as = "Vec<LeaseGrant>")]
    #[schemars(with = "Vec<LeaseGrant>")]
    pub grants: BTreeMap<LeaseKey, u8>,
    pub approver_sig: ActionApproval,
    pub expires_at_ms: i64,
}

impl ScopedTaskLease {
    pub fn terms(&self) -> LeaseTerms {
        LeaseTerms {
            lease_id: self.lease_id.clone(),
            plan_hash: self.plan_hash,
            thread_id: self.thread_id.clone(),
            run_id: self.run_id.clone(),
            grants: self.grants.clone(),
            expires_at_ms: self.expires_at_ms,
        }
    }
}

/// Id of an Ed25519 signing key: the first 16 bytes of its SHA-256, in hex.
pub fn approval_key_id(public_key: &[u8; 32]) -> String {
    to_hex(&Sha256::digest(public_key)[..16])
}

/// Hash of one call's arguments. Object keys are sorted by their UTF-8 bytes, and an integer, a float and a string never
/// share an encoding. Refuses arguments nested more than 32 levels deep, or whose encoding here is over 64 KiB.
pub fn canonical_args_hash(action: &str, args: &Value) -> Result<[u8; 32], ApprovalFormatError> {
    let mut t = Transcript::new(PURPOSE_ARGS);
    t.field(1, Some(action.as_bytes()));
    write_value(&mut t, args, 0)?;
    Ok(t.hash())
}

fn write_value(t: &mut Transcript, value: &Value, depth: usize) -> Result<(), ApprovalFormatError> {
    if depth > MAX_ARGS_DEPTH {
        return Err(ApprovalFormatError("args depth"));
    }
    match value {
        Value::Null => t.0.push(b'n'),
        Value::Bool(b) => t.0.extend_from_slice(&[b'b', u8::from(*b)]),
        Value::Number(n) => {
            if let Some(int) = n.as_i64() {
                t.0.push(b'i');
                t.sized(int.to_string().as_bytes());
            } else if let Some(int) = n.as_u64() {
                t.0.push(b'i');
                t.sized(int.to_string().as_bytes());
            } else {
                let float = n.as_f64().ok_or(ApprovalFormatError("args number"))?;
                t.0.push(b'f');
                t.0.extend_from_slice(&float.to_bits().to_be_bytes());
            }
        }
        Value::String(s) => {
            t.0.push(b's');
            t.sized_args(s)?;
        }
        Value::Array(items) => {
            t.0.push(b'a');
            t.length(items.len());
            for item in items {
                write_value(t, item, depth + 1)?;
            }
        }
        Value::Object(map) => {
            t.0.push(b'o');
            t.length(map.len());
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            for (key, item) in entries {
                t.sized_args(key)?;
                write_value(t, item, depth + 1)?;
            }
        }
    }
    if t.0.len() > MAX_ARGS_BYTES {
        return Err(ApprovalFormatError("args size"));
    }
    Ok(())
}

/// Every part is a number or carries its length, so two different values never give the same bytes.
struct Transcript(Vec<u8>);

impl Transcript {
    fn new(purpose: &str) -> Self {
        let mut t = Self(Vec::with_capacity(512));
        t.sized(purpose.as_bytes());
        t
    }

    fn length(&mut self, len: usize) {
        self.0.extend_from_slice(&(len as u64).to_be_bytes());
    }

    fn sized(&mut self, bytes: &[u8]) {
        self.length(bytes.len());
        self.0.extend_from_slice(bytes);
    }

    fn sized_args(&mut self, text: &str) -> Result<(), ApprovalFormatError> {
        if text.len() > MAX_ARGS_BYTES {
            return Err(ApprovalFormatError("args size"));
        }
        self.sized(text.as_bytes());
        Ok(())
    }

    fn field(&mut self, number: u8, value: Option<&[u8]>) {
        self.0
            .extend_from_slice(&[number, u8::from(value.is_some())]);
        self.sized(value.unwrap_or_default());
    }

    fn count(&mut self, number: u8, len: usize) {
        self.0.extend_from_slice(&[number, 1]);
        self.length(len);
    }

    fn hash(&self) -> [u8; 32] {
        Sha256::digest(&self.0).into()
    }
}

pub fn check_identifier(
    field: &'static str,
    value: &str,
    max: usize,
) -> Result<(), ApprovalFormatError> {
    let known = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-');
    if value.is_empty() || value.len() > max || !value.bytes().all(known) {
        return Err(ApprovalFormatError(field));
    }
    Ok(())
}

/// Text a person decides by: [check_visible], and no run of spaces that could push the rest out of view.
pub fn check_text(field: &'static str, value: &str, max: usize) -> Result<(), ApprovalFormatError> {
    if value.contains("  ") {
        return Err(ApprovalFormatError(field));
    }
    check_visible(field, value, max)
}

/// Control characters and those that show nothing, look like a blank or change the order of the text around them.
pub fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}'
            | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{2800}' | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}'
            | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}')
}

/// Not blank, bounded, and without characters that hide or reorder text.
fn check_visible(field: &'static str, value: &str, max: usize) -> Result<(), ApprovalFormatError> {
    if value.trim().is_empty()
        || value.chars().count() > max
        || value
            .chars()
            .any(|c| is_invisible(c) || (c.is_whitespace() && c != ' '))
    {
        return Err(ApprovalFormatError(field));
    }
    Ok(())
}

pub fn check_display_fields(fields: &[ApprovalDisplayField]) -> Result<(), ApprovalFormatError> {
    if fields.is_empty() || fields.len() > MAX_DISPLAY_FIELDS {
        return Err(ApprovalFormatError("displayFields"));
    }
    for field in fields {
        check_text("displayFields.label", &field.label, MAX_DISPLAY_LABEL_CHARS)?;
        check_text("displayFields.value", &field.value, MAX_DISPLAY_VALUE_CHARS)?;
    }
    Ok(())
}

fn check_time(field: &'static str, ms: i64) -> Result<(), ApprovalFormatError> {
    match u64::try_from(ms) {
        Ok(ms) if ms > 0 && ms <= MAX_APPROVAL_INTEGER => Ok(()),
        _ => Err(ApprovalFormatError(field)),
    }
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 15)] as char);
    }
    out
}

/// Lowercase only, so one value has one spelling.
fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let text = text.as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (byte, pair) in out.iter_mut().zip(text.chunks_exact(2)) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer, const N: usize>(v: &[u8; N], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::to_hex(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        d: D,
    ) -> Result<[u8; N], D::Error> {
        let text = String::deserialize(d)?;
        super::from_hex(&text)
            .ok_or_else(|| D::Error::custom(format_args!("expected {N} bytes in lowercase hex")))
    }
}

mod hex_bytes_opt {
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<[u8; 32]>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(v) => super::hex_bytes::serialize(v, s),
            None => s.serialize_none(),
        }
    }

    /// An absent field is None through serde's default. null is refused.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[u8; 32]>, D::Error> {
        super::hex_bytes::deserialize(d).map(Some)
    }
}

mod hex_signature {
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::to_hex(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        super::hex_bytes::deserialize::<D, 64>(d).map(Vec::from)
    }
}

mod grant_list {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    use super::{LeaseGrant, LeaseKey, MAX_LEASE_GRANTS};

    pub fn serialize<S: Serializer>(v: &BTreeMap<LeaseKey, u8>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(v.iter().map(|(key, uses)| LeaseGrant {
            key: key.clone(),
            uses: *uses,
        }))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<LeaseKey, u8>, D::Error> {
        let list = Vec::<LeaseGrant>::deserialize(d)?;
        if list.len() > MAX_LEASE_GRANTS {
            return Err(D::Error::custom("too many lease grants"));
        }
        let mut out = BTreeMap::new();
        for grant in list {
            if grant.uses == 0 || out.insert(grant.key, grant.uses).is_some() {
                return Err(D::Error::custom("a lease grant is repeated or has no uses"));
            }
        }
        Ok(out)
    }
}
