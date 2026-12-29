//! `/mesh/panel_stream` building blocks: the upgrade, the terminal input gate and worker, the
//! gated frame writer and the settings/provider frame handler.

use super::*;

pub(super) async fn upgrade_panel_stream(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(device_id) = app.host.peer_device_id(&peer.node_id) else {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    };
    if !panel_stream_allowed(&app, &peer, &device_id) {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| Box::pin(panel_stream_connection(socket, app, peer, device_id)))
}

pub(super) struct PanelPeer<'a> {
    pub(super) app: &'a PeerApp,
    pub(super) peer: &'a Arc<Peer>,
    pub(super) device_id: &'a str,
    pub(super) serves_boards: bool,
}

impl PanelPeer<'_> {
    // A settings grant alone must never keep a board reply in flight after revocation.
    pub(super) fn allowed(&self) -> bool {
        if self.serves_boards {
            panel_peer_allowed(self.app, self.peer, self.device_id)
        } else {
            panel_stream_allowed(self.app, self.peer, self.device_id)
        }
    }
}

pub(super) enum PeerTerminalInput {
    Write {
        terminal_id: String,
        data: Vec<u8>,
    },
    Resize {
        terminal_id: String,
        cols: u16,
        rows: u16,
    },
}

pub(super) struct AbortGuard(pub(super) tokio::task::JoinHandle<()>);
impl Drop for AbortGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Mirrors local `terminal::ws::Conn`'s stop-on-overflow state machine for `/mesh/panel_stream`:
/// once the bounded peer input queue fills for a terminal, further writes/resizes for that terminal
/// are dropped quietly (never delivering a partial command/paste) until a new `SubscribeTerminal`
/// arrives AND the queue drains.
pub(super) struct PeerTerminalInputGate {
    tx: mpsc::Sender<PeerTerminalInput>,
    stopped: std::collections::HashSet<String>,
    resume: std::collections::HashSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PeerEnqueueOutcome {
    Enqueued,
    Suppressed,
    Overflowed,
}

impl PeerTerminalInputGate {
    pub(super) fn new(tx: mpsc::Sender<PeerTerminalInput>) -> Self {
        Self {
            tx,
            stopped: std::collections::HashSet::new(),
            resume: std::collections::HashSet::new(),
        }
    }

    pub(super) fn drained(&self) -> bool {
        self.tx.capacity() == self.tx.max_capacity()
    }

    pub(super) fn resume_input(&mut self, terminal_id: &str) {
        if !self.stopped.contains(terminal_id) {
            return;
        }
        if self.drained() {
            self.stopped.remove(terminal_id);
            self.resume.remove(terminal_id);
        } else {
            self.resume.insert(terminal_id.to_owned());
        }
    }

