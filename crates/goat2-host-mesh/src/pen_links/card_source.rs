//! The Pen card source: card connections and dialing a peer path.

use super::*;

/// Active card stream wrapper that reports disconnect immediately on drop.
pub struct PenCardConn {
    inner: WsConn<PeerIo>,
    pen_links: Weak<PenLinks>,
    pen_node_id: String,
    link_gen: u64,
    /// The connection generation [PenLinks::on_link_connected] gave it; None for a direct candidate not yet committed
    /// ([CardSource::commit_upgrade]), which reports nothing when dropped.
    conn_gen: Option<u64>,
    /// Records the session's path once the pipe's path line is read; ends with the connection.
    path_task: Option<tokio::task::JoinHandle<()>>,
    /// The path the session won, as its path line said (None: the transport cannot tell).
    path: Option<PathWatch>,
    /// A direct candidate's verified hello, used when it is committed.
    candidate_hello: Option<PeerHello>,
    /// For a primary-relay upgrade candidate, the relay URL being switched away from.
    from_relay: Option<String>,
    /// True when closed for a planned replay (refill/opened) so Drop skips disconnect flash.
    replacing: bool,
}

impl Drop for PenCardConn {
    fn drop(&mut self) {
        if let Some(task) = self.path_task.take() {
            task.abort();
        }
        if !self.replacing
            && let Some(conn_gen) = self.conn_gen
            && let Some(links) = self.pen_links.upgrade()
        {
            links.on_link_disconnected(&self.pen_node_id, self.link_gen, conn_gen);
        }
    }
}

impl CardConn for PenCardConn {
    async fn next(&mut self) -> Option<SourceFrame> {
        self.inner.next().await
    }

    fn reports_rollups(&self) -> bool {
        self.inner.reports_rollups()
    }

    /// Only a session whose path line said relay; an unknown path is never taken for one.
    fn relayed(&self) -> bool {
        self.path
            .as_ref()
            .is_some_and(|p| matches!(*p.borrow(), Some(PenPath::Relay(_))))
    }

    fn relay(&self) -> Option<String> {
        match self.path.as_ref()?.borrow().as_ref()? {
            PenPath::Relay(Some(url)) => Some(url.clone()),
            _ => None,
        }
    }

    fn mark_replacing(&mut self) {
        self.replacing = true;
    }
}

impl CardSource for PenCardSource {
    type Conn = PenCardConn;

