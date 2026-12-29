//! Encode replies with [super::goencode::line] in Go field order with `omitempty`, sorted map keys
//! and `null` for nil slices. `ls` and invite outcomes require `M` to serialize like `mesh.Member`
//! (`pen/internal/mesh/view.go:13-30`).

use super::request::Account;
use super::secret::Secret;
use serde::{Serialize, Serializer};
use std::collections::BTreeMap;

/// The Rust daemon's implementation marker (switch contract, blueprint "On the default path").
pub const IMPL_RUST: &str = "rust";

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

/// Serialize an empty Vec as null: Go appends these slices to a nil slice, which encodes as null.
fn null_if_empty<T: Serialize, S: Serializer>(
    items: &[T],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if items.is_empty() {
        serializer.serialize_none()
    } else {
        items.serialize(serializer)
    }
}

fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    super::goencode::encoder_line(value)
}

/// RelayTraffic (pen/internal/daemon/traffic.go:31-36).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RelayTraffic {
    /// Relay URL, "" for relays not in this node's list.
    pub url: String,
    #[serde(rename = "in")]
    pub bytes_in: u64,
    #[serde(rename = "out")]
    pub bytes_out: u64,
}

/// MemberTraffic (traffic.go:38-43).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct MemberTraffic {
    /// Bytes from the member.
    #[serde(rename = "in")]
    pub bytes_in: u64,
    /// Bytes to the member.
    #[serde(rename = "out")]
    pub bytes_out: u64,
    /// Per relay (built from nil: empty encodes as null).
    #[serde(serialize_with = "null_if_empty")]
    pub relays: Vec<RelayTraffic>,
}

/// LsMember (pen/internal/daemon/control.go:99-111): the member's own fields first (Go embedding).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct LsMember<M> {
    #[serde(flatten)]
    pub member: M,
    /// Noise key fingerprint.
    pub fingerprint: String,
    #[serde(rename = "self")]
    pub is_self: bool,
    pub online: bool,
    /// Last seen, Unix ms.
    #[serde(rename = "lastSeen", skip_serializing_if = "is_zero_i64")]
    pub last_seen: i64,
    #[serde(rename = "admittedByName", skip_serializing_if = "String::is_empty")]
    pub admitted_by_name: String,
    /// Relay of the last session.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub relay: String,
    #[serde(rename = "traffic24h", skip_serializing_if = "Option::is_none")]
    pub traffic_24h: Option<MemberTraffic>,
}

/// LsRevoked (control.go:113-117).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct LsRevoked<M> {
    #[serde(flatten)]
    pub member: M,
    #[serde(rename = "traffic24h", skip_serializing_if = "Option::is_none")]
    pub traffic_24h: Option<MemberTraffic>,
}

/// Unforgotten (control.go:150-155).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Unforgotten {
    #[serde(rename = "nodeId")]
    pub node_id: String,
    pub name: String,
    #[serde(rename = "loginUrl")]
    pub login_url: String,
}

/// LsReply (control.go:119-148), also the answer of join, adopt and a finished join.code.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct LsReply<M> {
    #[serde(rename = "self")]
    pub self_id: String,
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    /// Relay URL.
    pub relay: String,
    pub uplink: String,
    /// Members (built from nil: empty encodes as null).
    #[serde(serialize_with = "null_if_empty")]
    pub members: Vec<LsMember<M>>,
    /// Revoked keys (made empty: encodes as []).
    pub revoked: Vec<LsRevoked<M>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    pub locked: bool,
    /// Pending requests.
    pub pending: i64,
    /// Machines the login service still lists.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unforgotten: Vec<Unforgotten>,
    /// Last failed save.
    #[serde(rename = "saveError", skip_serializing_if = "String::is_empty")]
    pub save_error: String,
    pub records: i64,
    /// Unreadable sshd host key files.
    #[serde(rename = "hostKeysError", skip_serializing_if = "String::is_empty")]
    pub host_keys_error: String,
    /// Bytes of the last 24 hours per relay.
    #[serde(rename = "relays24h", skip_serializing_if = "Vec::is_empty")]
    pub relays_24h: Vec<RelayTraffic>,
    /// Start of those totals, ms.
    #[serde(rename = "trafficSince", skip_serializing_if = "is_zero_i64")]
    pub traffic_since: i64,
    /// 1: this daemon counts accepted named-service sessions.
    #[serde(rename = "trafficReading", skip_serializing_if = "is_zero_i64")]
    pub traffic_reading: i64,
}

/// NameRef (control.go:165-169).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct NameRef {
    #[serde(rename = "nodeId")]
    pub node_id: String,
    pub name: String,
}

/// WatchLine, one line of op watch (control.go:157-163).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct WatchLine {
    /// "view".
    pub t: String,
    /// Unix ms.
    pub at: i64,
    /// Members, sorted.
    pub members: Vec<NameRef>,
    /// Revoked, sorted.
    pub revoked: Vec<NameRef>,
}

