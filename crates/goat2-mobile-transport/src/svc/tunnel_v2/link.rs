//! WebSocket plumbing shared by tunnels and v1 sockets: the upgrade, the receive queue and the reader/writer tasks.

use super::*;

pub(crate) type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(crate) enum UpgradeError {
    Status(u16),
    Other(String),
}

impl UpgradeError {
    pub(crate) fn into_error(self) -> TunnelError {
        match self {
            Self::Status(s) => TunnelError::Transport(format!("relay answered HTTP {s}")),
            Self::Other(e) => TunnelError::Transport(e),
        }
    }
}

#[cfg(target_vendor = "apple")]
pub(crate) fn tls_connector() -> Result<Connector, String> {
    let mut builder = native_tls::TlsConnector::builder();
    builder.min_protocol_version(Some(native_tls::Protocol::Tlsv12));
    builder
        .build()
        .map(Connector::NativeTls)
        .map_err(|e| format!("Apple TLS: {e}"))
}

#[cfg(not(target_vendor = "apple"))]
pub(crate) fn tls_connector() -> Result<Connector, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("rustls versions: {e}"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
}

pub(crate) async fn upgrade(url: &str, max_message: usize) -> Result<Ws, UpgradeError> {
    let req = url
        .into_client_request()
        .map_err(|e| UpgradeError::Other(format!("invalid ws url: {e}")))?;
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(max_message);
    cfg.max_frame_size = Some(max_message);
    let connector = if url.starts_with("wss://") {
        Some(tls_connector().map_err(UpgradeError::Other)?)
    } else {
        Some(Connector::Plain)
    };
    match tokio_tungstenite::connect_async_tls_with_config(req, Some(cfg), true, connector).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            Err(UpgradeError::Status(resp.status().as_u16()))
        }
        Err(e) => Err(UpgradeError::Other(format!("ws upgrade failed: {e}"))),
    }
}

/// The receive queue of one session: unbounded in messages, bounded in bytes by a limit the caller may raise.
pub(crate) struct Inbox {
    pub(crate) tx: mpsc::UnboundedSender<Result<Vec<u8>, TunnelError>>,
    pub(crate) queued: Arc<AtomicUsize>,
    pub(crate) limit: Arc<AtomicUsize>,
}

pub(crate) struct InboxRx {
    pub(crate) rx: mpsc::UnboundedReceiver<Result<Vec<u8>, TunnelError>>,
    pub(crate) queued: Arc<AtomicUsize>,
    pub(crate) limit: Arc<AtomicUsize>,
}

pub(crate) fn inbox() -> (Inbox, InboxRx) {
    let (tx, rx) = mpsc::unbounded_channel();
    let queued = Arc::new(AtomicUsize::new(0));
    let limit = Arc::new(AtomicUsize::new(PRE_CONFIRM_RECV_QUEUE_BYTES));
    (
        Inbox {
            tx,
            queued: Arc::clone(&queued),
            limit: Arc::clone(&limit),
        },
        InboxRx { rx, queued, limit },
    )
}

impl Inbox {
    /// Queues one message; false when it does not fit (the session must end 4408).
    pub(crate) fn push(&self, msg: Vec<u8>) -> bool {
        let len = msg.len();
        let limit = self.limit.load(Ordering::Acquire);
        let prev = self.queued.fetch_add(len, Ordering::AcqRel);
        if prev.saturating_add(len) > limit {
            self.queued.fetch_sub(len, Ordering::AcqRel);
            return false;
        }
        if self.tx.send(Ok(msg)).is_err() {
            self.queued.fetch_sub(len, Ordering::AcqRel);
        }
        true
    }

    pub(crate) fn end(&self, err: TunnelError) {
        let _ = self.tx.send(Err(err));
    }
}

impl InboxRx {
    pub(crate) async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        match self.rx.recv().await {
            Some(Ok(m)) => {
                self.queued.fetch_sub(m.len(), Ordering::AcqRel);
                Ok(m)
            }
            Some(Err(e)) => {
                // Keep reporting the end to later calls.
                self.rx.close();
                Err(e)
            }
            None => Err(TunnelError::Closed(close_code::ABNORMAL)),
        }
    }
}

/// A running WebSocket: one writer task (binary data in order, text control first, a ping every interval, each write
/// bounded) and one reader task. Cancelling `stop` ends both.
pub(crate) struct Link {
    pub(crate) data_tx: mpsc::Sender<Message>,
    pub(crate) ctrl_tx: mpsc::UnboundedSender<Message>,
    pub(crate) stop: Cancel,
}

