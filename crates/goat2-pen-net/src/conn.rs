//! `Conn`: one relay message link (send, receive, close codes, queue limit 1 to 16 MiB).
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/conn.go`.
//!
//! A [`Link`] is Go's `stream.Link` (send, receive, close): one `send` is one message at the peer. A [`Conn`] is a link
//! on a relay, a tunnel or the direct listener (Go's `relay.Conn` plus `QueueLimiter`). Every receive queue is an
//! [`Inbox`]: ordered messages ending in one terminal error, capped in bytes, never blocking its producer.

use crate::limits::{MAX_QUEUED, PRE_HANDSHAKE_QUEUED};
use futures_util::future::BoxFuture;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

pub use goat2_pen_proto::wire::close_code;

/// A link closed with a code, by the peer or a relay. `reason` is set only when a relay refused the socket itself;
/// a close the relay forwards from the node carries none (Go `relay.CloseError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseError {
    /// The close code.
    pub code: u16,
    /// The relay's own refusal reason, printable ASCII and bounded.
    pub reason: Option<String>,
}

impl CloseError {
    /// A close with `code` and no reason.
    pub fn new(code: u16) -> Self {
        Self { code, reason: None }
    }
}

impl std::fmt::Display for CloseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.reason {
            Some(r) => write!(f, "closed {} by the relay: {r}", self.code),
            None => write!(f, "closed {}", self.code),
        }
    }
}

impl std::error::Error for CloseError {}

/// How a link operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// Closed with a code (Go `*relay.CloseError`).
    #[error("{0}")]
    Closed(CloseError),
    /// This side closed the link (Go `relay.ErrClosed`).
    #[error("relay: link closed")]
    LocalClosed,
    /// Any other failure.
    #[error("{0}")]
    Failed(String),
}

impl LinkError {
    /// A close with `code` and no reason.
    pub fn closed(code: u16) -> Self {
        Self::Closed(CloseError::new(code))
    }

    /// The close code, or 0 (Go `relay.CodeOf`).
    pub fn code(&self) -> u16 {
        match self {
            Self::Closed(c) => c.code,
            _ => 0,
        }
    }
}

/// Go's `relay.CodeOf` for an optional error.
pub fn code_of(err: Option<&LinkError>) -> u16 {
    err.map_or(0, LinkError::code)
}

/// A message link: one `send` is one message at the peer (Go `stream.Link`).
pub trait Link: Send + Sync {
    /// Sends one message.
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>>;
    /// Receives the next message. Dropping the future loses nothing: a message is taken only when it is returned.
    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>>;
    /// Closes the link with `code`; later calls do nothing.
    fn close(&self, code: u16) -> BoxFuture<'_, ()>;
}

impl<T: Link + ?Sized> Link for Arc<T> {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        (**self).send(p)
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        (**self).recv()
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        (**self).close(code)
    }
}

/// A link on a relay session, a tunnel or the direct listener (Go `relay.Conn` with `QueueLimiter`).
pub trait Conn: Link {
    /// Raises (or lowers) the receive queue cap, [`MAX_QUEUED`] once a handshake confirmed.
    fn set_queue_limit(&self, n: usize);
    /// The path label: the relay URL whose uplink or socket carried the session, [`crate::direct::DIRECT_LABEL`] for
    /// the direct listener, `None` for an in-memory pipe.
    fn relay(&self) -> Option<String> {
        None
    }
    /// The relay's session id on an uplink.
    fn sid(&self) -> Option<u32> {
        None
    }
    /// The client's address key on the direct listener.
    fn peer_key(&self) -> Option<String> {
        None
    }
    /// Gives a direct socket's handshake token back (Go `directConn.Authenticated`); other links ignore it.
    fn authenticated(&self) {}
}

/// A shared connection.
pub type BoxConn = Arc<dyn Conn>;

/// An ordered queue of messages ending in one terminal error; it never blocks the producer (Go `relay.inbox`).
#[derive(Debug)]
pub struct Inbox {
    st: Mutex<InboxState>,
    notify: Notify,
}

#[derive(Debug)]
struct InboxState {
    msgs: VecDeque<Vec<u8>>,
    bytes: usize,
    err: Option<LinkError>,
    limit: usize,
}