impl WatchLine {
    /// watchLine (control.go:178-181).
    pub fn line(at: i64, members: Vec<NameRef>, revoked: Vec<NameRef>) -> Vec<u8> {
        encode(&Self {
            t: "view".to_owned(),
            at,
            members,
            revoked,
        })
    }
}

/// RelayState (pen/internal/daemon/daemon.go:1121-1127).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RelayState {
    pub url: String,
    pub uplink: String,
    #[serde(rename = "rttMs", skip_serializing_if = "is_zero_i64")]
    pub rtt_ms: i64,
    /// When measured, Unix ms.
    #[serde(rename = "rttAt", skip_serializing_if = "is_zero_i64")]
    pub rtt_at: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
}

/// OwnerStatus (control.go:631-636).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct OwnerStatus {
    #[serde(rename = "ownerName")]
    pub owner_name: String,
    #[serde(rename = "accountId", skip_serializing_if = "String::is_empty")]
    pub account_id: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: i64,
}

/// SessionMeter (pen/internal/daemon/sessionmeter.go:12-21).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SessionMeter {
    pub account_id: String,
    pub peer_id: String,
    /// Handshake hash, hex.
    pub session_id: String,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub tx_packets: u64,
    pub rx_packets: u64,
    #[serde(skip_serializing_if = "is_false")]
    pub closed: bool,
}

/// `status`, `name`, `owner` and `reconnect` (control.go:594-629). Rust puts `impl` first. Go omits it.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Status {
    #[serde(rename = "impl", skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    #[serde(rename = "nodeId")]
    pub node_id: String,
    /// Noise key fingerprint.
    pub fingerprint: String,
    pub name: String,
    /// Relay URL.
    pub relay: String,
    /// Relay states (made empty: encodes as []).
    pub relays: Vec<RelayState>,
    pub uplink: String,
    #[serde(rename = "meshId")]
    pub mesh_id: String,
    pub members: i64,
    pub pid: i64,
    /// Direct listener.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub direct: String,
    #[serde(rename = "directError", skip_serializing_if = "String::is_empty")]
    pub direct_error: String,
    #[serde(rename = "directErrorCode", skip_serializing_if = "String::is_empty")]
    pub direct_error_code: String,
    #[serde(rename = "directMode", skip_serializing_if = "String::is_empty")]
    pub direct_mode: String,
    #[serde(rename = "lanAdvice", skip_serializing_if = "String::is_empty")]
    pub lan_advice: String,
    /// Build version.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<OwnerStatus>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionMeter>,
}

/// Rust `{"op":"status","continue":true}` returns `impl`, `version`, `pid`, `features` in order, under 4 KiB.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct CompactStatus {
    /// "rust".
    #[serde(rename = "impl")]
    pub implementation: String,
    pub version: String,
    pub pid: i64,
    pub features: Vec<String>,
}

/// InviteReply (control.go:700-712). Debug redacts the token and the commands that carry it.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct InviteReply {
    pub token: Secret,
    /// First relay.
    pub relay: String,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
    /// Install command.
    pub command: Secret,
    /// PowerShell install command.
    #[serde(rename = "windowsCommand")]
    pub windows_command: Secret,
    /// A bound invite's id.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// A bound invite's mint id.
    #[serde(rename = "mintId", skip_serializing_if = "String::is_empty")]
    pub mint_id: String,
}

/// What became of a waited invite (control.go:781-790, 795-812, 826-829).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InviteOutcome<M> {
    /// A join was admitted; delivered says whether the joiner got its records.
    Admitted {
        member: M,
        /// The joiner got its records.
        delivered: bool,
    },
    /// The invite was used, outcome unknown.
    Burned,
    Cancelled,
    Expired,
}

impl<M: Serialize> InviteOutcome<M> {
    /// The line, keys sorted as Go's `map[string]any`.
    pub fn line(&self) -> Vec<u8> {
        #[derive(Serialize)]
        struct Admitted<'a, M> {
            #[serde(skip_serializing_if = "Option::is_none")]
            delivered: Option<bool>,
            member: &'a M,
            t: &'static str,
        }
        #[derive(Serialize)]
        struct T {
            t: &'static str,
        }
        match self {
            Self::Admitted { member, delivered } => encode(&Admitted {
                delivered: (!delivered).then_some(false),
                member,
                t: "admitted",
            }),
            Self::Burned => encode(&T { t: "burned" }),
            Self::Cancelled => encode(&T { t: "cancelled" }),
            Self::Expired => encode(&T { t: "expired" }),
        }
    }
}

/// The error line when an invite's expiry cannot be recorded (control.go:801).
pub fn invite_expiry_error_line(err: &str) -> Vec<u8> {
    super::error_line(&format!("could not record the invite's expiry: {err}"))
}

/// The busy answer's error (servicedial.go:116).
pub const DIAL_BUSY_ERROR: &str = "too many service streams";
/// service.dial.direct with nothing to dial (servicedial.go:56).
pub const NO_DIRECT_PATH_CODE: &str = "no_direct_path";
/// service.dial.primary with nothing better (servicedial.go:63).
pub const NO_BETTER_PATH_CODE: &str = "no_better_path";

