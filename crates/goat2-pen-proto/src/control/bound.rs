//! Bound-invite ops (pen/internal/daemon/boundinvite.go): detection before Request decoding, the strict request and
//! reference decoders, validRef and boundExpiry, and the invite.cancel / invite.ack answer.

use super::godecode::{GoDecode, GoStruct, field_index};
use super::gojson::{self, Error, Value};
use super::strict;
use crate::tokens::{Subject, valid_invite_id, valid_mint_id};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// errBadRequest (boundinvite.go:97).
pub const ERR_BAD_REQUEST: &str = "bad request";
/// boundExpiry's refusals (boundinvite.go:199-214).
pub const ERR_MINT_WITH_EXPIRY: &str = "mintId and expiresAt go together";
/// See [ERR_MINT_WITH_EXPIRY].
pub const ERR_EXPIRY_AND_TTL: &str = "expiresAt replaces ttlMs; send one of them";
/// See [ERR_MINT_WITH_EXPIRY].
pub const ERR_EXPIRY_TOO_FAR: &str = "expiresAt is more than 24 hours ahead";
/// controlBound's refusal of a new invite while the account is being deleted (boundinvite.go:150-153).
pub const ERR_ACCOUNT_DELETING: &str = "account deletion is in progress";
/// maxBoundExpiry (boundinvite.go:190), in nanoseconds.
pub const MAX_BOUND_EXPIRY_NS: i128 = 24 * 3600 * 1_000_000_000;
/// The invite lifetime when none is given (control.go:739-742, boundinvite.go:216-219), in nanoseconds.
pub const DEFAULT_INVITE_TTL_NS: i64 = 10 * 60 * 1_000_000_000;

fn op_of(value: &Value) -> Result<String, Error> {
    let mut op = String::new();
    if let Value::Object(members) = value {
        for (name, value) in members {
            if field_index(name, &["op"]).is_some() {
                op.go_decode(value)?;
            }
        }
    } else if !matches!(value, Value::Null) {
        return Err(Error);
    }
    Ok(op)
}

/// boundOp (boundinvite.go:76-94): an invite carrying a subject, mintId or expiresAt member (null included), or
/// invite.cancel, invite.status or invite.ack. Member names match case-insensitively, as encoding/json does.
pub fn is_bound_op(line: &[u8]) -> bool {
    let Ok(value) = gojson::parse(line) else {
        return false;
    };
    let Ok(op) = op_of(&value) else {
        return false;
    };
    let present = match &value {
        Value::Object(members) => members
            .iter()
            .any(|(name, _)| field_index(name, &["subject", "mintId", "expiresAt"]).is_some()),
        _ => false,
    };
    matches!(
        op.as_str(),
        "invite.cancel" | "invite.status" | "invite.ack"
    ) || (op == "invite" && present)
}

/// presentMembers (boundinvite.go:222-236): the exact member names of the line, refusing a member whose last value
/// is null and a line that is not an object (a top-level null names none).
pub fn present_members(line: &[u8]) -> Result<BTreeSet<String>, Error> {
    let value = gojson::parse(line)?;
    let members = match &value {
        Value::Object(members) => members,
        Value::Null => return Ok(BTreeSet::new()),
        _ => return Err(Error),
    };
    let mut last = BTreeMap::new();
    for (name, value) in members {
        last.insert(name.as_str(), value);
    }
    if last.values().any(|value| matches!(value, Value::Null)) {
        return Err(Error);
    }
    Ok(last.into_keys().map(str::to_owned).collect())
}

impl GoDecode for Option<Subject> {
    /// mesh.Subject.UnmarshalJSON (pen/internal/mesh/bound.go:20-28): strictjson, replacing the whole subject.
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        struct Plain(Subject);
        impl GoStruct for Plain {
            const FIELDS: &'static [&'static str] = &["signPub", "noisePub", "name"];
            fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
                match index {
                    0 => self.0.sign_pub.go_decode(value),
                    1 => self.0.noise_pub.go_decode(value),
                    _ => self.0.name.go_decode(value),
                }
            }
        }
        if matches!(value, Value::Null) {
            *self = None;
            return Ok(());
        }
        let mut plain = Plain(Subject::default());
        strict::unmarshal(&mut plain, value)?;
        *self = Some(plain.0);
        Ok(())
    }
}

/// boundInviteRequest (boundinvite.go:47-56).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BoundInviteRequest {
    /// Always "invite".
    pub op: String,
    /// Lifetime in ms.
    pub ttl_ms: i64,
    /// Wait for the outcome.
    pub wait: bool,
    /// The one machine the invite admits.
    pub subject: Option<Subject>,
    /// The caller's mint id.
    pub mint_id: String,
    /// Absolute expiry in Unix ms, with mint_id.
    pub expires_at: i64,
}

impl GoStruct for BoundInviteRequest {
    const FIELDS: &'static [&'static str] =
        &["op", "ttlMs", "wait", "subject", "mintId", "expiresAt"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.op.go_decode(value),
            1 => self.ttl_ms.go_decode(value),
            2 => self.wait.go_decode(value),
            3 => self.subject.go_decode(value),
            4 => self.mint_id.go_decode(value),
            _ => self.expires_at.go_decode(value),
        }
    }
}

/// inviteRef (boundinvite.go:59-63).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InviteRef {
    /// The op.
    pub op: String,
    /// A bound invite's id.
    pub invite_id: String,
    /// The mint id that made it.
    pub mint_id: String,
}

impl GoStruct for InviteRef {
    const FIELDS: &'static [&'static str] = &["op", "inviteId", "mintId"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.op.go_decode(value),
            1 => self.invite_id.go_decode(value),
            _ => self.mint_id.go_decode(value),
        }
    }
}

