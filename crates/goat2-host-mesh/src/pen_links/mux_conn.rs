//! One persistent multiplexed peer stream to `/mesh/mux`, its pending replies and the mux pool state.

use super::*;

#[cfg(test)]
#[path = "mux_conn_s3_tests.rs"]
mod mux_conn_s3_tests;

pub(super) struct MuxReply {
    pub(super) resp: PeerMuxResponse,
    pub(super) bytes_in: u64,
    pub(super) bytes_out: u64,
}

pub(super) type PendingMuxMap =
    HashMap<String, tokio::sync::oneshot::Sender<Result<(PeerMuxResponse, u64), PeerStatusError>>>;

pub(super) fn fail_all_pending(pending: &Mutex<PendingMuxMap>, reason: &str) {
    let waiters: Vec<_> = pending
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .drain()
        .collect();
    for (_, tx) in waiters {
        let _ = tx.send(Err(PeerStatusError::Unreachable(reason.to_owned())));
    }
}

pub(super) struct PendingMuxGuard<'a> {
    pub(super) pending: &'a Mutex<PendingMuxMap>,
    pub(super) req_id: Option<String>,
}

impl<'a> PendingMuxGuard<'a> {
    pub(super) fn disarm(&mut self) {
        self.req_id = None;
    }
}

impl Drop for PendingMuxGuard<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.req_id.take() {
            self.pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&id);
        }
    }
}

/// One persistent multiplexed WebSocket stream to a remote peer's `/mesh/mux` endpoint.
pub(super) struct MuxPeerConn {
    pub(super) hello: PeerHello,
    pub(super) member_gen: u64,
    pub(super) req_tx: tokio::sync::mpsc::Sender<String>,
    pub(super) pending: Arc<Mutex<PendingMuxMap>>,
    pub(super) closed: Arc<AtomicBool>,
    pub(super) last_used: Mutex<(std::time::Instant, u64)>,
    pub(super) next_req_seq: AtomicU64,
    pub(super) reader_task: tokio::task::JoinHandle<()>,
    pub(super) writer_task: tokio::task::JoinHandle<()>,
}

