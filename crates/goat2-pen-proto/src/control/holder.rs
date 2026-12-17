//! Ops on a service registration's connection (pen/internal/daemon/clientops.go): service.clients,
//! service.clients.vouch, service.invite and service.invite.cancel, decoded and refused as handleOp does up to the
//! first registration state it reads, and the answer lines.

use super::godecode::{GoDecode, GoStruct};
use super::gojson::{self, Error, Value};
use super::strict;
use crate::tokens::{decode_key32, decode_secret32, valid_id, valid_invite_id};
use serde::Serialize;
use std::collections::BTreeSet;
use zeroize::Zeroizing;

/// opLineCap: an op line is at most this many bytes with its LF (clientops.go:22).
pub const OP_LINE_CAP: usize = 4096;
/// maxClients (clientops.go:23).
pub const MAX_CLIENTS: usize = 8;
/// inviteBudget: handshakes one service invite allows (clientops.go:24).
pub const INVITE_BUDGET: u32 = 4;
/// maxInviteAhead in nanoseconds (clientops.go:25).
pub const MAX_INVITE_AHEAD_NS: i128 = 10 * 60 * 1_000_000_000;
/// maxSafeInteger (clientops.go:26).
pub const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;
/// Op names (clientops.go:27-33).
pub const CLIENTS_OP: &str = "service.clients";
/// See [CLIENTS_OP].
pub const INVITE_OP: &str = "service.invite";
/// See [CLIENTS_OP].
pub const CANCEL_OP: &str = "service.invite.cancel";
/// See [CLIENTS_OP].
pub const VOUCH_OP: &str = "service.clients.vouch";
/// The only service whose registration holds clients and invites.
pub const CLIENTS_SERVICE: &str = "goat2";
/// Refusal of an op on another registration.
pub const REFUSED_NOT_GOAT: &str = "only the goat2 registration holds clients and invites";
/// Refusal once the registration ended or was replaced.
pub const REFUSED_REPLACED: &str = "the registration ended";
/// Refusal of an op line that is not one object with distinct members.
pub const REFUSED_NOT_OBJECT: &str = "not one JSON object with distinct members";
/// Refusal of an unknown op.
pub const REFUSED_UNKNOWN_OP: &str = "unknown op";
/// Refusals that need the registration's state (clientops.go:298, 361, 410-436, 485-492).
pub const REFUSED_GEN_NOT_APPLIED: &str = "gen is not the list applied on this registration";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_GEN_NOT_RISING: &str =
    "gen does not rise above the last list applied on this registration";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_ACCOUNT_DELETING: &str = "account deletion is in progress";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_CLIENT_SELF: &str = "a client key is this node's key";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_CLIENT_MEMBER: &str = "a client key is a member's";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_CLIENT_REVOKED: &str = "a client key is a revoked member's";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_SIGN_SELF: &str = "a client signPub is this node's key";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_SIGN_MEMBER: &str = "a client signPub is a member's";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_SIGN_REVOKED: &str = "a client signPub is a revoked member's";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_INVITE_WINDOW: &str = "expiresAt is not within the next 10 minutes";
/// See [REFUSED_GEN_NOT_APPLIED].
pub const REFUSED_INVITE_HELD: &str = "the registration holds an invite with this id";

/// The gen or id a refusal repeats from the op line (clientops.go:241-252).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Extra {
    /// service.clients and service.clients.vouch: a valid gen.
    #[serde(rename = "gen", skip_serializing_if = "Option::is_none")]
    pub generation: Option<i64>,
    /// service.invite and service.invite.cancel: a valid id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Serialize)]
struct RefusalLine<'a> {
    #[serde(flatten)]
    extra: &'a Extra,
    op: &'a str,
    reason: &'a str,
    t: &'static str,
}

/// opRefusal (clientops.go:127-134): {"t":"refused","op":...,"reason":...} with the extra members, keys sorted.
pub fn refusal_line(op: &str, extra: &Extra, reason: &str) -> Vec<u8> {
    super::goencode::json_line(&RefusalLine {
        extra,
        op,
        reason,
        t: "refused",
    })
}

/// One client of a service.clients list (clientops.go:73-77).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HolderClient {
    /// 26 base32 characters.
    pub id: String,
    /// Canonical base64url Noise key.
    pub noise_pub: String,
    /// Optional canonical base64url signing key ("" when absent).
    pub sign_pub: String,
}

