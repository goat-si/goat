//! Tunnel state tracks streams by client SID, admission buckets and reserved CLOSE bytes
//! (`relayserver.go:1342-1349,1363-1365`). The room owns the socket.

use std::collections::BTreeMap;

use super::bucket::TokenBucket;

/// One open logical stream: the room SID the uplink knows it by and the room's handle to its session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream<S> {
    pub room_sid: u32,
    pub session: S,
}

/// Map membership means open and held. Each session handle `S` reserves one [`super::CLOSE_FRAME_WIRE`] in
/// [`Tunnel::close_wire`] and one CLOSE frame on the queue until removal.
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
