use std::sync::Arc;
use std::time::Duration;

use tokio_tungstenite::tungstenite::Message;

use super::link::{InboxRx, WriteGate};
use super::sock::TunnelSock;
use super::types::{MAX_SESSION_MESSAGE, TunnelError};
use super::{HEADER_LEN, MuxFrame, close_code, lock};

/// One client session on a tunnel. Dropping it closes the session (1000); the tunnel and its other sessions stay.
pub struct TunnelStream {
    pub(super) sock: Arc<TunnelSock>,
    pub(super) sid: u32,
    pub(super) rx: InboxRx,
    pub(super) closed: bool,
}

impl std::fmt::Debug for TunnelStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TunnelStream")
            .field("sid", &self.sid)
            .finish()
    }
}

impl TunnelStream {
    pub fn sid(&self) -> u32 {
        self.sid
    }

    fn live(&self) -> bool {
        let st = lock(&self.sock.state);
        !st.ended && st.streams.contains_key(&self.sid)
    }

    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        self.send_inner(payload, false, None).await
    }

    /// [Self::send] that returns once the frame was written to the tunnel's socket; `gate` as [super::RelayConn::send_flushed].
    pub async fn send_flushed(
        &self,
        payload: Vec<u8>,
        gate: Option<WriteGate>,
    ) -> Result<(), TunnelError> {
        self.send_inner(payload, true, gate).await
    }

    async fn send_inner(
        &self,
        payload: Vec<u8>,
        flushed: bool,
        gate: Option<WriteGate>,
    ) -> Result<(), TunnelError> {
        if payload.len() > MAX_SESSION_MESSAGE {
            return Err(TunnelError::MessageTooLarge);
        }
        if self.closed {
            return Err(TunnelError::Closed(close_code::NORMAL));
        }
        if !self.live() {
            return Err(self.ended_with());
        }
        let link = self
            .sock
            .link
            .get()
            .ok_or(TunnelError::Closed(close_code::ABNORMAL))?;
        let len = payload.len() + HEADER_LEN;
        let msg = Message::Binary(MuxFrame::data(self.sid, payload).encode().into());
        let sent = if flushed {
            link.send_data_flushed(msg, len, gate).await
        } else {
            link.send_data(msg, len).await
        };
        sent.map_err(|_| self.ended_with())
    }

    /// The session's own end (the node's or relay's CLOSE for this SID, a queue overflow) before the tunnel's.
    fn ended_with(&self) -> TunnelError {
        self.rx
            .terminal()
            .unwrap_or_else(|| TunnelError::Closed(lock(&self.sock.state).end_code))
    }

    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        self.rx.recv().await
    }

    pub fn set_queue_limit(&self, bytes: usize) {
        self.rx.set_limit(bytes);
    }

    /// Ends this session only (CLOSE on the tunnel, queued after any data already sent; never skipped, even when the
    /// caller's future is dropped).
    pub async fn close(mut self, code: u16) {
        self.close_now(code);
    }

    fn close_now(&mut self, code: u16) {
        drop(self.close_reported(code));
    }

    /// Ends this session and returns once its CLOSE frame was written to the tunnel's socket, or the tunnel ended, or
    /// `bound` passed (the frame still goes out after it).
    pub async fn close_flushed(mut self, code: u16, bound: Duration) {
        if let Some(written) = self.close_reported(code) {
            let _ = tokio::time::timeout(bound, written).await;
        }
    }

    fn close_reported(&mut self, code: u16) -> Option<tokio::sync::oneshot::Receiver<bool>> {
        if self.closed {
            return None;
        }
        self.closed = true;
        // A split receiver learns that this side closed the session.
        self.rx.finish(TunnelError::Closed(code));
        let written = if self.live()
            && let Some(link) = self.sock.link.get()
        {
            Some(link.send_frame_reported(Message::Binary(
                MuxFrame::close(self.sid, code).encode().into(),
            )))
        } else {
            None
        };
        self.sock.forget(self.sid);
        written
    }
}

impl Drop for TunnelStream {
    fn drop(&mut self) {
        self.close_now(close_code::NORMAL);
    }
}
