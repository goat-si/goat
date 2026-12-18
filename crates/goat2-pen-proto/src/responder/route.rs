//! The admission dispatch of `pen/internal/daemon/accept.go:46-147` as a pure function: which admission path a message 1
//! takes, from its kind and payload and a few facts the node knows.
//!
//! Go's dispatch runs in `handleOpen`'s admit closure (`accept.go:114-147`) and then `Daemon.admit` (`:46-88`). [`route`]
//! returns the path; the decisions that need node state (a code-join reservation, a pairing invite's budget, a client
//! list, an invite book lookup, an account slot) stay with the caller, as in Go.
//!
//! Client admission (`Route::Client`) and account-assertion or temporary-web admission depend on the payload's
//! `assertion` and `tempWebGrant`, which `SessionPayload` carries since X-2 (`SessionPayload::client_credential`).
//! Checking them is the admitting lane's (P2-G, P2-H), and a node's length check does not cover a grant
//! (`goat2-pen-node` `respond::canonical`), so `Route::Client` only names the path.

use crate::identity::{valid_node_name, valid_service_name};
use crate::noise::{KIND_ACCOUNT, KIND_JOIN, KIND_SESSION, SessionPayload};

/// The `addrs` stream (`pen/internal/directaddrs/directaddrs.go:15`).
pub const STREAM_ADDRS: &str = "addrs";
/// The account room key stream (`pen/internal/daemon/account_room_key.go:31`).
pub const STREAM_ACCOUNT_ROOM_KEY: &str = "account-room-key";
/// Longest `account-phone` name, in bytes (`accept.go:80-82`).
pub const MAX_ACCOUNT_PHONE_NAME: usize = 64;

/// What the node knows about the initiator and itself when message 1 arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    /// The link is a code-join rendezvous (`accept.go:116-119`): only `join-code` sessions.
    pub rendezvous: bool,
    /// The initiator's Noise key is a member of the current view (`MemberByNoise`).
    pub member: bool,
    /// That member is revoked by the revocation cache (`accept.go:56-58`).
    pub member_revoked: bool,
    /// Some service registration lists the initiator's key (`svc.listedAnywhere`, `accept.go:140-142`).
    pub listed_anywhere: bool,
    /// An outgoing code join is replacing this node's mesh (`joiningOut`, `accept.go:48-51`).
    pub joining_out: bool,
}

/// A member session's stream (`accept.go:59-71`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberStream {
    Tcp { port: u16 },
    Mesh,
    AccountRoomKey,
    Service { name: String },
}

/// The admission path of one message 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Refuse with 4401 (`errNotAdmitted`).
    Refuse,
    /// `join-code` on kind 0x01: `reserveCodeJoin(remote, name)` decides.
    CodeJoin { name: String },
    /// `service-pair` on kind 0x03: `admitPairing` decides and returns the service PSK.
    ServicePair,
    /// `addrs` on kind 0x01: `admitAddrs` decides.
    Addrs,
    /// A kind 0x01 session from a key that is not a member: `admitClient` decides (see the module note).
    Client,
    /// A member's session, admitted.
    Member(MemberStream),
    /// A mesh join: look the invite up (live, unexpired) and check its subject admits the key; the PSK is
    /// `JoinPSK(secret, nodeId, noisePub)` (`accept.go:73-79`).
    Join { invite: String },
    /// An account join with a valid node name: reserve an account slot (`reserveAccount`).
    Account { name: String },
    /// An account phone admission.
    AccountPhone { name: String },
}