/// A service.dial* answer (pen/internal/daemon/servicedial.go:95-232), a Go `map[string]string`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DialReply {
    /// The stream is ready; the connection carries it next.
    Ready {
        node_id: String,
        noise_pub: String,
        path: String,
    },
    /// The dial failed, with a code for no_direct_path and no_better_path.
    Failed {
        /// Optional code.
        code: Option<String>,
        /// The error.
        error: String,
    },
    /// No dial slot: {"t":"busy","error":"too many service streams"}.
    Busy,
    /// Not a member, or this node left.
    Refused {
        /// The error.
        error: String,
    },
}

impl DialReply {
    /// The line. rust_impl adds "impl":"rust" to a ready answer (switch contract), sorted with the other keys.
    pub fn line(&self, rust_impl: bool) -> Vec<u8> {
        let mut map: BTreeMap<&str, &str> = BTreeMap::new();
        match self {
            Self::Ready {
                node_id,
                noise_pub,
                path,
            } => {
                map.extend([
                    ("t", "ready"),
                    ("nodeId", node_id),
                    ("noisePub", noise_pub),
                    ("path", path),
                ]);
                if rust_impl {
                    map.insert("impl", IMPL_RUST);
                }
            }
            Self::Failed { code, error } => {
                map.extend([("t", "failed"), ("error", error.as_str())]);
                if let Some(code) = code {
                    map.insert("code", code);
                }
            }
            Self::Busy => map.extend([("t", "busy"), ("error", DIAL_BUSY_ERROR)]),
            Self::Refused { error } => map.extend([("t", "refused"), ("error", error.as_str())]),
        }
        encode(&map)
    }
}

/// service.register's answer {"t":"registered","id","name","port"} (services.go:541), a Go `map[string]any`.
/// rust_impl adds "impl":"rust" (switch contract), sorted with the other keys.
pub fn registered_line(id: &str, name: &str, port: i64, rust_impl: bool) -> Vec<u8> {
    #[derive(Serialize)]
    struct L<'a> {
        id: &'a str,
        #[serde(rename = "impl", skip_serializing_if = "Option::is_none")]
        implementation: Option<&'static str>,
        name: &'a str,
        port: i64,
        t: &'static str,
    }
    encode(&L {
        id,
        implementation: rust_impl.then_some(IMPL_RUST),
        name,
        port,
        t: "registered",
    })
}

/// The last line to a replaced registration's holder, written as raw bytes (services.go:548).
pub fn replaced_line(id: &str) -> Vec<u8> {
    format!("{{\"t\":\"replaced\",\"id\":\"{id}\"}}\n").into_bytes()
}

/// join.code's first answer {"t":"code","code","node","path"} (codejoin.go:541).
pub fn code_line(code: &str, node: &str, path: &str) -> Vec<u8> {
    let map = BTreeMap::from([
        ("t", "code"),
        ("code", code),
        ("node", node),
        ("path", path),
    ]);
    encode(&map)
}

/// codeJoinRequest as join.code.watch lists it (codejoin.go:40-46). Debug redacts the pairing code.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct CodeJoinRequest {
    pub id: String,
    /// Joiner's name.
    pub name: String,
    pub code: Secret,
    /// Joiner's fingerprint.
    pub fingerprint: String,
    /// Expiry, Unix ms.
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
    /// Confirmed by the joiner.
    pub confirmed: bool,
}

/// `join.code.watch` writes `{"t":"code-joins","requests":[...]}` sorted by expiry then id (codejoin.go:104-119).
pub fn code_joins_line(mut requests: Vec<CodeJoinRequest>) -> Vec<u8> {
    #[derive(Serialize)]
    struct L {
        requests: Vec<CodeJoinRequest>,
        t: &'static str,
    }
    requests.sort_by(|a, b| {
        a.expires_at
            .cmp(&b.expires_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    encode(&L {
        requests,
        t: "code-joins",
    })
}

/// join.code.answer's answer state (codejoin.go:233-249).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CodeJoinAnswer {
    /// No ready, unanswered request with this id.
    Absent,
    Accepted,
    Declined,
}

/// {"t":"code-join","id","state"} (codejoin.go:249).
pub fn code_join_answer_line(id: &str, state: CodeJoinAnswer) -> Vec<u8> {
    #[derive(Serialize)]
    struct L<'a> {
        id: &'a str,
        state: &'static str,
        t: &'static str,
    }
    let state = match state {
        CodeJoinAnswer::Absent => "absent",
        CodeJoinAnswer::Accepted => "accepted",
        CodeJoinAnswer::Declined => "declined",
    };
    encode(&L {
        id,
        state,
        t: "code-join",
    })
}

/// RendezvousResult, the join.code.relay answer (codejoin_relay.go:124-131).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct RendezvousResult {
    /// "code-join-relay".
    pub t: String,
    pub open: bool,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub relays: i64,
    /// An uplink was up.
    #[serde(skip_serializing_if = "is_false")]
    pub up: bool,
}

/// {"ok":true}, the stop answer (control.go:367).
pub const STOP_LINE: &[u8] = b"{\"ok\":true}\n";