pub(crate) enum LinkEvent {
    Binary(Vec<u8>),
    Pong,
    /// The socket ended: the relay's close code (mapped), 1006 for a drop, 4408 for silence or a stalled write.
    End(u16),
}

impl Link {
    /// Starts the tasks. `on_event` runs on the reader task; returning false ends the socket.
    pub(crate) fn start(
        ws: Ws,
        cfg: &TunnelConfig,
        mut on_event: impl FnMut(LinkEvent) -> bool + Send + 'static,
    ) -> Link {
        let (mut sink, mut stream) = ws.split();
        let (data_tx, mut data_rx) = mpsc::channel::<Message>(64);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<Message>();
        let stop = Cancel::new();
        let (ping_every, write_timeout, silence) =
            (cfg.ping_interval, cfg.write_timeout, cfg.inbound_silence);
        // The writer reports a stalled or failed write to the reader's handler through this slot.
        let write_fail: Arc<OnceLock<u16>> = Arc::new(OnceLock::new());
        let wf = Arc::clone(&write_fail);
        let stop_w = stop.clone();
        tokio::spawn(async move {
            let mut ping =
                tokio::time::interval_at(tokio::time::Instant::now() + ping_every, ping_every);
            ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let msg = tokio::select! {
                    biased;
                    _ = stop_w.canceled() => break,
                    m = ctrl_rx.recv() => match m { Some(m) => m, None => break },
                    _ = ping.tick() => Message::Text("ping".into()),
                    m = data_rx.recv() => match m { Some(m) => m, None => break },
                };
                let closing = matches!(msg, Message::Close(_));
                match tokio::time::timeout(write_timeout, sink.send(msg)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => {
                        let _ = wf.set(close_code::ABNORMAL);
                        break;
                    }
                    Err(_) => {
                        let _ = wf.set(close_code::TIMEOUT);
                        break;
                    }
                }
                if closing {
                    let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
                    break;
                }
            }
            // Whatever ended the writer ends the socket.
            stop_w.cancel();
        });
        let stop_r = stop.clone();
        let ctrl_r = ctrl_tx.clone();
        tokio::spawn(async move {
            let mut acks = RelayAckTracker::default();
            let code = loop {
                let next = tokio::select! {
                    biased;
                    _ = stop_r.canceled() => break *write_fail.get().unwrap_or(&close_code::NORMAL),
                    n = tokio::time::timeout(silence, stream.next()) => n,
                };
                let item = match next {
                    Err(_) => break close_code::TIMEOUT,
                    Ok(None) => break close_code::ABNORMAL,
                    Ok(Some(Err(_))) => break close_code::ABNORMAL,
                    Ok(Some(Ok(item))) => item,
                };
                match item {
                    Message::Binary(b) => {
                        if let Some(ack) = acks.on_binary_received(b.len() as u64) {
                            let _ = ctrl_r.send(Message::Text(ack.into()));
                        }
                        if !on_event(LinkEvent::Binary(b.to_vec())) {
                            break close_code::RELAY_PROTOCOL;
                        }
                    }
                    Message::Text(t) => match t.as_str() {
                        "ping" => {
                            let _ = ctrl_r.send(Message::Text("pong".into()));
                            on_event(LinkEvent::Pong);
                        }
                        // `pong` and acknowledgements only prove the socket is alive.
                        _ => {
                            on_event(LinkEvent::Pong);
                        }
                    },
                    Message::Ping(p) => {
                        let _ = ctrl_r.send(Message::Pong(p));
                    }
                    Message::Pong(_) | Message::Frame(_) => {}
                    Message::Close(frame) => {
                        break match frame {
                            Some(f) => effective_relay_close_code(u16::from(f.code), &f.reason),
                            None => close_code::ABNORMAL,
                        };
                    }
                }
            };
            on_event(LinkEvent::End(code));
            stop_r.cancel();
        });
        Link {
            data_tx,
            ctrl_tx,
            stop,
        }
    }

    pub(crate) fn close(&self, code: u16) {
        let _ = self.ctrl_tx.send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(code),
            reason: "".into(),
        })));
        // A peer that answers nothing (a path that died in the background) never holds the socket open.
        let stop = self.stop.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                stop.cancel();
            });
        } else {
            stop.cancel();
        }
    }
}
