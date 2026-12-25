//! A v1 client socket, the session type a dial returns and its byte-stream adapter.

use super::*;

/// A `/v1/client/<nodeId>` socket: one session. Dropping it closes the socket (1000).
pub struct ClientSocket {
    link: Link,
    rx: InboxRx,
    closed: bool,
}

impl std::fmt::Debug for ClientSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientSocket").finish_non_exhaustive()
    }
}

impl ClientSocket {
    pub(crate) fn start(ws: Ws, cfg: &TunnelConfig) -> Self {
        let (tx, rx) = inbox();
        let ended = Arc::new(OnceLock::<u16>::new());
        let link_slot: Arc<OnceLock<Link>> = Arc::new(OnceLock::new());
        let link_for_reader = Arc::clone(&link_slot);
        let link = Link::start(ws, cfg, move |ev| match ev {
            LinkEvent::Pong | LinkEvent::Alive => true,
            LinkEvent::Binary(b) => {
                if ended.get().is_some() {
                    return false;
                }
                if tx.push(b) {
                    return true;
                }
                let _ = ended.set(close_code::TIMEOUT);
                tx.end(TunnelError::Closed(close_code::TIMEOUT));
                if let Some(link) = link_for_reader.get() {
                    link.close(close_code::TIMEOUT);
                }
                true
            }
            LinkEvent::End(code) => {
                if ended.set(code).is_ok() {
                    tx.end(TunnelError::Closed(code));
                }
                false
            }
        });
        let _ = link_slot.set(link.clone());
        Self {
            link,
            rx,
            closed: false,
        }
    }

    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        self.send_inner(payload, false, None).await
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
        if self.link.stop.is_canceled() {
            return Err(self.ended_with().await);
        }
        let len = payload.len();
        let msg = Message::Binary(payload.into());
        let sent = if flushed {
            self.link.send_data_flushed(msg, len, gate).await
        } else {
            self.link.send_data(msg, len).await
        };
        match sent {
            Ok(()) => Ok(()),
            Err(()) => Err(self.ended_with().await),
        }
    }

    /// How the socket ended, for a send that failed: the relay's close code once the reader saw it (the socket's end is
    /// bounded by the link), else 1006 (Go `socket.go:589-599` reports the peer's close the same way).
    async fn ended_with(&self) -> TunnelError {
        // The reader publishes the socket's end (the relay's code, or the writer's failure) on the queue; the writer may
        // stop the link first, so wait for the queue, not for the stop.
        self.rx
            .wait_terminal(Duration::from_secs(1))
            .await
            .unwrap_or(TunnelError::Closed(close_code::ABNORMAL))
    }

    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        self.rx.recv().await
    }

    pub fn set_queue_limit(&self, bytes: usize) {
        self.rx.set_limit(bytes);
    }

    pub async fn close(mut self, code: u16) {
        self.closed = true;
        self.rx.finish(TunnelError::Closed(code));
        self.link.close(code);
    }

    /// Closes the socket and returns once its close frame was written, the socket ended, or `bound` passed.
    pub async fn close_flushed(mut self, code: u16, bound: Duration) {
        self.closed = true;
        self.rx.finish(TunnelError::Closed(code));
        let written = self.link.close_reported(code);
        let _ = tokio::time::timeout(bound, written).await;
    }
}

impl Drop for ClientSocket {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
            self.rx.finish(TunnelError::Closed(close_code::NORMAL));
            self.link.close(close_code::NORMAL);
        }
    }
}

/// One relay session: a tunnel session or a socket of its own.
#[derive(Debug)]
pub enum RelayConn {
    Tunnel(TunnelStream),
    Socket(ClientSocket),
}

impl RelayConn {
    pub fn is_tunnel(&self) -> bool {
        matches!(self, Self::Tunnel(_))
    }

    /// Measurements of the socket that carries this session (shared by all sessions of a tunnel).
    pub(crate) fn stats(&self) -> Option<Arc<crate::liveness::LinkStats>> {
        match self {
            Self::Tunnel(s) => s.sock.link.get().map(|l| Arc::clone(&l.stats)),
            Self::Socket(s) => Some(Arc::clone(&s.link.stats)),
        }
    }