impl Default for Inbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Inbox {
    /// An empty queue capped at [`PRE_HANDSHAKE_QUEUED`].
    pub fn new() -> Self {
        Self {
            st: Mutex::new(InboxState {
                msgs: VecDeque::new(),
                bytes: 0,
                err: None,
                limit: PRE_HANDSHAKE_QUEUED,
            }),
            notify: Notify::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, InboxState> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Changes the byte cap.
    pub fn set_limit(&self, n: usize) {
        self.lock().limit = n;
    }

    /// Queues `p`; false when the queue would exceed its cap. A queue that already ended takes (and drops) anything.
    pub fn push(&self, p: Vec<u8>) -> bool {
        {
            let mut st = self.lock();
            if st.err.is_some() {
                return true;
            }
            if st.bytes + p.len() > st.limit {
                return false;
            }
            st.bytes += p.len();
            st.msgs.push_back(p);
        }
        self.notify.notify_waiters();
        true
    }

    /// Ends the queue after the messages already in it; the first error wins.
    pub fn fail(&self, err: LinkError) {
        {
            let mut st = self.lock();
            if st.err.is_none() {
                st.err = Some(err);
            }
        }
        self.notify.notify_waiters();
    }

    /// Ends the queue at once, discarding unread messages.
    pub fn drop_all(&self, err: LinkError) {
        {
            let mut st = self.lock();
            st.msgs.clear();
            st.bytes = 0;
            if st.err.is_none() {
                st.err = Some(err);
            }
        }
        self.notify.notify_waiters();
    }

    /// The error that ended the queue, or `None` while it is open.
    pub fn terminal(&self) -> Option<LinkError> {
        self.lock().err.clone()
    }

    /// Bytes queued and not yet received.
    pub fn queued(&self) -> usize {
        self.lock().bytes
    }

    /// The next message, or the terminal error once the queue is empty.
    pub async fn recv(&self) -> Result<Vec<u8>, LinkError> {
        loop {
            let notified = self.notify.notified();
            {
                let mut st = self.lock();
                if let Some(p) = st.msgs.pop_front() {
                    st.bytes -= p.len();
                    return Ok(p);
                }
                if let Some(err) = &st.err {
                    return Err(err.clone());
                }
            }
            notified.await;
        }
    }
}

/// Two connected in-memory links (Go `relay.Pipe`).
pub fn pipe() -> (BoxConn, BoxConn) {
    let a = Arc::new(PipeEnd {
        inbox: Inbox::new(),
        peer: Mutex::new(None),
        closed: Mutex::new(false),
    });
    let b = Arc::new(PipeEnd {
        inbox: Inbox::new(),
        peer: Mutex::new(None),
        closed: Mutex::new(false),
    });
    *a.peer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::downgrade(&b));
    *b.peer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::downgrade(&a));
    (a, b)
}

struct PipeEnd {
    inbox: Inbox,
    peer: Mutex<Option<std::sync::Weak<PipeEnd>>>,
    closed: Mutex<bool>,
}

impl PipeEnd {
    fn peer(&self) -> Option<Arc<PipeEnd>> {
        self.peer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
    }

    fn close_now(&self, code: u16) {
        {
            let mut closed = self
                .closed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if *closed {
                return;
            }
            *closed = true;
        }
        self.inbox.drop_all(LinkError::LocalClosed);
        if let Some(peer) = self.peer() {
            peer.inbox.fail(LinkError::closed(code));
        }
    }
}

impl Link for PipeEnd {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if *self
                .closed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
            {
                return Err(LinkError::LocalClosed);
            }
            let Some(peer) = self.peer() else {
                return Err(LinkError::closed(close_code::ABNORMAL));
            };
            if !peer.inbox.push(p.to_vec()) {
                peer.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                self.close_now(close_code::TIMEOUT);
                return Err(LinkError::closed(close_code::TIMEOUT));
            }
            Ok(())
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.close_now(code);
        Box::pin(async {})
    }
}

impl Conn for PipeEnd {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }
}

/// The queue cap of a confirmed session, for callers of [`Conn::set_queue_limit`].
pub const CONFIRMED_QUEUE_LIMIT: usize = MAX_QUEUED;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_pipe_carries_messages_and_the_close_code_after_them() {
        let (a, b) = pipe();
        a.send(b"one").await.expect("send");
        a.send(b"two").await.expect("send");
        a.close(4401).await;
        assert_eq!(b.recv().await.expect("one"), b"one");
        assert_eq!(b.recv().await.expect("two"), b"two");
        assert_eq!(b.recv().await, Err(LinkError::closed(4401)));
        assert_eq!(a.send(b"late").await, Err(LinkError::LocalClosed));
        assert_eq!(a.recv().await, Err(LinkError::LocalClosed));
    }

    #[tokio::test]
    async fn an_unconfirmed_link_queues_at_most_one_mib_then_closes_4408() {
        // Go relay_test.go TestUnconfirmedLinkQueuesAtMostOneMiBThenCloses4408.
        let (a, b) = pipe();
        let chunk = vec![0u8; 256 << 10];
        for _ in 0..4 {
            a.send(&chunk).await.expect("within 1 MiB");
        }
        assert_eq!(a.send(b"x").await, Err(LinkError::closed(4408)));
        assert_eq!(b.recv().await, Err(LinkError::closed(4408)));
    }

    #[tokio::test]
    async fn a_confirmed_link_takes_up_to_sixteen_mib() {
        let (a, b) = pipe();
        b.set_queue_limit(CONFIRMED_QUEUE_LIMIT);
        let chunk = vec![0u8; 1 << 20];
        for _ in 0..16 {
            a.send(&chunk).await.expect("within 16 MiB");
        }
        assert_eq!(a.send(b"x").await, Err(LinkError::closed(4408)));
    }

    #[tokio::test]
    async fn inbox_fail_keeps_queued_messages_and_drop_discards_them() {
        let q = Inbox::new();
        assert!(q.push(b"a".to_vec()));
        q.fail(LinkError::closed(4404));
        q.fail(LinkError::closed(1000));
        assert_eq!(q.recv().await.expect("a"), b"a");
        assert_eq!(q.recv().await, Err(LinkError::closed(4404)));
        let q = Inbox::new();
        assert!(q.push(b"a".to_vec()));
        q.drop_all(LinkError::LocalClosed);
        assert_eq!(q.recv().await, Err(LinkError::LocalClosed));
        assert_eq!(q.queued(), 0);
    }

    #[test]
    fn code_of_reads_close_errors_only() {
        assert_eq!(code_of(Some(&LinkError::closed(4409))), 4409);
        assert_eq!(code_of(Some(&LinkError::LocalClosed)), 0);
        assert_eq!(code_of(None), 0);
        assert_eq!(
            CloseError {
                code: 4403,
                reason: Some("expired".into())
            }
            .to_string(),
            "closed 4403 by the relay: expired"
        );
    }
}
