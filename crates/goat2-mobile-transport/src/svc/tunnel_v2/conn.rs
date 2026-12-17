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
        let ctrl_slot: Arc<OnceLock<mpsc::UnboundedSender<Message>>> = Arc::new(OnceLock::new());
        let ctrl_for_reader = Arc::clone(&ctrl_slot);
        let link = Link::start(ws, cfg, move |ev| match ev {
            LinkEvent::Pong => true,
            LinkEvent::Binary(b) => {
                if ended.get().is_some() {
                    return false;
                }
                if tx.push(b) {
                    return true;
                }
                let _ = ended.set(close_code::TIMEOUT);
                tx.end(TunnelError::Closed(close_code::TIMEOUT));
                if let Some(ctrl) = ctrl_for_reader.get() {
                    let _ = ctrl.send(Message::Close(Some(CloseFrame {
                        code: CloseCode::from(close_code::TIMEOUT),
                        reason: "".into(),
                    })));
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
        let _ = ctrl_slot.set(link.ctrl_tx.clone());
        Self {
            link,
            rx,
            closed: false,
        }
    }

    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        if payload.len() > MAX_SESSION_MESSAGE {
            return Err(TunnelError::MessageTooLarge);
        }
        if self.closed || self.link.stop.is_canceled() {
            return Err(TunnelError::Closed(close_code::ABNORMAL));
        }
        self.link
            .data_tx
            .send(Message::Binary(payload.into()))
            .await
            .map_err(|_| TunnelError::Closed(close_code::ABNORMAL))
    }

    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        self.rx.recv().await
    }

    pub fn set_queue_limit(&self, bytes: usize) {
        self.rx.limit.store(bytes, Ordering::Release);
    }

    pub async fn close(mut self, code: u16) {
        self.closed = true;
        self.link.close(code);
    }
}

impl Drop for ClientSocket {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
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

    /// Sends one session message.
    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        match self {
            Self::Tunnel(s) => s.send(payload).await,
            Self::Socket(s) => s.send(payload).await,
        }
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