    pub(super) fn enqueue(&mut self, item: PeerTerminalInput) -> PeerEnqueueOutcome {
        let is_resize = matches!(item, PeerTerminalInput::Resize { .. });
        let id = match &item {
            PeerTerminalInput::Write { terminal_id, .. }
            | PeerTerminalInput::Resize { terminal_id, .. } => terminal_id.clone(),
        };
        if !is_resize && self.stopped.contains(&id) {
            if !(self.resume.contains(&id) && self.drained()) {
                return PeerEnqueueOutcome::Suppressed;
            }
            self.stopped.remove(&id);
            self.resume.remove(&id);
        }
        match self.tx.try_send(item) {
            Ok(()) => PeerEnqueueOutcome::Enqueued,
            Err(mpsc::error::TrySendError::Full(_)) => {
                if is_resize {
                    PeerEnqueueOutcome::Suppressed
                } else {
                    self.stopped.insert(id);
                    PeerEnqueueOutcome::Overflowed
                }
            }
            Err(mpsc::error::TrySendError::Closed(_)) => PeerEnqueueOutcome::Suppressed,
        }
    }
}

pub(super) async fn peer_terminal_input_worker(
    mut rx: mpsc::Receiver<PeerTerminalInput>,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
    mut members: tokio::sync::watch::Receiver<BTreeSet<String>>,
    ctrl_tx: mpsc::UnboundedSender<crate::ws::Tagged>,
) {
    let allow: crate::terminal::client::FrameGuard = {
        let app = app.clone();
        let peer = peer.clone();
        let device_id = device_id.clone();
        Arc::new(move || panel_peer_allowed(&app, &peer, &device_id))
    };
    loop {
        if !allow() {
            break;
        }
        let item = tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !allow() {
                    break;
                }
                continue;
            }
            next = rx.recv() => match next {
                Some(item) => item,
                None => break,
            },
        };
        if !allow() {
            break;
        }
        let Some(service) = app.host.terminals() else {
            let tid = match &item {
                PeerTerminalInput::Write { terminal_id, .. }
                | PeerTerminalInput::Resize { terminal_id, .. } => terminal_id,
            };
            let _ = ctrl_tx.send((
                serde_json::json!({
                    "type": "error",
                    "code": "terminal_error",
                    "message": format!("{tid}: terminals are not available in this host"),
                }),
                None,
            ));
            continue;
        };
        match item {
            PeerTerminalInput::Write { terminal_id, data } => {
                let write = service.write_guarded(&terminal_id, &data, allow.clone());
                tokio::pin!(write);
                let res = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !allow() {
                                return;
                            }
                        }
                        res = &mut write => break res,
                    }
                };
                if let Err(err) = res
                    && !matches!(err, crate::terminal::TerminalError::Ended(_))
                {
                    let ce = crate::terminal::ws::command_err(err);
                    let _ = ctrl_tx.send((
                        serde_json::json!({
                            "type": "error",
                            "code": "terminal_error",
                            "message": format!("{terminal_id}: {}", ce.message),
                        }),
                        None,
                    ));
                }
            }
            PeerTerminalInput::Resize {
                terminal_id,
                cols,
                rows,
            } => {
                let resize = service.resize_guarded(&terminal_id, cols, rows, allow.clone());
                tokio::pin!(resize);
                let res = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !allow() {
                                return;
                            }
                        }
                        res = &mut resize => break res,
                    }
                };
                if let Err(err) = res
                    && !matches!(err, crate::terminal::TerminalError::Ended(_))
                {
                    let ce = crate::terminal::ws::command_err(err);
                    let _ = ctrl_tx.send((
                        serde_json::json!({
                            "type": "error",
                            "code": "terminal_error",
                            "message": format!("{terminal_id}: {}", ce.message),
                        }),
                        None,
                    ));
                }
            }
        }
    }
}

/// Keepalive period of a panel stream that carries a live preview (see remote_panel::PREVIEW_SILENCE).
pub(super) const PREVIEW_KEEPALIVE: std::time::Duration = std::time::Duration::from_secs(1);