/// A decoded op. Debug never prints an invite's PSK.
#[derive(Clone, Eq, PartialEq)]
pub enum HolderOp {
    /// service.clients: a new list at gen.
    Clients {
        /// The list's generation.
        generation: i64,
        /// At most [MAX_CLIENTS], distinct ids, Noise keys and signing keys.
        clients: Vec<HolderClient>,
    },
    /// service.clients.vouch for the list at gen.
    Vouch {
        /// The list's generation.
        generation: i64,
    },
    /// service.invite.
    Invite {
        /// 16 base64url characters.
        id: String,
        /// The pairing PSK, wiped when dropped.
        psk: Zeroizing<[u8; 32]>,
        /// Expiry, Unix ms (check it with [invite_window_ok]).
        expires_at_ms: i64,
    },
    /// service.invite.cancel.
    Cancel {
        /// 16 base64url characters.
        id: String,
    },
}

impl std::fmt::Debug for HolderOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Clients {
                generation,
                clients,
            } => f
                .debug_struct("Clients")
                .field("generation", generation)
                .field("clients", clients)
                .finish(),
            Self::Vouch { generation } => f
                .debug_struct("Vouch")
                .field("generation", generation)
                .finish(),
            Self::Invite {
                id, expires_at_ms, ..
            } => f
                .debug_struct("Invite")
                .field("id", id)
                .field("psk", &"<redacted>")
                .field("expires_at_ms", expires_at_ms)
                .finish(),
            Self::Cancel { id } => f.debug_struct("Cancel").field("id", id).finish(),
        }
    }
}

impl HolderOp {
    /// The op's name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Clients { .. } => CLIENTS_OP,
            Self::Vouch { .. } => VOUCH_OP,
            Self::Invite { .. } => INVITE_OP,
            Self::Cancel { .. } => CANCEL_OP,
        }
    }
}

/// A decoded op with the extra its refusals carry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedOp {
    /// The op.
    pub op: HolderOp,
    /// What a refusal repeats.
    pub extra: Extra,
}

/// What the decoder needs from the daemon.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HolderContext {
    /// The registration's service is goat2.
    pub goat2: bool,
    /// An account deletion is in progress.
    pub account_deleting: bool,
}

/// positiveInteger (clientops.go:62-72): a JSON integer from 1 to 2^53-1, spelled with no sign, fraction or
/// exponent and at most 16 digits.
pub fn positive_integer(value: Option<&Value>) -> Option<i64> {
    let Some(Value::Number(spelling)) = value else {
        return None;
    };
    let bytes = spelling.as_bytes();
    let shaped = spelling == "0"
        || (matches!(bytes.first(), Some(b'1'..=b'9'))
            && bytes.len() <= 16
            && bytes.iter().all(u8::is_ascii_digit));
    let n: i64 = spelling.parse().ok().filter(|_| shaped)?;
    (1..=MAX_SAFE_INTEGER).contains(&n).then_some(n)
}

/// strictjson.Unmarshal plus every member present (clientops.go:113-125).
fn exact<T: GoStruct>(dst: &mut T, value: &Value) -> Result<(), Error> {
    strict::unmarshal(dst, value)?;
    if strict::keys(value)?.len() == T::FIELDS.len() {
        Ok(())
    } else {
        Err(Error)
    }
}

/// A json.RawMessage member: any value. The decoders read it back from the line's members ([member]), borrowed, so
/// no subtree is copied.
#[derive(Default)]
struct Raw;

impl GoDecode for Raw {
    fn go_decode(&mut self, _: &Value) -> Result<(), Error> {
        Ok(())
    }
}

/// A member of an object strict decoding accepted: names are exact and distinct, so the name finds the one value.
fn member<'v>(value: &'v Value, name: &str) -> Option<&'v Value> {
    match value {
        Value::Object(members) => members.iter().find(|(key, _)| key == name).map(|(_, v)| v),
        _ => None,
    }
}

#[derive(Default)]
struct OpVouch(String, Raw);
impl GoStruct for OpVouch {
    const FIELDS: &'static [&'static str] = &["op", "gen"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.0.go_decode(value),
            _ => self.1.go_decode(value),
        }
    }
}

/// []json.RawMessage: null or an array of any values (read back with [member]).
#[derive(Default)]
struct RawList;

impl GoDecode for RawList {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        match value {
            Value::Null | Value::Array(_) => Ok(()),
            _ => Err(Error),
        }
    }
}

#[derive(Default)]
struct OpClients(String, Raw, RawList);
impl GoStruct for OpClients {
    const FIELDS: &'static [&'static str] = &["op", "gen", "clients"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.0.go_decode(value),
            1 => self.1.go_decode(value),
            _ => self.2.go_decode(value),
        }
    }
}

