//! One accepted socket as the server and its room see it (the server-side fields of Go's `sock`,
//! `relayserver.go:1312-1395`). The fields Go guards with the room's lock live in the room ([`super::state::Member`]).

use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};

use super::state::Room;
use crate::budget::{Abort, Budget};
use crate::hooks::Role;
use crate::policy::Entitlement;
use crate::policy::admission::SocketJwt;

/// A socket's id, unique for the relay's life.
pub type SockId = u64;

/// One relay socket: an uplink, a client session, or a v2 tunnel (or a logical stream inside a tunnel).
#[derive(Debug)]
pub struct Sock {
    pub(crate) id: SockId,
    pub(crate) node_id: String,
    /// Its source key (an IPv4 address or an IPv6 /64, or a trusted proxy's forwarded address).
    pub(crate) ip: String,
    pub(crate) role: Role,
    /// A client's or tunnel's declared control channel (`?channel=control`).
    pub(crate) control: bool,
    pub(crate) budget: Budget,
    /// Go's `CloseNow`.
    pub(crate) abort: Arc<Abort>,
    /// Set once, under the server lock, when the socket joins its node's room.
    pub(crate) room: OnceLock<Arc<Room>>,
    /// Immutable JWT / owner-lineage bindings from the upgrade handshake.
    pub(crate) jwt: SocketJwt,
    /// Initial verified entitlement from the upgrade handshake (in-band renewals update `Member.ent` and the server's
    /// `SockEntry.ent` mirror together under both locks).
    pub(crate) initial_ent: Option<Arc<Entitlement>>,
    /// Stateless `rt-*` publisher route token commitment (32-byte digest only; raw preimage is never stored).
    pub(crate) route_token_hash: Option<[u8; 32]>,
    /// An uplink that answered its challenge. Only the room sets it, under its lock; the reader reads it without one
    /// to pick the next message's limit, as Go does.
    pub(crate) authed: AtomicBool,
    /// Counted as an unauthenticated uplink, and taken out of that count by a newer one (server lock).
    pub(crate) unauth_counted: AtomicBool,
    pub(crate) evicted: AtomicBool,
    /// Close code stamped under the server lock if a live revocation/kick matches this socket after `Core::join`
    /// registered it in `st.socks` but before `Core::publish_room` published its room (`0` = none).
    pub(crate) pending_kick: AtomicU16,
}

impl Sock {
    #[allow(
        clippy::too_many_arguments,
        reason = "socket identity, caps budget and upgrade auth bindings"
    )]
    pub(crate) fn new(
        id: SockId,
        node_id: String,
        ip: String,
        role: Role,
        control: bool,
        budget: Budget,
        jwt: SocketJwt,
        initial_ent: Option<Arc<Entitlement>>,
        route_token_hash: Option<[u8; 32]>,
    ) -> Self {
        Sock {
            id,
            node_id,
            ip,
            role,
            control,
            budget,
            abort: Abort::new(),
            room: OnceLock::new(),
            jwt,
            initial_ent,
            route_token_hash,
            authed: AtomicBool::new(false),
            unauth_counted: AtomicBool::new(false),
            evicted: AtomicBool::new(false),
            pending_kick: AtomicU16::new(0),
        }
    }

    pub(crate) fn is_authed(&self) -> bool {
        self.authed.load(Ordering::SeqCst)
    }
}
