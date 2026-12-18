//! One accepted socket as the server and its room see it (the server-side fields of Go's `sock`,
//! `relayserver.go:1312-1395`). The fields Go guards with the room's lock live in the room ([`super::state::Member`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use super::state::Room;
use crate::budget::{Abort, Budget};
use crate::hooks::Role;

/// A socket's id, unique for the relay's life.
pub type SockId = u64;

/// One relay socket: an uplink or a client session.
#[derive(Debug)]
pub struct Sock {
    pub(crate) id: SockId,
    pub(crate) node_id: String,
    /// Its source key (an IPv4 address or an IPv6 /64), what the per-source caps count.
    pub(crate) ip: String,
    pub(crate) role: Role,
    /// A client's declared control channel (`?channel=control`).
    pub(crate) control: bool,
    pub(crate) budget: Budget,
    /// Go's `CloseNow`.
    pub(crate) abort: Arc<Abort>,
    /// Set once, under the server lock, when the socket joins its node's room.
    pub(crate) room: OnceLock<Arc<Room>>,
    /// An uplink that answered its challenge. Only the room sets it, under its lock; the reader reads it without one
    /// to pick the next message's limit, as Go does.
    pub(crate) authed: AtomicBool,
    /// Counted as an unauthenticated uplink, and taken out of that count by a newer one (server lock).
    pub(crate) unauth_counted: AtomicBool,
    pub(crate) evicted: AtomicBool,
}

impl Sock {
    pub(crate) fn new(
        id: SockId,
        node_id: String,
        ip: String,
        role: Role,
        control: bool,
        budget: Budget,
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
            authed: AtomicBool::new(false),
            unauth_counted: AtomicBool::new(false),
            evicted: AtomicBool::new(false),
        }
    }

    pub(crate) fn is_authed(&self) -> bool {
        self.authed.load(Ordering::SeqCst)
    }
}