impl MuxPeerConn {
    pub(super) fn from_socket(
        socket: tokio_tungstenite::WebSocketStream<PeerIo>,
        hello: PeerHello,
        member_gen: u64,
        seq: u64,
    ) -> Arc<Self> {
        let (mut sink, mut stream) = socket.split();
        let (req_tx, mut req_rx) = tokio::sync::mpsc::channel::<String>(64);
        let (pong_tx, mut pong_rx) = watch::channel::<Option<String>>(None);
        let (stop_tx, mut stop_w) = watch::channel(false);
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));

        let closed_w = closed.clone();
        let pending_w = pending.clone();
        let stop_writer = stop_tx.clone();
        let writer_task = tokio::spawn(async move {
            loop {
                let text = tokio::select! {
                    biased;
                    _ = stop_w.changed() => break,
                    Ok(()) = pong_rx.changed() => {
                        let Some(pong) = pong_rx.borrow_and_update().clone() else { continue };
                        pong
                    },
                    Some(request) = req_rx.recv() => request,
                    else => break,
                };
                let sent = tokio::select! {
                    biased;
                    _ = stop_w.changed() => break,
                    result = sink.send(Message::Text(text.into())) => result,
                };
                if sent.is_err() {
                    break;
                }
            }
            closed_w.store(true, Ordering::SeqCst);
            fail_all_pending(&pending_w, "multiplexed peer stream closed");
            let _ = stop_writer.send(true);
        });

        let closed_r = closed.clone();
        let pending_r = pending.clone();
        let mut stop_r = stop_tx.subscribe();
        // Counted from the stream's creation, then from each message, whenever the reader task first runs.
        let mut silent_at = tokio::time::Instant::now() + crate::remote_links::PEER_SILENCE_TIMEOUT;
        let reader_task = tokio::spawn(async move {
            // The serving host pings every interval; nothing at all for PEER_SILENCE_TIMEOUT is a dead stream (a
            // half-open socket, or a remote host that stopped serving behind live Pen daemons).
            loop {
                let next = tokio::select! {
                    biased;
                    _ = stop_r.changed() => break,
                    next = tokio::time::timeout_at(silent_at, stream.next()) => next,
                };
                let msg = match next {
                    Err(_) => {
                        tracing::info!(target: "goat2_host_mesh::pen_links",
                            "a multiplexed peer stream sent nothing within the silence timeout: closing it"
                        );
                        break;
                    }
                    Ok(None) => break,
                    Ok(Some(msg)) => msg,
                };
                silent_at = tokio::time::Instant::now() + crate::remote_links::PEER_SILENCE_TIMEOUT;
                match msg {
                    Ok(Message::Text(text)) => {
                        if let Ok(HostFrame::Ping { at }) = serde_json::from_str::<HostFrame>(&text)
                        {
                            if let Ok(pong) = serde_json::to_string(&ClientFrame::Pong { at }) {
                                pong_tx.send_replace(Some(pong));
                            }
                            continue;
                        }
                        let bytes_in = text.len() as u64;
                        if let Ok(resp) = serde_json::from_str::<PeerMuxResponse>(&text) {
                            let waiter = pending_r
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .remove(&resp.req_id);
                            if let Some(tx) = waiter {
                                let _ = tx.send(Ok((resp, bytes_in)));
                            }
                        }
                    }
                    Ok(Message::Ping(_) | Message::Pong(_)) => continue,
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => continue,
                }
            }
            closed_r.store(true, Ordering::SeqCst);
            fail_all_pending(&pending_r, "multiplexed peer stream disconnected");
            let _ = stop_tx.send(true);
        });

        Arc::new(Self {
            hello,
            member_gen,
            req_tx,
            pending,
            closed,
            last_used: Mutex::new((std::time::Instant::now(), seq)),
            next_req_seq: AtomicU64::new(1),
            reader_task,
            writer_task,
        })
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst) || self.req_tx.is_closed()
    }

    pub(super) fn in_flight_count(&self) -> usize {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    pub(super) fn last_used(&self) -> (std::time::Instant, u64) {
        *self.last_used.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn touch(&self, seq: u64) {
        *self.last_used.lock().unwrap_or_else(|p| p.into_inner()) =
            (std::time::Instant::now(), seq);
    }

    /// Send one request on the stream and wait for its answer (the request's id is assigned
    /// here).
    pub(super) async fn request_with(
        &self,
        mut req: PeerMuxRequest,
        seq: u64,
    ) -> Result<MuxReply, PeerStatusError> {
        self.touch(seq);
        if self.is_closed() {
            return Err(PeerStatusError::Unreachable(
                "multiplexed peer stream closed".into(),
            ));
        }
        let req_id = format!("mux-{}", self.next_req_seq.fetch_add(1, Ordering::Relaxed));
        req.req_id.clone_from(&req_id);
        let encoded =
            serde_json::to_string(&req).map_err(|e| PeerStatusError::Unreachable(e.to_string()))?;
        let bytes_out = encoded.len() as u64;

        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            if self.is_closed() {
                return Err(PeerStatusError::Unreachable(
                    "multiplexed peer stream closed".into(),
                ));
            }
            map.insert(req_id.clone(), tx);
        }
        let mut guard = PendingMuxGuard {
            pending: &self.pending,
            req_id: Some(req_id),
        };
        if self.req_tx.send(encoded).await.is_err() {
            return Err(PeerStatusError::Unreachable(
                "multiplexed peer stream writer closed".into(),
            ));
        }
        let res = rx.await.map_err(|_| {
            PeerStatusError::Unreachable("multiplexed peer stream closed before response".into())
        })?;
        guard.disarm();
        let (resp, bytes_in) = res?;
        Ok(MuxReply {
            resp,
            bytes_in,
            bytes_out,
        })
    }
}

impl Drop for MuxPeerConn {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        self.reader_task.abort();
        self.writer_task.abort();
        fail_all_pending(&self.pending, "multiplexed peer stream closed");
    }
}

#[derive(Default)]
pub(super) struct MuxPoolState {
    pub(super) conns: HashMap<String, Arc<MuxPeerConn>>,
    pub(super) dial_locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// Per-peer monotonic generation bumped on close, departure, or stop so an in-flight dial
    /// cannot insert a pre-invalidation stream into `conns`.
    pub(super) peer_gen: HashMap<String, u64>,
    /// Active mesh member Pen node ids and their current `member_gen` mirrored from `sync()` /
    /// `restart_members()` (cleared on `stop()`), checked atomically under `mux_pool` lock on
    /// every pool read, removal, insertion, and `legacy_no_mux` update.
    pub(super) active_members: HashMap<String, u64>,
    /// Peers known not to support `/mesh/mux` (refused `/mesh/mux` or hello lacked `mux/1`),
    /// avoiding two dials per status refresh on older peers.
    pub(super) legacy_no_mux: HashSet<String>,
    pub(super) stopped: bool,
}

pub(super) enum MuxFetchOutcome {
    FallbackLegacy,
    Error(PeerStatusError),
}