/// `handleOpen`'s admit closure and `Daemon.admit` in Go's order.
pub fn route(kind: u8, payload: &SessionPayload, facts: Facts) -> Route {
    let stream = payload.stream.as_str();
    let name = payload.name.as_deref().unwrap_or_default();
    if facts.rendezvous && (kind != KIND_SESSION || stream != "join-code") {
        return Route::Refuse;
    }
    if kind == KIND_SESSION && stream == "join-code" {
        return Route::CodeJoin {
            name: name.to_owned(),
        };
    }
    if kind == KIND_JOIN && stream == "service-pair" {
        return Route::ServicePair;
    }
    if kind == KIND_SESSION && stream == STREAM_ADDRS {
        return Route::Addrs;
    }
    if kind == KIND_SESSION && !facts.member {
        return Route::Client;
    }
    if kind == KIND_ACCOUNT && stream == "account" && facts.listed_anywhere {
        return Route::Refuse;
    }
    if facts.joining_out && (kind == KIND_JOIN || kind == KIND_ACCOUNT) {
        return Route::Refuse;
    }
    match kind {
        KIND_SESSION => {
            if facts.member_revoked {
                return Route::Refuse;
            }
            match stream {
                "tcp" => match payload.port {
                    Some(port) if port >= 1 => Route::Member(MemberStream::Tcp { port }),
                    _ => Route::Refuse,
                },
                "mesh" => Route::Member(MemberStream::Mesh),
                STREAM_ACCOUNT_ROOM_KEY => Route::Member(MemberStream::AccountRoomKey),
                "service" if valid_service_name(name) => Route::Member(MemberStream::Service {
                    name: name.to_owned(),
                }),
                _ => Route::Refuse,
            }
        }
        KIND_JOIN if stream == "join" => Route::Join {
            invite: payload.invite.clone().unwrap_or_default(),
        },
        KIND_ACCOUNT if stream == "account" && valid_node_name(name) => Route::Account {
            name: name.to_owned(),
        },
        KIND_ACCOUNT if stream == "account-phone" && name.len() <= MAX_ACCOUNT_PHONE_NAME => {
            Route::AccountPhone {
                name: name.to_owned(),
            }
        }
        _ => Route::Refuse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(stream: &str) -> SessionPayload {
        SessionPayload {
            v: 1,
            stream: stream.into(),
            port: None,
            invite: None,
            name: None,
            refusal: None,
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }

    fn member() -> Facts {
        Facts {
            member: true,
            ..Facts::default()
        }
    }

    #[test]
    fn member_streams() {
        let mut tcp = p("tcp");
        tcp.port = Some(22);
        assert_eq!(
            route(KIND_SESSION, &tcp, member()),
            Route::Member(MemberStream::Tcp { port: 22 })
        );
        tcp.port = Some(0);
        assert_eq!(route(KIND_SESSION, &tcp, member()), Route::Refuse);
        tcp.port = None;
        assert_eq!(route(KIND_SESSION, &tcp, member()), Route::Refuse);
        assert_eq!(
            route(KIND_SESSION, &p("mesh"), member()),
            Route::Member(MemberStream::Mesh)
        );
        assert_eq!(
            route(KIND_SESSION, &p("account-room-key"), member()),
            Route::Member(MemberStream::AccountRoomKey)
        );
        let mut svc = p("service");
        svc.name = Some("goat2".into());
        assert_eq!(
            route(KIND_SESSION, &svc, member()),
            Route::Member(MemberStream::Service {
                name: "goat2".into()
            })
        );
        svc.name = Some("pen".into());
        assert_eq!(route(KIND_SESSION, &svc, member()), Route::Refuse);
        assert_eq!(route(KIND_SESSION, &p("join"), member()), Route::Refuse);
        let revoked = Facts {
            member_revoked: true,
            ..member()
        };
        assert_eq!(route(KIND_SESSION, &p("mesh"), revoked), Route::Refuse);
    }

    #[test]
    fn dispatch_order_follows_handle_open() {
        // Non-members on kind 0x01 go to client admission, except join-code and addrs.
        assert_eq!(
            route(KIND_SESSION, &p("mesh"), Facts::default()),
            Route::Client
        );
        assert_eq!(
            route(KIND_SESSION, &p("addrs"), Facts::default()),
            Route::Addrs
        );
        assert_eq!(
            route(KIND_SESSION, &p("join-code"), Facts::default()),
            Route::CodeJoin {
                name: String::new()
            }
        );
        // A rendezvous carries code joins only.
        let rdv = Facts {
            rendezvous: true,
            member: true,
            ..Facts::default()
        };
        assert_eq!(route(KIND_SESSION, &p("mesh"), rdv), Route::Refuse);
        assert!(matches!(
            route(KIND_SESSION, &p("join-code"), rdv),
            Route::CodeJoin { .. }
        ));
        assert_eq!(
            route(KIND_JOIN, &p("service-pair"), Facts::default()),
            Route::ServicePair
        );
        // A joining node refuses joins and accounts but still pairs phones.
        let joining = Facts {
            joining_out: true,
            ..Facts::default()
        };
        assert_eq!(route(KIND_JOIN, &p("join"), joining), Route::Refuse);
        assert_eq!(
            route(KIND_JOIN, &p("service-pair"), joining),
            Route::ServicePair
        );
        let mut acct = p("account");
        acct.name = Some("box-1".into());
        assert_eq!(route(KIND_ACCOUNT, &acct, joining), Route::Refuse);
        assert_eq!(
            route(KIND_ACCOUNT, &acct, Facts::default()),
            Route::Account {
                name: "box-1".into()
            }
        );
        let listed = Facts {
            listed_anywhere: true,
            ..Facts::default()
        };
        assert_eq!(route(KIND_ACCOUNT, &acct, listed), Route::Refuse);
        acct.name = Some("Box".into());
        assert_eq!(route(KIND_ACCOUNT, &acct, Facts::default()), Route::Refuse);
        let mut phone = p("account-phone");
        phone.name = Some("x".repeat(64));
        assert!(matches!(
            route(KIND_ACCOUNT, &phone, listed),
            Route::AccountPhone { .. }
        ));
        phone.name = Some("x".repeat(65));
        assert_eq!(route(KIND_ACCOUNT, &phone, Facts::default()), Route::Refuse);
        let mut join = p("join");
        join.invite = Some("MMv8Icxx-3wWxIZs".into());
        assert_eq!(
            route(KIND_JOIN, &join, Facts::default()),
            Route::Join {
                invite: "MMv8Icxx-3wWxIZs".into()
            }
        );
    }
}