    fn link_status_changed(&self, status: MachineLinkStatus) {
        if let Some(links) = self.pen_links.upgrade() {
            let changed = {
                let mut members = links.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = members.get_mut(&self.target.node_id) {
                    if m.link_gen == self.link_gen
                        && links.bindings.node_of(&self.device).as_deref()
                            == Some(&self.target.node_id)
                        && links.machine_enabled(&self.device) == Some(true)
                        && m.link_status.as_ref() != Some(&status)
                    {
                        m.link_status = Some(status);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if changed {
                links.notify_change();
            }
        }
    }

    async fn open(
        &mut self,
        after: Option<(goat2_contracts::Epoch, u64)>,
    ) -> Result<Self::Conn, LinkError> {
        let dial_started = std::time::Instant::now();
        let (mut socket, path) =
            match dial_path_with(&self.transport, &self.target, PEER_CARDS_PATH).await {
                Ok(s) => s,
                Err(err) => {
                    if let Some(links) = self.pen_links.upgrade() {
                        links.on_card_unreachable(
                            &self.target.node_id,
                            &self.device,
                            self.link_gen,
                        );
                    }
                    return Err(err);
                }
            };
        let dial_elapsed = dial_started.elapsed();
        let check = HelloCheck {
            expect_device: Some(self.device.clone()),
        };
        match read_hello(&mut socket, &check).await {
            Ok(hello) => {
                let conn = match start_cards_with(
                    socket,
                    after,
                    CardsAsk::of(&hello.hello, &self.text_only),
                )
                .await
                {
                    Ok(c) => c,
                    Err(err) => {
                        if let Some(links) = self.pen_links.upgrade() {
                            links.on_card_unreachable(
                                &self.target.node_id,
                                &self.device,
                                self.link_gen,
                            );
                        }
                        return Err(err);
                    }
                };
                let Some(links) = self.pen_links.upgrade() else {
                    return Err(LinkError::Refused);
                };
                let Some(conn_gen) = links.on_link_connected(
                    &self.target.node_id,
                    &self.device,
                    self.link_gen,
                    hello,
                ) else {
                    return Err(LinkError::Refused);
                };
                let watch = path.clone();
                let path_task = path.map(|mut path| {
                    let weak = self.pen_links.clone();
                    let node = self.target.node_id.clone();
                    let link_gen = self.link_gen;
                    tokio::spawn(async move {
                        let Ok(seen) = path.wait_for(Option::is_some).await else {
                            return; // no path line (Pen older than 1.9): the path stays unknown
                        };
                        let Some(seen) = seen.clone() else {
                            return;
                        };
                        if let Some(links) = weak.upgrade() {
                            if let PenPath::Relay(Some(url)) = &seen {
                                links.record_relay_dial_success(url, dial_elapsed);
                            }
                            links.on_link_path(&node, link_gen, conn_gen, &seen);
                        }
                    })
                });
                Ok(PenCardConn {
                    inner: conn,
                    pen_links: self.pen_links.clone(),
                    pen_node_id: self.target.node_id.clone(),
                    link_gen: self.link_gen,
                    conn_gen: Some(conn_gen),
                    path_task,
                    path: watch,
                    candidate_hello: None,
                    from_relay: None,
                    replacing: false,
                })
            }
            Err(HelloError::Identity) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_identity_refused(
                        &self.target.node_id,
                        &self.device,
                        self.link_gen,
                    );
                }
                Err(LinkError::Refused)
            }
            Err(HelloError::Version) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_version_mismatch(
                        &self.target.node_id,
                        &self.device,
                        self.link_gen,
                    );
                }
                Err(LinkError::Refused)
            }
            Err(_) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_unreachable(&self.target.node_id, &self.device, self.link_gen);
                }
                Err(LinkError::Refused)
            }
        }
    }

    /// A card stream to the machine over a direct path only (PERF-P1-08): the Pen node's `service.dial.direct`, which
    /// dials nothing when the member publishes no direct address and never a relay. The candidate is checked (its path
    /// line says direct, its hello names this machine) and subscribed from `after`, with no effect on the link's state:
    /// a refused or failed candidate is only logged and dropped, and the relayed link, which passed the same checks
    /// when it opened, runs on. A refusal of the same kind on the link's own reconnect still raises its alert there.
    fn open_direct(
        &self,
        after: (goat2_contracts::Epoch, u64),
    ) -> impl std::future::Future<Output = Option<PenCardConn>> + Send {
        let open = self.open_direct_diagnosed(after);
        async move { open.await.ok() }
    }

    fn open_direct_diagnosed(
        &self,
        after: (goat2_contracts::Epoch, u64),
    ) -> impl std::future::Future<Output = Result<PenCardConn, DirectFailureReason>> + Send {
        let transport = self.transport.clone();
        let target = self.target.clone();
        let device = self.device.clone();
        let pen_links = self.pen_links.clone();
        let link_gen = self.link_gen;
        let text_only = Arc::clone(&self.text_only);
        async move {
            let links = pen_links
                .upgrade()
                .ok_or(DirectFailureReason::CommitRejected)?;
            if links.direct_upgrade_cached_absent(&target.node_id) {
                return Err(DirectFailureReason::NoDirectAddress);
            }
            let Ok(_permit) = Arc::clone(&links.direct_upgrade_semaphore).try_acquire_owned()
            else {
                return Err(DirectFailureReason::NodeBusy);
            };
            let (stream, path) = transport.open_direct_diagnosed(target.clone()).await?;
            if !matches!(*path.borrow(), Some(PenPath::Direct(_))) {
                return Err(DirectFailureReason::NonDirectPath);
            }
            let mut socket = upgrade(stream, PEER_CARDS_PATH)
                .await
                .map_err(|_| DirectFailureReason::HelloOrUpgradeFailed)?;
            let check = HelloCheck {
                expect_device: Some(device),
            };
            let hello = match read_hello(&mut socket, &check).await {
                Ok(hello) => hello,
                Err(error) => {
                    tracing::warn!(node = %target.node_id, ?error, "a direct card stream failed its hello: the relayed link stays");
                    return Err(DirectFailureReason::HelloOrUpgradeFailed);
                }
            };
            let inner =
                start_cards_with(socket, Some(after), CardsAsk::of(&hello.hello, &text_only))
                    .await
                    .map_err(|_| DirectFailureReason::HelloOrUpgradeFailed)?;
            Ok(PenCardConn {
                inner,
                pen_links,
                pen_node_id: target.node_id,
                link_gen,
                conn_gen: None,
                path_task: None,
                path: Some(path),
                candidate_hello: Some(hello),
                from_relay: None,
                replacing: false,
            })
        }
    }

    fn upgrade_wake(&self) -> Option<Arc<tokio::sync::Notify>> {
        self.pen_links
            .upgrade()
            .map(|links| Arc::clone(&links.direct_upgrade_wake))
    }

    fn should_attempt_primary_relay(&self, current_relay: &str) -> bool {
        self.pen_links
            .upgrade()
            .is_none_or(|links| links.should_attempt_primary_relay(current_relay))
    }

    fn direct_upgrade_cached_absent(&self) -> bool {
        self.pen_links
            .upgrade()
            .is_some_and(|links| links.direct_upgrade_cached_absent(&self.target.node_id))
    }

    fn on_direct_upgrade_outcome(&self, outcome: Result<(), DirectFailureReason>) {
        if let Some(links) = self.pen_links.upgrade() {
            match outcome {
                Ok(()) => links.record_direct_success(&self.target.node_id),
                Err(reason) => links.record_direct_failure(&self.target.node_id, reason),
            }
        }
    }

    fn open_primary_relay(
        &self,
        after: (goat2_contracts::Epoch, u64),
        current_relay: String,
    ) -> impl std::future::Future<Output = Option<PenCardConn>> + Send {
        let transport = self.transport.clone();
        let target = self.target.clone();
        let device = self.device.clone();
        let pen_links = self.pen_links.clone();
        let link_gen = self.link_gen;
        let text_only = Arc::clone(&self.text_only);
        async move {
            let started = std::time::Instant::now();
            let (stream, path) = transport
                .open_primary_relay(target.clone(), current_relay.clone())
                .await?;
            let new_relay = match &*path.borrow() {
                Some(PenPath::Relay(Some(url))) if url != &current_relay => url.clone(),
                _ => return None,
            };
            let elapsed = started.elapsed();
            let mut socket = match upgrade(stream, PEER_CARDS_PATH).await {
                Ok(socket) => socket,
                Err(_) => {
                    if let Some(links) = pen_links.upgrade() {
                        links.record_relay_dial_failure(&new_relay);
                    }
                    return None;
                }
            };
            let check = HelloCheck {
                expect_device: Some(device),
            };
            let hello = match read_hello(&mut socket, &check).await {
                Ok(hello) => hello,
                Err(error) => {
                    tracing::warn!(node = %target.node_id, ?error, "a primary-relay card stream failed its hello: the relayed link stays");
                    if let Some(links) = pen_links.upgrade() {
                        links.record_relay_dial_failure(&new_relay);
                    }
                    return None;
                }
            };
            let inner =
                match start_cards_with(socket, Some(after), CardsAsk::of(&hello.hello, &text_only))
                    .await
                {
                    Ok(inner) => inner,
                    Err(_) => {
                        if let Some(links) = pen_links.upgrade() {
                            links.record_relay_dial_failure(&new_relay);
                        }
                        return None;
                    }
                };
            if let Some(links) = pen_links.upgrade() {
                links.record_relay_dial_success(&new_relay, elapsed);
            }
            Some(PenCardConn {
                inner,
                pen_links,
                pen_node_id: target.node_id,
                link_gen,
                conn_gen: None,
                path_task: None,
                path: Some(path),
                candidate_hello: Some(hello),
                from_relay: Some(current_relay),
                replacing: false,
            })
        }
    }

    /// Commits a direct or primary-relay candidate: it becomes the link's connection under a new
    /// generation (so the old one's drop reports nothing), preserves the actual selected path
    /// through commit, records relay failover transitions when switching relays, and retires the
    /// machine's pooled mux stream so the next request dials again.
    fn commit_upgrade(&self, candidate: &mut PenCardConn) -> bool {
        let Some(links) = self.pen_links.upgrade() else {
            return false;
        };
        let path = candidate.path.as_ref().and_then(|p| p.borrow().clone());
        let relay_switch = match (candidate.from_relay.as_deref(), path.as_ref()) {
            (Some(from_relay), Some(PenPath::Relay(Some(to_relay)))) => {
                let Some(reason) = links.should_commit_relay_switch(from_relay, to_relay) else {
                    return false;
                };
                Some((from_relay.to_owned(), to_relay.clone(), reason))
            }
            _ => None,
        };
        let Some(hello) = candidate.candidate_hello.take() else {
            return false;
        };
        // The candidate's path was checked when it opened (direct, or the primary relay): it is recorded with the
        // connection, in one step (P15-9).
        let Some(conn_gen) = links.on_link_connected_on_path(
            &self.target.node_id,
            &self.device,
            self.link_gen,
            hello,
            path.as_ref(),
        ) else {
            return false;
        };
        if let Some((from_relay, to_relay, reason)) = relay_switch {
            links.record_relay_failover(&from_relay, Some(&to_relay), reason);
        }
        candidate.conn_gen = Some(conn_gen);
        links.retire_mux_conn(&self.target.node_id);
        true
    }

    fn on_open_failed(&self, _error: &LinkError, was_replacing: bool) {
        if let Some(links) = self.pen_links.upgrade() {
            if was_replacing {
                links.on_replacing_open_failed(&self.target.node_id, &self.device, self.link_gen);
            } else {
                links.on_card_unreachable(&self.target.node_id, &self.device, self.link_gen);
            }
        }
    }
}

