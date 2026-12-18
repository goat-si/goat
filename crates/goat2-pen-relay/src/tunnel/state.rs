//! What a `/v2/tunnel` socket holds beyond any socket (`sock`'s tunnel fields, `relayserver.go:1342-1349,1363-1365`):
//! its open streams by client SID, the OPEN and rejected-open buckets, and the wire bytes of the CLOSE frames reserved
//! on its queue. The socket itself (its queue, `sent` and `acked`, `closed`, timers, control flag) is the room's
//! (P3-A); [`crate::tunnel::TunnelRoom::tunnel`] hands this part to the ladders.

use std::collections::BTreeMap;

use super::bucket::TokenBucket;

/// One open logical stream: the room SID the uplink knows it by and the room's handle to its session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream<S> {
    pub room_sid: u32,
    pub session: S,
}

/// A tunnel socket's streams and buckets. `S` is the room's handle to a stream's session (Go's `*sock`).
///
/// A stream is in the map exactly while it is open: Go's `st.closed` is false and `st.tunnelHeld` is true for every
/// stream in `t.streams`, and `closeTunnelStream` clears both as it deletes it. So the map stands for both flags, and
/// each stream in it holds one [`super::CLOSE_FRAME_WIRE`] reservation in [`Tunnel::close_wire`] and one CLOSE frame's
/// reservation on the tunnel's queue.
#[derive(Clone, Debug)]
pub struct Tunnel<S> {
    /// Ordered by client SID, so teardown visits streams in a fixed order (Go's map order is random).
    pub(super) streams: BTreeMap<u32, Stream<S>>,
    pub(super) open_bucket: TokenBucket,
    pub(super) reject_bucket: TokenBucket,
    pub(super) close_wire: u64,
}

impl<S> Default for Tunnel<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> Tunnel<S> {
    /// A tunnel with no streams and both buckets untouched (they fill on first use).
    pub fn new() -> Self {
        Self {
            streams: BTreeMap::new(),
            open_bucket: TokenBucket::default(),
            reject_bucket: TokenBucket::default(),
            close_wire: 0,
        }
    }

    /// The open stream for a client SID.
    pub fn stream(&self, client_sid: u32) -> Option<&Stream<S>> {
        self.streams.get(&client_sid)
    }

    /// Open streams with their client SIDs, in client SID order.
    pub fn streams(&self) -> impl Iterator<Item = (u32, &Stream<S>)> {
        self.streams.iter().map(|(sid, st)| (*sid, st))
    }

    pub fn len(&self) -> usize {
        self.streams.len()
    }

    pub fn is_empty(&self) -> bool {
        self.streams.is_empty()
    }

    /// Wire bytes of the CLOSE frames reserved on the tunnel's queue (Go's `t.closeWire`): the open-stream window
    /// check counts them as already sent.
    pub fn close_wire(&self) -> u64 {
        self.close_wire
    }

    /// The OPEN bucket's tokens after its last use.
    pub fn open_tokens(&self) -> f64 {
        self.open_bucket.tokens()
    }

    /// The rejected-open bucket's tokens after its last use.
    pub fn reject_tokens(&self) -> f64 {
        self.reject_bucket.tokens()
    }
}
