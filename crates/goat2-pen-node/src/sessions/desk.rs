//! The seams other lanes plug into a session this lane admits: one [`Desk`] per admission path that is not P2-D's
//! own (a member's mesh sync and joins for P2-B, service streams for P2-E, phones and clients for P2-H, accounts and
//! code joins for P2-G, the `addrs` answer for P2-F), and the [`Signals`] admission reads (revocation cache, service
//! lists, the joining-out guard).
//!
//! Without a desk a path gets Go's answer for a node that serves nothing there: joins and every non-member path are
//! refused 4401 (an empty invite book, no account, no pairing invite), a non-member asking for the `goat2` service is
//! refused with the explained `unregistered` (no live registration, `accept.go:172-177`), and a member stream nobody
//! serves yet (mesh, service, account room key) is refused 4404 before message 2, so the member never reads a refusal
//! as a revocation.
//!
//! Owner: lane P2-D (sessions). Ports the admission closure of `pen/internal/daemon/accept.go:105-147` and the
//! no-registration branch of `clients.go:159-178`.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{BoxConn, close_code};
use goat2_pen_proto::identity::{encode_b64url, valid_service_name};
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::noise::{REFUSED_UNREGISTERED, SessionPayload};
use goat2_pen_proto::responder::Admit;
use goat2_pen_proto::responder::route::{MemberStream, Route};
use zeroize::Zeroizing;

use super::secure::Secure;
use crate::runtime::Core;

/// The service whose clients are phones and browsers (`clientsService`).
pub const CLIENTS_SERVICE: &str = "goat2";

/// An admission path another lane serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeskPath {
    /// A member's `mesh` sync (P2-B).
    Mesh,
    /// A member's `service` stream (P2-E).
    Service,
    /// A member's `account-room-key` stream (P2-H).
    AccountRoomKey,
    /// A mesh join, kind 0x03 `join` (P2-B): the desk answers the invite's PSK.
    Join,
    /// A non-member's kind 0x01 session (P2-H with P2-E's registrations).
    Client,
    /// A code join, kind 0x01 `join-code` (P2-G).
    CodeJoin,
    /// A service pairing, kind 0x03 `service-pair` (P2-E / P2-H).
    ServicePair,
    /// A phone's ask for direct addresses (P2-F).
    Addrs,
    /// An account join, kind 0x04 `account` (P2-G).
    Account,
    /// An account phone admission, kind 0x04 `account-phone` (P2-H).
    AccountPhone,
}

impl DeskPath {
    /// The desk path of a route, if another lane serves it.
    pub fn of(route: &Route) -> Option<Self> {
        Some(match route {
            Route::Member(MemberStream::Mesh) => Self::Mesh,
            Route::Member(MemberStream::Service { .. }) => Self::Service,
            Route::Member(MemberStream::AccountRoomKey) => Self::AccountRoomKey,
            Route::Join { .. } => Self::Join,
            Route::Client => Self::Client,
            Route::CodeJoin { .. } => Self::CodeJoin,
            Route::ServicePair => Self::ServicePair,
            Route::Addrs => Self::Addrs,
            Route::Account { .. } => Self::Account,
            Route::AccountPhone { .. } => Self::AccountPhone,
            Route::Member(MemberStream::Tcp { .. }) | Route::Refuse => return None,
        })
    }

    /// Whether the path is a member's stream (registered with the admission gate as a member session).
    pub fn member(self) -> bool {
        matches!(self, Self::Mesh | Self::Service | Self::AccountRoomKey)
    }
}

/// What a desk keeps from its admission decision to its session (a reserved slot, a handshake in progress); dropped
/// unused when the handshake fails, so a desk releases what it reserved in its `Drop`.
pub type Ticket = Box<dyn Any + Send>;

/// Message 1 as a desk sees it.
pub struct Offer<'a> {
    pub kind: u8,
    /// The initiator's Noise static key.
    pub remote: &'a [u8; 32],
    pub payload: &'a SessionPayload,
    pub route: &'a Route,
    /// The link (its relay, its direct key).
    pub conn: &'a BoxConn,
    /// Whether message 1's payload is exactly the parsed payload written back (`respond::canonical`). A desk's
    /// admission of a non-canonical payload is turned into a 4400 refusal.
    pub canonical: bool,
}

/// A desk's admission decision.
pub enum Decision {
    /// Admit; a join or pairing gives its 32-byte PSK.
    Admit {
        psk: Option<Zeroizing<Vec<u8>>>,
        ticket: Option<Ticket>,
    },
    /// Refuse with `code` (0 is 4401).
    Refuse { code: u16 },
    /// Refuse with a reason an asking phone may read (4401).
    Explain { reason: String },
}

impl Decision {
    /// The responder's half of the decision, and the ticket.
    pub(crate) fn split(self) -> (Admit, Option<Ticket>) {
        match self {
            Self::Admit { psk, ticket } => (Admit::Accept { psk }, ticket),
            Self::Refuse { code } => (Admit::Refuse { code }, None),
            Self::Explain { reason } => (Admit::Explain { reason }, None),
        }
    }
}