/// The [PREVIEW_KEEPALIVE] timer. It is polled only while a preview is open, so by then hours of ticks
/// can be missed: they count as one.
pub(super) fn preview_ticker() -> tokio::time::Interval {
    let mut tick = tokio::time::interval(PREVIEW_KEEPALIVE);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn a_preview_opened_late_gets_one_ping_not_one_per_missed_second() {
    let mut tick = preview_ticker();
    tokio::time::advance(std::time::Duration::from_secs(3600)).await;
    let opened = tokio::time::Instant::now();
    let mut pings = 0;
    while opened.elapsed() < std::time::Duration::from_secs(5) {
        tick.tick().await;
        pings += 1;
        assert!(pings <= 10, "missed ticks fire back to back");
    }
}

#[cfg(test)]
#[tokio::test]
async fn panel_stream_closes_silent_peer_even_while_streaming_outbound_frames() {
    use std::collections::HashSet;
    use std::time::Duration;

    use goat2_contracts::{HostSettings, MachineRef, ThreadId, TurnItem};
    use goat2_host_store::LaneAStore;
    use tokio::sync::{broadcast, watch};
    use tokio_tungstenite::tungstenite::Message as ClientMessage;

    use crate::api::{
        BotProfile, CardUpdate, Command, CommandReply, Reason, StreamingItem, ThreadLive, WsHost,
        command_error,
    };

    struct SettingsFloodHost {
        store: Arc<dyn crate::store::ThreadStore>,
        settings_tx: watch::Sender<HostSettings>,
        cards_tx: broadcast::Sender<CardUpdate>,
        thread_tx: broadcast::Sender<ThreadLive>,
    }

    #[async_trait::async_trait]
    impl WsHost for SettingsFloodHost {
        fn watch_attention(&self) -> watch::Receiver<u64> {
            watch::channel(0).1
        }
        fn watch_host_status(&self) -> watch::Receiver<u64> {
            watch::channel(0).1
        }
        fn watch_settings(&self) -> watch::Receiver<HostSettings> {
            self.settings_tx.subscribe()
        }
        fn watch_project_clones(
            &self,
        ) -> watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            watch::channel(Vec::new()).1
        }
        fn watch_projects(&self) -> Result<watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(watch::channel(Vec::new()).1)
        }
        fn ui_token(&self) -> String {
            "t".into()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.cards_tx.subscribe()
        }
        fn watch_thread(
            &self,
            _id: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            (self.thread_tx.subscribe(), Vec::new())
        }
        fn live_streams(&self, _id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
            HashSet::new()
        }
        fn running_items(&self, _id: &ThreadId) -> Vec<Arc<TurnItem>> {
            Vec::new()
        }
        fn item_is_running(&self, _id: &ThreadId, _item: &Arc<TurnItem>) -> bool {
            false
        }
        async fn command(&self, _command: Command) -> CommandReply {
            Err(command_error(Reason::NotAvailable, "unused"))
        }
        fn this_machine(&self) -> Option<MachineRef> {
            Some(MachineRef {
                node_id: "self-host".into(),
                name: "Self Host".into(),
            })
        }
        fn peer_device_id(&self, node_id: &str) -> Option<String> {
            Some(node_id.to_owned())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let (settings_tx, _) = watch::channel(HostSettings::default());
    let host: Arc<dyn WsHost> = Arc::new(SettingsFloodHost {
        store: Arc::new(store),
        settings_tx: settings_tx.clone(),
        cards_tx: broadcast::channel(8).0,
        thread_tx: broadcast::channel(8).0,
    });
    let access = PeerAccess::new("self-host");
    access.set_members(BTreeSet::from(["self-host".into(), "peer-a".into()]));
    access.set_member_role("peer-a", PeerRole::Peer);

    let opts = crate::ws::WsOptions {
        ping_interval: Duration::from_millis(40),
        ..crate::ws::WsOptions::default()
    };
    let (tx, rx) = mpsc::channel(4);
    let server_task = tokio::spawn(serve_peers(rx, peer_router(host, access, opts)));

    let (client, server) = tokio::io::duplex(1 << 16);
    tx.send((
        peer_io(Vec::new(), server),
        Peer {
            node_id: "peer-a".into(),
            name: "Silent Peer".into(),
        },
    ))
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::client_async(format!("ws://peer{PEER_PANEL_STREAM_PATH}"), client)
            .await
            .expect("panel_stream upgrade");
    // Read hello, subscribe to settings so outbound frames keep streaming, then NEVER send Pong!
    let _ = ws.next().await.expect("hello");
    ws.send(ClientMessage::Text(
        serde_json::json!({"type": "subscribe_settings", "subId": "sub-s"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    // Continuously emit outbound settings updates faster than ping_interval while peer stays silent.
    let mut toggle = false;
    let emitter = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        loop {
            tick.tick().await;
            toggle = !toggle;
            let s = HostSettings {
                new_worktrees_start_from_origin: toggle,
                ..HostSettings::default()
            };
            if settings_tx.send(s).is_err() {
                break;
            }
        }
    });

    // Peer keeps draining inbound socket (simulating buffered/blackholed Pong path) but sends ZERO inbound frames.
    let closed = tokio::time::timeout(Duration::from_millis(800), async {
        while let Some(Ok(msg)) = ws.next().await {
            if matches!(msg, ClientMessage::Close(_)) {
                break;
            }
        }
    })
    .await;
    emitter.abort();
    drop(ws);
    drop(tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
    assert!(
        closed.is_ok(),
        "panel_stream must close a silent peer after 3*ping_interval instead of refreshing last_seen on outbound writes"
    );
}

pub(super) async fn write_panel_frame(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    text: String,
    target: &PanelPeer<'_>,
    members: &mut tokio::sync::watch::Receiver<BTreeSet<String>>,
    timer: &mut tokio::time::Interval,
    last_seen: Instant,
    gate: Option<(Arc<crate::cua::live_frames::LiveStateSignal>, u64)>,
) -> bool {
    let write = sink.send(Message::Text(text.into()));
    let deadline = tokio::time::sleep(PEER_RPC_WRITE_TIMEOUT);
    // A live preview JPEG whose control-state generation changes mid-write (Pause, Private,
    // Stop, Revoke on this machine) is abandoned with the stream, never finished late (as the
    // local UI socket does, ws/mod.rs write_frame_with_cancel).
    let gate_closed = async {
        match gate {
            Some((signal, expected)) => crate::ws::preview_gate_closed(&signal, expected).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(write);
    tokio::pin!(deadline);
    tokio::pin!(gate_closed);
    loop {
        tokio::select! {
            biased;
            () = &mut gate_closed => return false,
            changed = members.changed() => {
                if changed.is_err() || !target.allowed() {
                    return false;
                }
            }
            _ = &mut deadline => return false,
            _ = timer.tick() => {
                if !target.allowed()
                    || last_seen.elapsed() >= target.app.options.ping_interval.saturating_mul(3)
                {
                    return false;
                }
            }
            result = &mut write => return result.is_ok(),
        }
    }
}

#[inline(never)]
// discipline-allow: suppression-reason moved unchanged from ws/peer.rs (PART_HOT W3 R11); the arguments are the stream state.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_peer_settings_stream_frame(
    frame: ClientFrame,
    app: &PeerApp,
    peer: &Arc<Peer>,
    device_id: &str,
    tx: &Tx,
    subs: &mut HashMap<String, (crate::ws::Sub, PeerCapability)>,
    providers_subs: &crate::ws::ProvidersFlush,
    refresh_permits: &Arc<tokio::sync::Semaphore>,
) {
    match frame {
        ClientFrame::SubscribeSettings {
            sub_id,
            machine: None,
        } => {
            if !settings_peer_allowed(app, peer, device_id) {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "not_allowed",
                    "Peer is not permitted to access settings on this machine",
                );
                return;
            }
            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many panel subscriptions on this stream",
                );
                return;
            }
            subs.remove(&sub_id);
            providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&sub_id);
            {
                let rx = app.host.watch_settings();
                let sub_tx = tx.tagged();
                let live = sub_tx.live.clone();
                let id = sub_id.clone();
                let issue = app.host.settings_read_issue();
                let handle = tokio::spawn(async move {
                    crate::ws::settings_feed(rx, sub_tx, id, issue).await;
                });
                subs.insert(
                    sub_id,
                    (
                        crate::ws::Sub::new(handle, None, live),
                        PeerCapability::ManageSettings,
                    ),
                );
            }
        }
        ClientFrame::SubscribeProviders {
            sub_id,
            machine: None,
        } => {
            if !settings_peer_allowed(app, peer, device_id) {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "not_allowed",
                    "Peer is not permitted to access settings on this machine",
                );
                return;
            }
            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                error(
                    tx,
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many panel subscriptions on this stream",
                );
                return;
            }
            subs.remove(&sub_id);
            providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&sub_id);
            let rx = app.host.watch_providers();
            let handoff = app.host.provider_handoff();
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let id = sub_id.clone();
            let (flush_tx, flush_rx) = mpsc::unbounded_channel();
            providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(sub_id.clone(), flush_tx);
            let handle = tokio::spawn(async move {
                crate::ws::providers(rx, sub_tx, id, flush_rx, handoff).await;
            });
            subs.insert(
                sub_id,
                (
                    crate::ws::Sub::new(handle, None, live),
                    PeerCapability::ManageSettings,
                ),
            );
        }
        frame @ ClientFrame::RefreshProviders { machine: None, .. } => {
            let req_id = match &frame {
                ClientFrame::RefreshProviders { req_id, .. } => req_id.clone(),
                _ => unreachable!(),
            };
            if !settings_peer_allowed(app, peer, device_id) {
                send(
                    tx,
                    HostFrame::command_err(
                        req_id,
                        crate::api::command_error(
                            crate::api::Reason::NotAllowed,
                            "Peer is not permitted to manage settings on this machine",
                        ),
                    ),
                );
                return;
            }
            let Ok(permit) = refresh_permits.clone().try_acquire_owned() else {
                send(
                    tx,
                    HostFrame::command_err(
                        req_id,
                        goat2_contracts::CommandError {
                            code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                            reason: "busy".to_owned(),
                            message: "too many concurrent provider refreshes on this peer stream"
                                .to_owned(),
                            retryable: true,
                            details: None,
                        },
                    ),
                );
                return;
            };
            let (app, peer, device_id, tx, providers_subs) = (
                app.clone(),
                peer.clone(),
                device_id.to_owned(),
                tx.clone(),
                providers_subs.clone(),
            );
            tokio::spawn(async move {
                let _permit = permit;
                if !settings_peer_allowed(&app, &peer, &device_id) {
                    send(
                        &tx,
                        HostFrame::command_err(
                            req_id,
                            crate::api::command_error(
                                crate::api::Reason::NotAllowed,
                                "Peer is not permitted to manage settings on this machine",
                            ),
                        ),
                    );
                    return;
                }
                match Box::pin(app.host.command(frame)).await {
                    Ok(value) => {
                        if !settings_peer_allowed(&app, &peer, &device_id) {
                            send(
                                &tx,
                                HostFrame::command_err(
                                    req_id,
                                    crate::api::command_error(
                                        crate::api::Reason::NotAllowed,
                                        "Peer is not permitted to manage settings on this machine",
                                    ),
                                ),
                            );
                            return;
                        }
                        crate::ws::flush_providers(&providers_subs).await;
                        send(&tx, HostFrame::command_ok(req_id, value));
                    }
                    Err(err) => send(&tx, HostFrame::command_err(req_id, err)),
                }
            });
        }
        _ => {}
    }
}