    /// Sends one session message.
    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        match self {
            Self::Tunnel(s) => s.send(payload).await,
            Self::Socket(s) => s.send(payload).await,
        }
    }

    /// Sends one session message and returns once it was written to the socket. `gate`, when given, is asked right
    /// before the write: false drops the message (the dial that sent it ended while it waited for the socket).
    pub async fn send_flushed(
        &self,
        payload: Vec<u8>,
        gate: Option<WriteGate>,
    ) -> Result<(), TunnelError> {
        match self {
            Self::Tunnel(s) => s.send_flushed(payload, gate).await,
            Self::Socket(s) => s.send_inner(payload, true, gate).await,
        }
    }

    /// Splits off the receiving side, so one task can read while another writes. The conn keeps sending and closing
    /// (dropping it still closes the session) and still sees the session's end for its send errors; only the returned
    /// [RelayRecv] may read.
    pub fn split(self) -> (RelayConn, RelayRecv) {
        let rx = match &self {
            Self::Tunnel(s) => s.rx.clone_handle(),
            Self::Socket(s) => s.rx.clone_handle(),
        };
        (self, RelayRecv(rx))
    }

    /// The next session message, or the session's end.
    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        match self {
            Self::Tunnel(s) => s.recv().await,
            Self::Socket(s) => s.recv().await,
        }
    }

    /// Raises (or lowers) the receive queue cap: 16 MiB once a handshake confirmed, except kind 0x04 sessions.
    pub fn set_queue_limit(&self, bytes: usize) {
        match self {
            Self::Tunnel(s) => s.set_queue_limit(bytes),
            Self::Socket(s) => s.set_queue_limit(bytes),
        }
    }

    pub async fn close(self, code: u16) {
        match self {
            Self::Tunnel(s) => s.close(code).await,
            Self::Socket(s) => s.close(code).await,
        }
    }

    /// Ends the session and returns once its close went out on the relay socket (or the socket ended, or `bound`
    /// passed): a phone slot this session held is free once that close reaches the node.
    pub async fn close_flushed(self, code: u16, bound: Duration) {
        match self {
            Self::Tunnel(s) => s.close_flushed(code, bound).await,
            Self::Socket(s) => s.close_flushed(code, bound).await,
        }
    }
}

/// The receiving side of a split [RelayConn].
pub struct RelayRecv(InboxRx);

impl std::fmt::Debug for RelayRecv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayRecv").finish_non_exhaustive()
    }
}

impl RelayRecv {
    /// The next session message, or the session's end.
    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        self.0.recv().await
    }

    /// A handle that changes this side's receive queue cap from anywhere (the race raises it after confirmation).
    pub fn queue_limit(&self) -> RelayQueueLimit {
        RelayQueueLimit(self.0.clone_handle())
    }
}

/// Sets the receive queue cap of one relay session.
pub struct RelayQueueLimit(InboxRx);

impl Clone for RelayQueueLimit {
    fn clone(&self) -> Self {
        Self(self.0.clone_handle())
    }
}

impl RelayQueueLimit {
    pub fn set(&self, bytes: usize) {
        self.0.set_limit(bytes);
    }
}

/// A relay session as a byte stream: every write becomes one session message (at most [MAX_SESSION_MESSAGE] bytes),
/// every message received is read in order. The session's end reads as EOF; dropping the stream closes the session
/// (1000). For carrying a protocol that frames itself (HTTP/1.1) straight over a relay session.
pub struct RelayIo {
    io: DuplexStream,
}

impl std::fmt::Debug for RelayIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayIo").finish_non_exhaustive()
    }
}

/// Bridges `conn` to a byte stream; the bridge task ends with the session or the stream.
pub fn relay_io(mut conn: RelayConn) -> RelayIo {
    let (ours, theirs) = tokio::io::duplex(256 * 1024);
    tokio::spawn(async move {
        let (mut rd, mut wr) = tokio::io::split(theirs);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            tokio::select! {
                n = rd.read(&mut buf) => match n {
                    Ok(0) | Err(_) => {
                        conn.close(close_code::NORMAL).await;
                        return;
                    }
                    Ok(n) => {
                        if conn.send(buf[..n].to_vec()).await.is_err() {
                            return;
                        }
                    }
                },
                m = conn.recv() => match m {
                    Ok(msg) => {
                        if wr.write_all(&msg).await.is_err() {
                            conn.close(close_code::NORMAL).await;
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = wr.shutdown().await;
                        // Keep the stream readable until its owner drops it: its EOF is the session's end.
                        while matches!(rd.read(&mut buf).await, Ok(n) if n > 0) {}
                        return;
                    }
                },
            }
        }
    });
    RelayIo { io: ours }
}