/// validRef (boundinvite.go:240-249): exactly one of inviteId (12 bytes in canonical base64url) and mintId, valid.
pub fn valid_ref(reference: &InviteRef, has: &BTreeSet<String>) -> bool {
    let (id, mint) = (has.contains("inviteId"), has.contains("mintId"));
    if id == mint {
        return false;
    }
    if mint {
        valid_mint_id(&reference.mint_id)
    } else {
        valid_invite_id(&reference.invite_id)
    }
}

/// The ops that take an [InviteRef].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefOp {
    /// invite.cancel.
    Cancel,
    /// invite.status.
    Status,
    /// invite.ack.
    Ack,
}

/// A decoded bound-invite op.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BoundRequest {
    /// A bound invite and the member names its line carries.
    Invite {
        /// The request.
        request: BoundInviteRequest,
        /// presentMembers.
        has: BTreeSet<String>,
    },
    /// invite.cancel, invite.status or invite.ack.
    Ref {
        /// Which op.
        op: RefOp,
        /// The invite it names.
        reference: InviteRef,
    },
}

/// controlBound's decoding (boundinvite.go:99-160) of a line [is_bound_op] accepted, up to the first state it reads:
/// the error is the {"error"} message Go answers.
pub fn decode_bound(line: &[u8], account_deleting: bool) -> Result<BoundRequest, &'static str> {
    let value = gojson::parse(line).map_err(|Error| ERR_BAD_REQUEST)?;
    let op = op_of(&value).unwrap_or_default();
    let has = present_members(line).map_err(|Error| ERR_BAD_REQUEST)?;
    let ref_op = match op.as_str() {
        "invite" => None,
        "invite.status" => Some(RefOp::Status),
        "invite.ack" => Some(RefOp::Ack),
        _ => Some(RefOp::Cancel),
    };
    if let Some(op) = ref_op {
        let mut reference = InviteRef::default();
        if strict::unmarshal(&mut reference, &value).is_err() || !valid_ref(&reference, &has) {
            return Err(ERR_BAD_REQUEST);
        }
        return Ok(BoundRequest::Ref { op, reference });
    }
    if account_deleting {
        return Err(ERR_ACCOUNT_DELETING);
    }
    let mut request = BoundInviteRequest::default();
    if strict::unmarshal(&mut request, &value).is_err() || request.subject.is_none() {
        return Err(ERR_BAD_REQUEST);
    }
    Ok(BoundRequest::Invite { request, has })
}

/// An invite's expiry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expiry {
    /// The caller's absolute expiresAt, Unix ms.
    At(i64),
    /// now plus this many nanoseconds (Go's time.Duration, which can wrap for a huge ttlMs as Go's does).
    After(i64),
}

/// time.Duration(ttlMs) * time.Millisecond, 10 minutes when not positive (control.go:739-742).
pub fn invite_ttl_ns(ttl_ms: i64) -> i64 {
    let ttl = ttl_ms.wrapping_mul(1_000_000);
    if ttl <= 0 { DEFAULT_INVITE_TTL_NS } else { ttl }
}

/// boundExpiry (boundinvite.go:196-221); now is Unix nanoseconds.
pub fn bound_expiry(
    request: &BoundInviteRequest,
    has: &BTreeSet<String>,
    now_unix_ns: i128,
) -> Result<Expiry, &'static str> {
    if has.contains("mintId") != has.contains("expiresAt") {
        return Err(ERR_MINT_WITH_EXPIRY);
    }
    if has.contains("expiresAt") {
        if has.contains("ttlMs") {
            return Err(ERR_EXPIRY_AND_TTL);
        }
        if request.expires_at <= 0 || !valid_mint_id(&request.mint_id) {
            return Err(ERR_BAD_REQUEST);
        }
        if i128::from(request.expires_at) * 1_000_000 > now_unix_ns + MAX_BOUND_EXPIRY_NS {
            return Err(ERR_EXPIRY_TOO_FAR);
        }
        return Ok(Expiry::At(request.expires_at));
    }
    Ok(Expiry::After(invite_ttl_ns(request.ttl_ms)))
}

/// InviteCancelReply (boundinvite.go:66-71): invite.cancel answers t "invite-cancel", invite.ack "invite-ack".
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct InviteCancelReply {
    /// "invite-cancel" or "invite-ack".
    pub t: String,
    /// The invite id the request named.
    #[serde(rename = "inviteId", skip_serializing_if = "String::is_empty")]
    pub invite_id: String,
    /// The mint id the request named.
    #[serde(rename = "mintId", skip_serializing_if = "String::is_empty")]
    pub mint_id: String,
    /// The invite's state.
    pub state: String,
}

/// mesh.InviteStatus, the invite.status answer (pen/internal/mesh/invitestatus.go:9-18).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct InviteStatus {
    /// "invite-status".
    pub t: String,
    /// Invite id.
    #[serde(rename = "inviteId", skip_serializing_if = "String::is_empty")]
    pub invite_id: String,
    /// Mint id.
    #[serde(rename = "mintId", skip_serializing_if = "String::is_empty")]
    pub mint_id: String,
    /// State.
    pub state: String,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt", skip_serializing_if = "is_zero")]
    pub expires_at: i64,
    /// Nonce.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub nonce: String,
    /// The admit record.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub admit: String,
    /// Whether the subject is a member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<bool>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// A struct with only Go's op field.
#[derive(Default)]
pub(crate) struct OpOnly(pub(crate) String);

impl GoStruct for OpOnly {
    const FIELDS: &'static [&'static str] = &["op"];
    fn decode_field(&mut self, _: usize, value: &Value) -> Result<(), Error> {
        self.0.go_decode(value)
    }
}