/// What the panel stream loop does after a frame handler returns.
pub(super) enum PanelFlow {
    Continue,
    Break,
}

/// Clears a panel stream's open flag when its connection ends.
pub(super) struct StreamOpenGuard(pub(super) Arc<std::sync::atomic::AtomicBool>);
impl Drop for StreamOpenGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Live view control of one panel stream: revoked (and rotated) when the member loses thread
/// control, revoked for good when the stream ends.
pub(super) struct PeerLiveControlGuard {
    pub(super) browser_hub: Option<Arc<crate::screen::live_frames::BrowserLiveFramesHub>>,
    pub(super) desktop_hub: Option<Arc<crate::cua::live_frames::LiveFramesHub>>,
    pub(super) conn_id: u64,
    pub(super) alive: std::sync::Mutex<Arc<std::sync::atomic::AtomicBool>>,
}
impl PeerLiveControlGuard {
    pub(super) fn current_alive(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.alive.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    pub(super) fn revoke_and_rotate(&self) {
        {
            let mut guard = self.alive.lock().unwrap_or_else(|p| p.into_inner());
            guard.store(false, std::sync::atomic::Ordering::SeqCst);
            *guard = Arc::new(std::sync::atomic::AtomicBool::new(true));
        }
        if let Some(hub) = &self.browser_hub {
            hub.release_all_for_connection(self.conn_id);
        }
        if let Some(hub) = &self.desktop_hub {
            hub.release_all_for_connection(self.conn_id);
        }
    }
    fn revoke_permanently(&self) {
        self.alive
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .store(false, std::sync::atomic::Ordering::SeqCst);
        if let Some(hub) = &self.browser_hub {
            hub.release_all_for_connection(self.conn_id);
        }
        if let Some(hub) = &self.desktop_hub {
            hub.release_all_for_connection(self.conn_id);
        }
    }
}

impl Drop for PeerLiveControlGuard {
    fn drop(&mut self) {
        self.revoke_permanently();
    }
}

/// A peer's `GitRunAction` on `/mesh/panel_stream`: one at a time per stream, run in the thread's
/// verified workspace with progress streamed back, and admitted only while the stream is open and
/// the member keeps thread control.
pub(super) async fn handle_peer_git_run_action(
    mut frame: ClientFrame,
    target: &PanelPeer<'_>,
    tx: &Tx,
    git_action_busy: &Arc<std::sync::atomic::AtomicBool>,
    this_machine: &goat2_contracts::MachineRef,
    panel_stream_open: &Arc<std::sync::atomic::AtomicBool>,
) -> PanelFlow {
    let PanelPeer {
        app,
        peer,
        device_id,
        ..
    } = *target;
    let (req_id, tid, cwd_str, action) = match &frame {
        ClientFrame::GitRunAction {
            req_id,
            thread_id: Some(tid),
            cwd,
            action,
            ..
        } => (
            req_id.clone(),
            tid.clone(),
            cwd.as_str().to_owned(),
            *action,
        ),
        _ => unreachable!(),
    };
    if !panel_peer_allowed(app, peer, device_id) {
        send(
            tx,
            HostFrame::command_err(
                req_id,
                crate::api::command_error(
                    crate::api::Reason::NotAllowed,
                    "Peer is not permitted to access thread panels on this machine",
                ),
            ),
        );
        return PanelFlow::Continue;
    }
    if git_action_busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
        send(
            tx,
            HostFrame::command_err(
                req_id,
                goat2_contracts::CommandError {
                    code: goat2_contracts::AgentSurfaceErrorCode::Conflict,
                    reason: "busy".into(),
                    message: "a git action is already running on this stream".into(),
                    retryable: true,
                    details: None,
                },
            ),
        );
        return PanelFlow::Continue;
    }
    struct BusyReset(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for BusyReset {
        fn drop(&mut self) {
            self.0.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let busy_guard = BusyReset(Arc::clone(git_action_busy));
    let ws = match crate::ws::remote_panel::validate_peer_thread_cwd(
        &*app.host,
        &tid,
        Some(cwd_str.as_str()),
        crate::ws::remote_panel::WorkspaceAccess::Write,
    )
    .await
    {
        Ok(Some(ws)) => ws,
        Ok(None) => {
            send(
                tx,
                HostFrame::command_err(
                    req_id,
                    crate::api::command_error(
                        crate::api::Reason::NotAvailable,
                        "Thread has no workspace folder.",
                    ),
                ),
            );
            return PanelFlow::Continue;
        }
        Err(err) => {
            send(tx, HostFrame::command_err(req_id, err));
            return PanelFlow::Continue;
        }
    };
    if let Err(err) = crate::ws::remote_panel::validate_peer_git_repo_boundary(&ws).await {
        send(tx, HostFrame::command_err(req_id, err));
        return PanelFlow::Continue;
    }
    let canonical = match goat2_contracts::ProjectText::parse(&ws.canonical_cwd) {
        Ok(c) => c,
        Err(_) => {
            send(
                tx,
                HostFrame::command_err(
                    req_id,
                    crate::api::command_error(
                        crate::api::Reason::NotAllowed,
                        "resolved workspace path is invalid",
                    ),
                ),
            );
            return PanelFlow::Continue;
        }
    };
    if let ClientFrame::GitRunAction { cwd, .. } = &mut frame {
        *cwd = canonical;
    }
    if !panel_peer_allowed(app, peer, device_id) {
        return PanelFlow::Break;
    }
    let host = app.host.clone();
    let action_tx = tx.clone();
    let action_machine = this_machine.clone();
    let canonical_cwd = ws.canonical_cwd;
    let check_app = app.clone();
    let check_peer = Arc::clone(peer);
    let check_device_id = device_id.to_owned();
    let check_open = Arc::clone(panel_stream_open);
    let admission_check: crate::forge::git_actions::progress::GitActionAdmissionCheck =
        Arc::new(move || {
            check_open.load(std::sync::atomic::Ordering::SeqCst)
                && panel_peer_allowed(&check_app, &check_peer, &check_device_id)
        });
    tokio::spawn(async move {
        let _busy = busy_guard;
        let sink = crate::ws::make_bounded_git_progress_sink(
            action_tx.clone(),
            req_id.clone(),
            canonical_cwd,
            action,
            Some(action_machine),
        );
        let reply = crate::forge::git_actions::progress::ACTIVE_GIT_ACTION_ADMISSION_CHECK
            .scope(
                admission_check,
                crate::forge::git_actions::progress::ACTIVE_GIT_ACTION_PROGRESS
                    .scope(sink, WsHost::command(&*host, frame)),
            )
            .await;
        match reply {
            Ok(value) => send(&action_tx, HostFrame::command_ok(req_id, value)),
            Err(err) => send(&action_tx, HostFrame::command_err(req_id, err)),
        }
    });
    PanelFlow::Continue
}