impl AsyncRead for RelayIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for RelayIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loopback "relay": a `/v1/client` socket is closed with `code` after its first message; a `/v2/tunnel` answers
    /// `ping` with `pong` and closes every session it is asked to open with `code` (a node's busy answer).
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite's header callback type returns its own error response"
    )]
    async fn relay(code: u16) -> String {
        relay_with(code, false).await
    }

    /// [relay]; with `whole` a tunnel answers an OPEN by closing the whole tunnel socket with `code`.
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite's header callback type returns its own error response"
    )]
    async fn relay_with(code: u16, whole: bool) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let path = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
                    let p = std::sync::Arc::clone(&path);
                    let cb =
                        move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                              resp| {
                            *p.lock().unwrap() = req.uri().path().to_owned();
                            Ok(resp)
                        };
                    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(tcp, cb).await else {
                        return;
                    };
                    let tunnel = path.lock().unwrap().starts_with("/v2/tunnel/");
                    while let Some(Ok(m)) = ws.next().await {
                        let reply = match m {
                            Message::Text(t) if &*t == "ping" => Message::Text("pong".into()),
                            Message::Binary(b) if tunnel => match MuxFrame::decode(&b) {
                                Ok(f) if f.frame_type == crate::pen::wire::FRAME_OPEN && whole => {
                                    Message::Close(Some(CloseFrame {
                                        code: CloseCode::from(code),
                                        reason: "".into(),
                                    }))
                                }
                                Ok(f) if f.frame_type == crate::pen::wire::FRAME_OPEN => {
                                    Message::Binary(MuxFrame::close(f.sid, code).encode().into())
                                }
                                _ => continue,
                            },
                            Message::Binary(_) => Message::Close(Some(CloseFrame {
                                code: CloseCode::from(code),
                                reason: "".into(),
                            })),
                            _ => continue,
                        };
                        if ws.send(reply).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn a_v1_socket_reports_the_relays_close_code_to_a_later_send() {
        let url = relay(close_code::CAPS).await;
        let tunnels = Tunnels::default();
        let mut s = tunnels
            .socket(&url, "n", false, &Cancel::new())
            .await
            .expect("socket");
        s.send(vec![1]).await.expect("first message");
        assert_eq!(s.recv().await, Err(TunnelError::Closed(close_code::CAPS)));
        assert_eq!(
            s.send(vec![2]).await,
            Err(TunnelError::Closed(close_code::CAPS)),
            "the relay's code, not 1006"
        );
    }

    #[tokio::test]
    async fn a_tunnel_session_reports_its_own_close_code_to_a_later_send() {
        let url = relay(close_code::CAPS).await;
        let tunnels = Tunnels::default();
        assert_eq!(
            tunnels.probe(&url, "n", false).await,
            ProbeOutcome::Supported
        );
        let mut s = tunnels
            .open(&url, "n", false, &Cancel::new())
            .await
            .expect("session");
        assert_eq!(s.recv().await, Err(TunnelError::Closed(close_code::CAPS)));
        assert_eq!(
            s.send(vec![1]).await,
            Err(TunnelError::Closed(close_code::CAPS)),
            "the session's code, not the tunnel's"
        );
    }

    #[tokio::test]
    async fn sessions_of_a_tunnel_the_relay_closed_report_its_code() {
        let url = relay_with(close_code::CAPS, true).await;
        let tunnels = Tunnels::default();
        assert_eq!(
            tunnels.probe(&url, "n", false).await,
            ProbeOutcome::Supported
        );
        let mut s = tunnels
            .open(&url, "n", false, &Cancel::new())
            .await
            .expect("session");
        // A send racing the tunnel's end, then the read: both see the relay's code, never 1006 or this side's 1000.
        let sent = s.send(vec![1]).await;
        assert!(
            sent.is_ok() || sent == Err(TunnelError::Closed(close_code::CAPS)),
            "{sent:?}"
        );
        assert_eq!(s.recv().await, Err(TunnelError::Closed(close_code::CAPS)));
        assert_eq!(
            s.send(vec![2]).await,
            Err(TunnelError::Closed(close_code::CAPS))
        );
    }
}