/// A confirmed session handed to its desk.
pub struct Served {
    pub session: Arc<Secure>,
    pub ticket: Option<Ticket>,
    /// The path label (relay URL, `direct`, "").
    pub relay: String,
    /// For member streams: set it before a commit whose records revoke this session's own peer, so the session stays
    /// open until the peer learned its push was taken (Go's `live.deferred`, `accept.go:272-280`).
    pub deferred: Arc<AtomicBool>,
}

/// Another lane's half of one admission path.
pub trait Desk: Send + Sync {
    /// Decides after message 1, under no lock of the core; it must not block.
    fn admit(&self, core: &Arc<Core>, offer: &Offer<'_>) -> Decision;
    /// Serves the confirmed session; the future ends when the session does.
    fn serve(&self, core: Arc<Core>, served: Served) -> BoxFuture<'static, ()>;
}

/// What admission reads from other lanes' state. Every default is Go's answer with that state empty. Several lanes
/// add their own; admission asks all of them (any `true` counts).
pub trait Signals: Send + Sync {
    /// The revocation cache names this member (`revocations.IsRevoked`, P2-H).
    fn member_revoked(&self, _node_id: &str) -> bool {
        false
    }
    /// Some service registration lists this key (`svc.listedAnywhere`, P2-E).
    fn listed_anywhere(&self, _noise_b64: &str) -> bool {
        false
    }
    /// An outgoing code join is replacing this node's mesh (`joiningOut`, P2-B / P2-G).
    fn joining_out(&self) -> bool {
        false
    }
    /// A member's session arrived over `relay` ("" for a direct one; `noteMemberRelay`, P2-C's relay recovery).
    fn member_session_on(&self, _relay: &str) {}
}

/// The answer for `path` when no desk serves it.
pub(crate) fn default_decision(path: DeskPath, view: &View, offer: &Offer<'_>) -> Decision {
    match path {
        DeskPath::Mesh | DeskPath::Service | DeskPath::AccountRoomKey => Decision::Refuse {
            code: close_code::OFFLINE,
        },
        DeskPath::Client => no_registration(view, offer),
        _ => Decision::Refuse { code: 0 },
    }
}

/// Whether the view names `key` as a member or a revoked member (`memberOrRevoked`).
pub(crate) fn member_or_revoked(view: &View, key: &str) -> bool {
    view.member_by_noise(key).is_some() || view.revoked.values().any(|m| m.noise_pub == key)
}

/// `admitClient` with no live registration of any service (`clients.go:159-178`). As in Go, a payload carrying both an
/// `assertion` and a `tempWebGrant` is refused plainly before anything else, never explained.
fn no_registration(view: &View, offer: &Offer<'_>) -> Decision {
    if offer.payload.client_credential().is_err() {
        return Decision::Refuse { code: 0 };
    }
    let name = offer.payload.name.as_deref().unwrap_or_default();
    if offer.payload.stream != "service"
        || !valid_service_name(name)
        || member_or_revoked(view, &encode_b64url(offer.remote))
    {
        return Decision::Refuse { code: 0 };
    }
    if name == CLIENTS_SERVICE {
        // GOAT on this machine runs no Pen service now: passing, and explained as such (contract v1.15).
        return Decision::Explain {
            reason: REFUSED_UNREGISTERED.into(),
        };
    }
    Decision::Refuse { code: 0 }
}

#[cfg(test)]
mod tests {
    use goat2_pen_net::conn::pipe;
    use goat2_pen_proto::login::{Assertion, AssertionBody, TempWebGrantV1};
    use goat2_pen_proto::responder::route::Route;

    use super::*;

    fn decide(payload: &SessionPayload) -> Decision {
        let (conn, _peer) = pipe();
        let offer = Offer {
            kind: goat2_pen_proto::noise::KIND_SESSION,
            remote: &[9; 32],
            payload,
            route: &Route::Client,
            conn: &conn,
            canonical: true,
        };
        default_decision(DeskPath::Client, &View::default(), &offer)
    }

    fn assertion() -> Assertion {
        Assertion {
            body: b"{}".to_vec(),
            sig: [7; 64],
            claims: AssertionBody::default(),
        }
    }

    /// `clients.go:160-163`: both credentials are refused plainly (4401) ahead of the explained `unregistered`.
    #[test]
    fn both_credentials_are_refused_before_the_unregistered_answer() {
        let mut p = SessionPayload::service(CLIENTS_SERVICE, true);
        assert!(
            matches!(decide(&p), Decision::Explain { reason } if reason == REFUSED_UNREGISTERED)
        );
        p.assertion = Some(assertion());
        assert!(
            matches!(decide(&p), Decision::Explain { reason } if reason == REFUSED_UNREGISTERED)
        );
        p.assertion = None;
        p.temp_web_grant = Some(TempWebGrantV1::default());
        assert!(
            matches!(decide(&p), Decision::Explain { reason } if reason == REFUSED_UNREGISTERED)
        );
        p.assertion = Some(assertion());
        assert!(matches!(decide(&p), Decision::Refuse { code: 0 }));
    }
}