#[derive(Default)]
struct OpClient(HolderClient);
impl GoStruct for OpClient {
    const FIELDS: &'static [&'static str] = &["id", "noisePub", "signPub"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.0.id.go_decode(value),
            1 => self.0.noise_pub.go_decode(value),
            _ => self.0.sign_pub.go_decode(value),
        }
    }
}

#[derive(Default)]
struct OpInvite(String, String, Zeroizing<String>, Raw);
impl GoStruct for OpInvite {
    const FIELDS: &'static [&'static str] = &["op", "id", "psk", "expiresAt"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.0.go_decode(value),
            1 => self.1.go_decode(value),
            2 => (*self.2).go_decode(value),
            _ => self.3.go_decode(value),
        }
    }
}

#[derive(Default)]
struct OpCancel(String, String);
impl GoStruct for OpCancel {
    const FIELDS: &'static [&'static str] = &["op", "id"];
    fn decode_field(&mut self, index: usize, value: &Value) -> Result<(), Error> {
        match index {
            0 => self.0.go_decode(value),
            _ => self.1.go_decode(value),
        }
    }
}

/// decodeOpClient (clientops.go:79-103): strict, with id and noisePub present.
fn decode_client(value: &Value) -> Result<HolderClient, Error> {
    let mut client = OpClient::default();
    strict::unmarshal(&mut client, value)?;
    let names = strict::keys(value)?;
    let has = |field: &str| names.iter().any(|(name, _)| name == field);
    if has("id") && has("noisePub") {
        Ok(client.0)
    } else {
        Err(Error)
    }
}