/// Why an outbound `/mesh/memory` WebSocket dial failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MemorySyncDialError {
    /// Remote peer explicitly advertised that Memory Sync is disabled (HTTP 403 + reason header).
    RemoteDisabled,
    /// Remote peer rejected `/mesh/memory` with HTTP 403 without the `disabled` reason header.
    Forbidden,
    /// Transport-level or non-403 handshake failure.
    Transport(LinkError),
}

pub(super) async fn dial_memory_path(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<PeerIo>, MemorySyncDialError> {
    let stream = transport
        .open(target.clone())
        .await
        .map_err(MemorySyncDialError::Transport)?;
    match tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        stream,
        Some(crate::remote_links::ws_config()),
    )
    .await
    {
        Ok((s, _)) => Ok(s),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp))
            if resp.status() == tokio_tungstenite::tungstenite::http::StatusCode::FORBIDDEN =>
        {
            let header_disabled = resp
                .headers()
                .get("x-goat2-memory-sync-reason")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("disabled"));
            let body_disabled = resp
                .body()
                .as_deref()
                .and_then(|b| std::str::from_utf8(b).ok())
                .is_some_and(|b| b.trim() == "memory_sync_disabled");
            if header_disabled || body_disabled {
                Err(MemorySyncDialError::RemoteDisabled)
            } else {
                Err(MemorySyncDialError::Forbidden)
            }
        }
        Err(_) => Err(MemorySyncDialError::Transport(LinkError::Refused)),
    }
}

pub(super) async fn dial_path(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<PeerIo>, LinkError> {
    let stream = transport.open(target.clone()).await?;
    upgrade(stream, path).await
}

/// As [dial_path], with the path the stream's session won when the transport can tell.
pub(super) async fn dial_path_with(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    path: &str,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<PeerIo>,
        Option<PathWatch>,
    ),
    LinkError,
> {
    let (stream, session_path) = transport.open_with_path(target.clone()).await?;
    Ok((upgrade(stream, path).await?, session_path))
}

pub(super) async fn upgrade(
    stream: PeerIo,
    path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<PeerIo>, LinkError> {
    tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        stream,
        Some(crate::remote_links::ws_config()),
    )
    .await
    .map(|(s, _)| s)
    .map_err(|_| LinkError::Refused)
}