/// handleOp and the op functions up to the first registration state they read (clientops.go:226-262, 280-292,
/// 305-345, 459-479, 505-511). Err is the refusal line.
pub fn parse_op(line: &[u8], context: HolderContext) -> Result<ParsedOp, Vec<u8>> {
    let none = Extra::default();
    let Ok(value) = gojson::parse(line) else {
        return Err(refusal_line("", &none, REFUSED_NOT_OBJECT));
    };
    let Ok(members) = strict::keys(&value) else {
        return Err(refusal_line("", &none, REFUSED_NOT_OBJECT));
    };
    let top = |name: &str| members.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    let op = match top("op") {
        Some(Value::String(op)) => op.as_str(),
        _ => "",
    };
    if ![CLIENTS_OP, INVITE_OP, CANCEL_OP, VOUCH_OP].contains(&op) {
        return Err(refusal_line("", &none, REFUSED_UNKNOWN_OP));
    }
    let mut extra = Extra::default();
    if op == CLIENTS_OP || op == VOUCH_OP {
        extra.generation = positive_integer(top("gen"));
    } else if let Some(Value::String(id)) = top("id")
        && valid_invite_id(id)
    {
        extra.id = Some(id.clone());
    }
    let refuse = |reason: &str| Err(refusal_line(op, &extra, reason));
    if !context.goat2 {
        return refuse(REFUSED_NOT_GOAT);
    }
    let op = match op {
        VOUCH_OP => {
            let mut o = OpVouch::default();
            if exact(&mut o, &value).is_err() {
                return refuse("the op's members are not exactly op and gen");
            }
            let Some(generation) = positive_integer(member(&value, "gen")) else {
                return refuse("gen is not an integer from 1 to 2^53-1");
            };
            HolderOp::Vouch { generation }
        }
        CLIENTS_OP => {
            let mut o = OpClients::default();
            let list = match (exact(&mut o, &value), member(&value, "clients")) {
                (Ok(()), Some(Value::Array(list))) => list,
                _ => return refuse("the op's members are not exactly op, gen and clients"),
            };
            let Some(generation) = positive_integer(member(&value, "gen")) else {
                return refuse("gen is not an integer from 1 to 2^53-1");
            };
            if context.account_deleting && !list.is_empty() {
                return refuse(REFUSED_ACCOUNT_DELETING);
            }
            if list.len() > MAX_CLIENTS {
                return refuse("a list holds at most 8 clients");
            }
            let (mut ids, mut noises, mut signs) =
                (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
            let mut clients = Vec::with_capacity(list.len());
            for raw in list {
                let Ok(client) = decode_client(raw) else {
                    return refuse("a client must have id, noisePub, and optional signPub");
                };
                if !valid_id(&client.id) || ids.contains(&client.id) {
                    return refuse("a client id is not 26 base32 characters, or repeats");
                }
                if decode_key32(&client.noise_pub).is_none() {
                    return refuse("a client key is not canonical base64url");
                }
                if noises.contains(&client.noise_pub) {
                    return refuse("a client key repeats");
                }
                if !client.sign_pub.is_empty() {
                    if decode_key32(&client.sign_pub).is_none() {
                        return refuse("a client signPub is not canonical base64url");
                    }
                    if !signs.insert(client.sign_pub.clone()) {
                        return refuse("a client signPub repeats");
                    }
                }
                ids.insert(client.id.clone());
                noises.insert(client.noise_pub.clone());
                clients.push(client);
            }
            HolderOp::Clients {
                generation,
                clients,
            }
        }
        INVITE_OP => {
            if context.account_deleting {
                return refuse(REFUSED_ACCOUNT_DELETING);
            }
            let mut o = OpInvite::default();
            if exact(&mut o, &value).is_err() {
                return refuse("the op's members are not exactly op, id, psk and expiresAt");
            }
            if !valid_invite_id(&o.1) {
                return refuse("the invite id is not 16 base64url characters");
            }
            let Some(psk) = decode_secret32(&o.2) else {
                return refuse("the psk is not canonical base64url of 32 bytes");
            };
            let Some(expires_at_ms) = positive_integer(member(&value, "expiresAt")) else {
                return refuse("expiresAt is not an integer of milliseconds");
            };
            HolderOp::Invite {
                id: o.1,
                psk,
                expires_at_ms,
            }
        }
        _ => {
            let mut o = OpCancel::default();
            if exact(&mut o, &value).is_err() || !valid_invite_id(&o.1) {
                return refuse("the op's members are not exactly op and a 16-character id");
            }
            HolderOp::Cancel { id: o.1 }
        }
    };
    Ok(ParsedOp { op, extra })
}

/// opInvite's window (clientops.go:485-487): expiresAt after now and at most 10 minutes ahead; now is Unix ns.
pub fn invite_window_ok(expires_at_ms: i64, now_unix_ns: i128) -> bool {
    let expires = i128::from(expires_at_ms) * 1_000_000;
    expires > now_unix_ns && expires - now_unix_ns <= MAX_INVITE_AHEAD_NS
}

fn line<T: Serialize>(value: &T) -> Vec<u8> {
    super::goencode::json_line(value)
}

/// {"t":"clients","gen":gen} (clientops.go:383).
pub fn clients_line(generation: i64) -> Vec<u8> {
    #[derive(Serialize)]
    struct L {
        #[serde(rename = "gen")]
        generation: i64,
        t: &'static str,
    }
    line(&L {
        generation,
        t: "clients",
    })
}

/// {"t":"vouched","gen":gen} (clientops.go:302).
pub fn vouched_line(generation: i64) -> Vec<u8> {
    #[derive(Serialize)]
    struct L {
        #[serde(rename = "gen")]
        generation: i64,
        t: &'static str,
    }
    line(&L {
        generation,
        t: "vouched",
    })
}

/// {"t":"invite","id":id,"direct":[...]} (clientops.go:495); direct is never null.
pub fn invite_line(id: &str, direct: &[String]) -> Vec<u8> {
    #[derive(Serialize)]
    struct L<'a> {
        direct: &'a [String],
        id: &'a str,
        t: &'static str,
    }
    line(&L {
        direct,
        id,
        t: "invite",
    })
}

/// What a cancelled service invite was (clientops.go:510-519).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelledWas {
    /// No invite with this id.
    Absent,
    /// It was used up.
    Burned,
    /// It was live.
    Live,
}

/// {"t":"invite-cancelled","id":id,"was":...} (clientops.go:520).
pub fn invite_cancelled_line(id: &str, was: CancelledWas) -> Vec<u8> {
    #[derive(Serialize)]
    struct L<'a> {
        id: &'a str,
        t: &'static str,
        was: &'static str,
    }
    let was = match was {
        CancelledWas::Absent => "absent",
        CancelledWas::Burned => "burned",
        CancelledWas::Live => "live",
    };
    line(&L {
        id,
        t: "invite-cancelled",
        was,
    })
}

/// {"t":"invite-exhausted"|"invite-burned","id":id} (clients.go:282, 326).
pub fn invite_spent_line(id: &str, burned: bool) -> Vec<u8> {
    #[derive(Serialize)]
    struct L<'a> {
        id: &'a str,
        t: &'static str,
    }
    let t = if burned {
        "invite-burned"
    } else {
        "invite-exhausted"
    };
    line(&L { id, t })
}
