//! The live view control queue: one ordered queue of control ops per live view.

use super::*;

pub(super) fn live_view_control_err(
    code: &str,
    message: impl Into<String>,
) -> goat2_contracts::CommandError {
    let surface_code = match code {
        "invalid_request" => goat2_contracts::AgentSurfaceErrorCode::InvalidRequest,
        "not_allowed" => goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
        "not_in_control" => goat2_contracts::AgentSurfaceErrorCode::Conflict,
        _ => goat2_contracts::AgentSurfaceErrorCode::Unavailable,
    };
    goat2_contracts::CommandError {
        code: surface_code,
        reason: code.to_owned(),
        message: message.into(),
        retryable: false,
        details: None,
    }
}

pub(super) const LIVE_VIEW_CONTROL_QUEUE_CAP: usize = 64;
pub(super) const MAX_IN_FLIGHT_NAVIGATES: usize = 2;

pub(super) enum LiveViewControlOp {
    Take {
        req_id: String,
        ticket: Option<goat2_host_kit::live_access::LiveAccessTicket>,
        alive: goat2_host_screen::screen::live_control::ControlAlive,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    },
    Release {
        req_id: String,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    },
    Input {
        req_id: String,
        ticket: Option<goat2_host_kit::live_access::LiveAccessTicket>,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
        event: goat2_contracts::LiveViewInputEvent,
        arrived: Instant,
    },
}

pub(super) type LiveViewThreadAliveMap =
    HashMap<(ThreadId, goat2_contracts::PreviewFrameSurface), Arc<AtomicBool>>;

/// Bounded per-connection FIFO worker for live-view takeover/release/input frames.
/// Preserves exact wire order (Mouse Down -> Up, Key Down -> Up, Take -> Input -> Release),
/// prevents unbounded task spawning on high-frequency pointer bursts, and guarantees that
/// `Unsubscribe`, `sub_id` replacement, and explicit "Give back" releases NEVER fail or drop
/// when the 64-slot input queue is full (Rules 4 & 5).
pub(super) struct LiveViewControlQueue {
    pub(super) host: Arc<dyn WsHost>,
    pub(super) tx: Tx,
    pub(super) conn_id: u64,
    pub(super) op_tx: mpsc::Sender<LiveViewControlOp>,
    pub(super) thread_alive: Arc<std::sync::Mutex<LiveViewThreadAliveMap>>,
    pub(super) navigate_sem: Arc<tokio::sync::Semaphore>,
    /// Set for a phone or a peer machine's stream (never for this machine's own UI): its browser
    /// takeovers are listed as remote sessions and follow the person's Pause / Cut here.
    pub(super) remote_viewer: Option<goat2_contracts::LiveViewRemoteViewer>,
}

impl Drop for LiveViewControlQueue {
    fn drop(&mut self) {
        self.revoke_all_thread_tokens();
    }
}

pub(crate) struct SpawnNavigateRequest {
    pub(crate) req_id: String,
    pub(crate) ticket: Option<goat2_host_kit::live_access::LiveAccessTicket>,
    pub(crate) conn_alive: Arc<AtomicBool>,
    pub(crate) thread_id: ThreadId,
    pub(crate) tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    pub(crate) url: goat2_contracts::screen_relay::ScreenRelayUrl,
    pub(crate) open_new_tab: bool,
}

/// One `live_view_close_tab` frame (the person closed a host-served Browser tab).
pub(crate) struct SpawnCloseTabRequest {
    pub(crate) req_id: String,
    pub(crate) ticket: Option<goat2_host_kit::live_access::LiveAccessTicket>,
    /// The caller's own grant, read again while the close runs (a phone: still paired, its session
    /// admitted and holding orchestration:operate); None for the person at this machine.
    pub(crate) grant: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub(crate) thread_id: ThreadId,
    pub(crate) tab_id: goat2_contracts::screen_relay::ScreenRelayTabId,
}

impl LiveViewControlQueue {
    /// remote_viewer: None for the person at this host (the local UI socket), whose desktop Take
    /// over keeps the hold while they use their own keyboard and mouse; a phone or a peer machine's
    /// stream names itself so its browser control shows in the "Remote viewer active" indicator.
    pub(super) fn spawn(
        host: Arc<dyn WsHost>,
        tx: Tx,
        conn_id: u64,
        remote_viewer: Option<goat2_contracts::LiveViewRemoteViewer>,
    ) -> Self {
        let local_person = remote_viewer.is_none();
        let (op_tx, mut op_rx) = mpsc::channel::<LiveViewControlOp>(LIVE_VIEW_CONTROL_QUEUE_CAP);
        let worker_host = host.clone();
        let worker_tx = tx.clone();
        tokio::spawn(async move {
            // When the last input was done. A wheel turn from before that is not played any more.
            let mut input_free = Instant::now();
            let mut held_key = None;
            while let Some(op) = op_rx.recv().await {
                match op {
                    LiveViewControlOp::Take {
                        req_id,
                        ticket,
                        alive,
                        thread_id,
                        surface,
                        tab_id,
                    } => {
                        // Remote live access: a take admitted before an opt-out never starts.
                        if let Some(denied) = super::live_access::ticket_refusal(ticket.as_ref()) {
                            send(
                                &worker_tx,
                                HostFrame::command_err(
                                    req_id,
                                    super::live_access::denied_error(denied),
                                ),
                            );
                            continue;
                        }
                        let fenced_req_id = req_id.clone();
                        let reply = match surface {
                            goat2_contracts::PreviewFrameSurface::Browser => {
                                match worker_host.browser_preview_frames() {
                                    Some(hub) => {
                                        let revoke_tx = worker_tx.clone();
                                        let on_revoked = Arc::new(move |control| {
                                            send(
                                                &revoke_tx,
                                                HostFrame::LiveViewControlChanged {
                                                    control,
                                                    machine: None,
                                                },
                                            );
                                        });
                                        let tab = tab_id.as_ref().map(|t| t.as_str());
                                        let taken = match remote_viewer {
                                            Some(viewer) => {
                                                hub.take_control_remote(
                                                    conn_id,
                                                    alive,
                                                    &thread_id,
                                                    tab,
                                                    Some(on_revoked),
                                                    viewer,
                                                )
                                                .await
                                            }
                                            None => {
                                                hub.take_control(
                                                    conn_id,
                                                    alive,
                                                    &thread_id,
                                                    tab,
                                                    Some(on_revoked),
                                                )
                                                .await
                                            }
                                        };
                                        match taken {
                                            Ok(control) => HostFrame::command_ok(
                                                req_id,
                                                goat2_contracts::CommandValue {
                                                    live_view_control: Some(Box::new(control)),
                                                    ..goat2_contracts::CommandValue::default()
                                                },
                                            ),
                                            Err(err) => HostFrame::command_err(
                                                req_id,
                                                live_view_control_err(err.code, err.message),
                                            ),
                                        }
                                    }
                                    None => HostFrame::command_err(
                                        req_id,
                                        live_view_control_err(
                                            "not_available",
                                            "Browser live view is not available on this host.",
                                        ),
                                    ),
                                }
                            }
                            goat2_contracts::PreviewFrameSurface::Desktop => {
                                match worker_host.preview_frames() {
                                    Some(hub) => {
                                        let revoke_tx = worker_tx.clone();
                                        let on_revoked = Arc::new(move |control| {
                                            send(
                                                &revoke_tx,
                                                HostFrame::LiveViewControlChanged {
                                                    control,
                                                    machine: None,
                                                },
                                            );
                                        });
                                        let taken = if local_person {
                                            hub.take_control_local(
                                                conn_id, alive, &thread_id, on_revoked,
                                            )
                                            .await
                                        } else {
                                            hub.take_control(conn_id, alive, &thread_id, on_revoked)
                                                .await
                                        };
                                        match taken {
                                            Ok(control) => HostFrame::command_ok(
                                                req_id,
                                                goat2_contracts::CommandValue {
                                                    live_view_control: Some(Box::new(control)),
                                                    ..goat2_contracts::CommandValue::default()
                                                },
                                            ),
                                            Err(err) => HostFrame::command_err(
                                                req_id,
                                                live_view_control_err(err.code, err.message),
                                            ),
                                        }
                                    }
                                    None => HostFrame::command_err(
                                        req_id,
                                        live_view_control_err(
                                            "not_available",
                                            "Desktop computer-use live view is not available on this host.",
                                        ),
                                    ),
                                }
                            }
                        };
                        // A take that committed while an opt-out landed is given back at once.
                        let reply = match super::live_access::ticket_refusal(ticket.as_ref()) {
                            Some(denied) => {
                                release_connection_lease(
                                    &worker_host,
                                    conn_id,
                                    &thread_id,
                                    surface,
                                    tab_id.as_ref(),
                                )
                                .await;
                                HostFrame::command_err(
                                    fenced_req_id,
                                    super::live_access::denied_error(denied),
                                )
                            }
                            None => reply,
                        };
                        send(&worker_tx, reply);
                    }
                    LiveViewControlOp::Release {
                        req_id,
                        thread_id,
                        surface,
                        tab_id,
                    } => {
                        let control_result = match surface {
                            goat2_contracts::PreviewFrameSurface::Browser => {
                                match worker_host.browser_preview_frames() {
                                    Some(hub) => {
                                        hub.release_control(
                                            conn_id,
                                            &thread_id,
                                            tab_id.as_ref().map(|t| t.as_str()),
                                        )
                                        .await
                                    }
                                    None => Ok(goat2_contracts::LiveViewControlState {
                                        thread_id,
                                        surface,
                                        tab_id,
                                        controller: goat2_contracts::LiveViewController::None,
                                        can_operate: false,
                                        generation: 0,
                                        viewport_width: None,
                                        viewport_height: None,
                                    }),
                                }
                            }
                            goat2_contracts::PreviewFrameSurface::Desktop => {
                                match worker_host.preview_frames() {
                                    Some(hub) => hub.release_control(conn_id, &thread_id).await,
                                    None => Ok(goat2_contracts::LiveViewControlState {
                                        thread_id,
                                        surface,
                                        tab_id,
                                        controller: goat2_contracts::LiveViewController::None,
                                        can_operate: false,
                                        generation: 0,
                                        viewport_width: None,
                                        viewport_height: None,
                                    }),
                                }
                            }
                        };
                        let reply = match control_result {
                            Ok(control) => HostFrame::command_ok(
                                req_id,
                                goat2_contracts::CommandValue {
                                    live_view_control: Some(Box::new(control)),
                                    ..goat2_contracts::CommandValue::default()
                                },
                            ),
                            Err(err) => HostFrame::command_err(
                                req_id,
                                live_view_control_err(err.code, err.message),
                            ),
                        };
                        send(&worker_tx, reply);
                    }
                    LiveViewControlOp::Input {
                        req_id,
                        ticket,
                        thread_id,
                        surface,
                        tab_id,
                        event,
                        arrived,
                    } => {
                        if let Some(denied) = super::live_access::ticket_refusal(ticket.as_ref()) {
                            send(
                                &worker_tx,
                                HostFrame::command_err(
                                    req_id,
                                    super::live_access::denied_error(denied),
                                ),
                            );
                            continue;
                        }
                        // On Windows a wheel turn or a key can take the front for a moment. A turn or a repeat of a
                        // held key that came while an input was under way is dropped, so none plays after the
                        // person's hand stopped.
                        let repeats = match &event {
                            goat2_contracts::LiveViewInputEvent::Wheel { .. } => true,
                            goat2_contracts::LiveViewInputEvent::Key { action, key, .. } => {
                                let down = (*action == goat2_contracts::LiveViewKeyAction::Down)
                                    .then(|| key.clone());
                                let repeats = down.is_some() && held_key == down;
                                held_key = down;
                                repeats
                            }
                            _ => false,
                        };
                        if cfg!(windows)
                            && surface == goat2_contracts::PreviewFrameSurface::Desktop
                            && repeats
                            && arrived < input_free
                        {
                            let late =
                                live_view_control_err("overloaded", "Another input was under way.");
                            send(&worker_tx, HostFrame::command_err(req_id, late));
                            continue;
                        }
                        let mut pause = Duration::ZERO;
                        let reply = match surface {
                            goat2_contracts::PreviewFrameSurface::Browser => {
                                match worker_host.browser_preview_frames() {
                                    Some(hub) => match hub
                                        .send_input(
                                            conn_id,
                                            &thread_id,
                                            tab_id.as_ref().map(|t| t.as_str()),
                                            event,
                                        )
                                        .await
                                    {
                                        Ok(ack) => HostFrame::command_ok(
                                            req_id,
                                            goat2_contracts::CommandValue {
                                                live_view_input: Some(Box::new(ack)),
                                                ..goat2_contracts::CommandValue::default()
                                            },
                                        ),
                                        Err(err) => HostFrame::command_err(
                                            req_id,
                                            live_view_control_err(err.code, err.message),
                                        ),
                                    },
                                    None => HostFrame::command_err(
                                        req_id,
                                        live_view_control_err(
                                            "not_available",
                                            "Browser live view is not available on this host.",
                                        ),
                                    ),
                                }
                            }
                            goat2_contracts::PreviewFrameSurface::Desktop => {
                                match worker_host.preview_frames() {
                                    Some(hub) => {
                                        match hub.send_input(conn_id, &thread_id, event).await {
                                            Ok(ack) => HostFrame::command_ok(
                                                req_id,
                                                goat2_contracts::CommandValue {
                                                    live_view_input: Some(Box::new(ack)),
                                                    ..goat2_contracts::CommandValue::default()
                                                },
                                            ),
                                            Err(err) => {
                                                if err.code == "user_active" {
                                                    // The driver refuses for a second after a person's input there.
                                                    pause = Duration::from_secs(1);
                                                }
                                                HostFrame::command_err(
                                                    req_id,
                                                    live_view_control_err(err.code, err.message),
                                                )
                                            }
                                        }
                                    }
                                    None => HostFrame::command_err(
                                        req_id,
                                        live_view_control_err(
                                            "not_available",
                                            "Desktop computer-use live view is not available on this host.",
                                        ),
                                    ),
                                }
                            }
                        };
                        input_free = Instant::now() + pause;
                        send(&worker_tx, reply);
                    }
                }
            }
        });
        Self {
            host,
            tx,
            conn_id,
            op_tx,
            thread_alive: Arc::new(std::sync::Mutex::new(HashMap::new())),
            navigate_sem: Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_NAVIGATES)),
            remote_viewer,
        }
    }

    pub(super) fn thread_token(
        &self,
        thread_id: &ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
    ) -> Arc<AtomicBool> {
        let mut map = self.thread_alive.lock().unwrap_or_else(|e| e.into_inner());
        map.entry((thread_id.clone(), surface))
            .or_insert_with(|| Arc::new(AtomicBool::new(true)))
            .clone()
    }

    /// A callback for [goat2_host_kit::live_access::LiveAccessFence::on_lowered]: clears this
    /// connection's control tokens of the lowered surface (queued takes fail) and gives back every
    /// lease it holds there, synchronously, before the new settings are published.
    pub(crate) fn surface_revoker(
        &self,
    ) -> impl Fn(goat2_contracts::LiveAccessSurface) + Send + Sync + 'static {
        let map = Arc::downgrade(&self.thread_alive);
        let host = Arc::downgrade(&self.host);
        let conn_id = self.conn_id;
        move |surface| {
            let Some(preview) = super::live_access::preview_surface_of(surface) else {
                return;
            };
            let Some(map) = map.upgrade() else {
                return;
            };
            let mut held = Vec::new();
            map.lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(thread_id, s), flag| {
                    if *s == preview {
                        flag.store(false, Ordering::SeqCst);
                        held.push(thread_id.clone());
                        false
                    } else {
                        true
                    }
                });
            // Giving a lease back spawns its key and button cleanup: only from inside a runtime (a
            // settings write always is; the cleared tokens already end the lease either way).
            if tokio::runtime::Handle::try_current().is_err() {
                return;
            }
            if let Some(host) = host.upgrade() {
                for thread_id in held {
                    match preview {
                        goat2_contracts::PreviewFrameSurface::Browser => {
                            if let Some(hub) = host.browser_preview_frames() {
                                hub.release_thread_for_connection(conn_id, &thread_id, None);
                            }
                        }
                        goat2_contracts::PreviewFrameSurface::Desktop => {
                            if let Some(hub) = host.preview_frames() {
                                hub.release_thread_for_connection(conn_id, &thread_id);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn revoke_all_thread_tokens(&self) {
        let mut map = self.thread_alive.lock().unwrap_or_else(|e| e.into_inner());
        for (_, flag) in map.drain() {
            flag.store(false, Ordering::SeqCst);
        }
    }

    /// Synchronously cancels any queued or in-flight takeover and releases every active lease held
    /// by this connection on `(thread_id, surface)` (never subject to the 64-slot queue cap).
    pub(crate) fn release_thread_now(
        &self,
        thread_id: &ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    ) -> goat2_contracts::LiveViewControlState {
        if let Some(flag) = self
            .thread_alive
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(thread_id.clone(), surface))
        {
            flag.store(false, Ordering::SeqCst);
        }
        match surface {
            goat2_contracts::PreviewFrameSurface::Browser => {
                match self.host.browser_preview_frames() {
                    Some(hub) => hub.release_thread_for_connection(
                        self.conn_id,
                        thread_id,
                        tab_id.as_ref().map(|t| t.as_str()),
                    ),
                    None => goat2_contracts::LiveViewControlState {
                        thread_id: thread_id.clone(),
                        surface,
                        tab_id,
                        controller: goat2_contracts::LiveViewController::None,
                        can_operate: false,
                        generation: 0,
                        viewport_width: None,
                        viewport_height: None,
                    },
                }
            }
            goat2_contracts::PreviewFrameSurface::Desktop => match self.host.preview_frames() {
                Some(hub) => hub.release_thread_for_connection(self.conn_id, thread_id),
                None => goat2_contracts::LiveViewControlState {
                    thread_id: thread_id.clone(),
                    surface,
                    tab_id,
                    controller: goat2_contracts::LiveViewController::None,
                    can_operate: false,
                    generation: 0,
                    viewport_width: None,
                    viewport_height: None,
                },
            },
        }
    }

    pub(crate) fn enqueue_take(
        &self,
        req_id: String,
        ticket: Option<goat2_host_kit::live_access::LiveAccessTicket>,
        conn_alive: Arc<AtomicBool>,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    ) {
        let alive = goat2_host_screen::screen::live_control::ControlAlive::with_thread(
            conn_alive,
            self.thread_token(&thread_id, surface),
        );
        if let Err(err) = self.op_tx.try_send(LiveViewControlOp::Take {
            req_id: req_id.clone(),
            ticket,
            alive,
            thread_id,
            surface,
            tab_id,
        }) {
            let msg = match err {
                mpsc::error::TrySendError::Full(_) => "Live-view input queue is full; slow down.",
                mpsc::error::TrySendError::Closed(_) => "Live-view control session closed.",
            };
            send(
                &self.tx,
                HostFrame::command_err(req_id, live_view_control_err("overloaded", msg)),
            );
        }
    }

    pub(crate) fn enqueue_release(
        &self,
        req_id: String,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
    ) {
        // The release waits behind the inputs before it, so end what must not wait here.
        if surface == goat2_contracts::PreviewFrameSurface::Desktop
            && let Some(hub) = self.host.preview_frames()
        {
            hub.end_front(self.conn_id, &thread_id);
        }
        if let Err(err) = self.op_tx.try_send(LiveViewControlOp::Release {
            req_id,
            thread_id,
            surface,
            tab_id,
        }) {
            // Queue is full or closed: NEVER drop or reject an explicit "Give back" release
            // (Rule 4). Synchronously drop the lease, cancel queued takes, and reply ok.
            let op = match err {
                mpsc::error::TrySendError::Full(op) | mpsc::error::TrySendError::Closed(op) => op,
            };
            if let LiveViewControlOp::Release {
                req_id,
                thread_id,
                surface,
                tab_id,
            } = op
            {
                let control = self.release_thread_now(&thread_id, surface, tab_id);
                send(
                    &self.tx,
                    HostFrame::command_ok(
                        req_id,
                        goat2_contracts::CommandValue {
                            live_view_control: Some(Box::new(control)),
                            ..goat2_contracts::CommandValue::default()
                        },
                    ),
                );
            }
        }
    }

    pub(crate) fn enqueue_input(
        &self,
        req_id: String,
        ticket: Option<goat2_host_kit::live_access::LiveAccessTicket>,
        thread_id: ThreadId,
        surface: goat2_contracts::PreviewFrameSurface,
        tab_id: Option<goat2_contracts::screen_relay::ScreenRelayTabId>,
        event: goat2_contracts::LiveViewInputEvent,
    ) {
        if let Err(err) = self.op_tx.try_send(LiveViewControlOp::Input {
            req_id: req_id.clone(),
            ticket,
            thread_id,
            surface,
            tab_id,
            event,
            arrived: Instant::now(),
        }) {
            let msg = match err {
                mpsc::error::TrySendError::Full(_) => "Live-view input queue is full; slow down.",
                mpsc::error::TrySendError::Closed(_) => "Live-view control session closed.",
            };
            send(
                &self.tx,
                HostFrame::command_err(req_id, live_view_control_err("overloaded", msg)),
            );
        }
    }

    /// Runs a browser live-view open/navigate off the shared FIFO input queue behind a bounded
    /// per-connection semaphore so slow page loads never head-of-line block `"Give back"`
    /// (`enqueue_release`) across Desktop CUA or other browser tabs.
    pub(crate) fn spawn_navigate(&self, req: SpawnNavigateRequest) {
        let SpawnNavigateRequest {
            req_id,
            ticket,
            conn_alive,
            thread_id,
            tab_id,
            url,
            open_new_tab,
        } = req;
        let Ok(permit) = Arc::clone(&self.navigate_sem).try_acquire_owned() else {
            send(
                &self.tx,
                HostFrame::command_err(
                    req_id,
                    live_view_control_err(
                        "overloaded",
                        "Too many remote browser navigations in flight; wait a moment.",
                    ),
                ),
            );
            return;
        };
        let alive = goat2_host_screen::screen::live_control::ControlAlive::with_thread(
            conn_alive,
            self.thread_token(&thread_id, goat2_contracts::PreviewFrameSurface::Browser),
        );
        let host = self.host.clone();
        let tx = self.tx.clone();
        let conn_id = self.conn_id;
        let remote = self.remote_viewer.is_some();
        tokio::spawn(async move {
            let _permit = permit;
            if let Some(denied) = super::live_access::ticket_refusal(ticket.as_ref()) {
                send(
                    &tx,
                    HostFrame::command_err(req_id, super::live_access::denied_error(denied)),
                );
                return;
            }
            let Some(hub) = host.browser_preview_frames() else {
                send(
                    &tx,
                    HostFrame::command_err(
                        req_id,
                        live_view_control_err(
                            "not_available",
                            "Browser live view is not available on this host.",
                        ),
                    ),
                );
                return;
            };
            let result = hub
                .navigate_tab_as(
                    conn_id,
                    alive.clone(),
                    &thread_id,
                    tab_id.as_ref().map(|t| t.as_str()),
                    url,
                    open_new_tab,
                    remote,
                )
                .await;
            if let Some(denied) = super::live_access::ticket_refusal(ticket.as_ref()) {
                send(
                    &tx,
                    HostFrame::command_err(req_id, super::live_access::denied_error(denied)),
                );
                return;
            }
            if !alive.is_alive() {
                send(
                    &tx,
                    HostFrame::command_err(
                        req_id,
                        live_view_control_err(
                            "not_in_control",
                            "Live-view session ended before navigation finished.",
                        ),
                    ),
                );
                return;
            }
            let reply = match result {
                Ok(control) => HostFrame::command_ok(
                    req_id,
                    goat2_contracts::CommandValue {
                        live_view_control: Some(Box::new(control)),
                        ..goat2_contracts::CommandValue::default()
                    },
                ),
                Err(err) => {
                    HostFrame::command_err(req_id, live_view_control_err(err.code, err.message))
                }
            };
            send(&tx, reply);
        });
    }

    /// Closes one browser tab of a thread for the person who closed its Browser tab, outside the
    /// ordered control queue and under the navigation bound (a close waits for the tab's browser).
    /// The close finishes even when this connection ends first: the person already asked for it.
    pub(crate) fn spawn_close_tab(&self, req: SpawnCloseTabRequest) {
        let SpawnCloseTabRequest {
            req_id,
            ticket,
            grant,
            thread_id,
            tab_id,
        } = req;
        let Ok(permit) = Arc::clone(&self.navigate_sem).try_acquire_owned() else {
            send(
                &self.tx,
                HostFrame::command_err(
                    req_id,
                    live_view_control_err(
                        "overloaded",
                        "Too many browser tab changes in flight; close the tab again in a moment.",
                    ),
                ),
            );
            return;
        };
        let host = self.host.clone();
        let tx = self.tx.clone();
        let remote = self.remote_viewer.is_some();
        tokio::spawn(async move {
            let _permit = permit;
            // A phone's pairing, scope or live control access can end while the close waits: the hub
            // reads them again after every wait and before it sends, and the tab's browser reads them
            // at the moment it would write or start the close.
            let ticket = Arc::new(ticket);
            let still_allowed: Arc<dyn Fn() -> bool + Send + Sync> = {
                let ticket = ticket.clone();
                Arc::new(move || {
                    grant.as_ref().is_none_or(|grant| grant())
                        && super::live_access::ticket_refusal(ticket.as_ref().as_ref()).is_none()
                })
            };
            let closed =
                close_live_view_tab(&*host, &thread_id, &tab_id, remote, still_allowed).await;
            let closed = match super::live_access::ticket_refusal(ticket.as_ref().as_ref()) {
                Some(denied) if closed.is_err() => Err(super::live_access::denied_error(denied)),
                _ => closed,
            };
            let reply = match closed {
                Ok(()) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue::default()),
                Err(error) => HostFrame::command_err(req_id, error),
            };
            send(&tx, reply);
        });
    }
}

/// Admits a peer's live control of this machine's browser (the ticket a peer close carries).
#[allow(
    clippy::result_large_err,
    reason = "CommandError is the wire error the peer panel answers with"
)]
pub(crate) fn admit_peer_browser_control(
    host: &dyn WsHost,
) -> Result<Option<goat2_host_kit::live_access::LiveAccessTicket>, goat2_contracts::CommandError> {
    super::live_access::admit(
        host,
        goat2_contracts::PreviewFrameSurface::Browser,
        goat2_contracts::LiveAccessMode::Control,
    )
    .map_err(super::live_access::denied_error)
}

/// Closes `tab_id` of `thread_id` through the host's browser live view (a local client, a phone,
/// or another machine's peer panel when `remote`). Ok when the tab closed now or was already gone.
pub(crate) async fn close_live_view_tab(
    host: &dyn WsHost,
    thread_id: &ThreadId,
    tab_id: &goat2_contracts::screen_relay::ScreenRelayTabId,
    remote: bool,
    still_allowed: Arc<dyn Fn() -> bool + Send + Sync>,
) -> Result<(), goat2_contracts::CommandError> {
    let Some(hub) = host.browser_preview_frames() else {
        return Err(live_view_control_err(
            "not_available",
            "Browser live view is not available on this host, so the tab could not be closed.",
        ));
    };
    hub.close_tab_as(
        goat2_host_screen::screen::live_control::LiveCloseTabRequest {
            thread_id,
            tab_id: tab_id.as_str(),
            remote,
            still_allowed,
        },
    )
    .await
    .map(|_| ())
    .map_err(|err| live_view_control_err(err.code, err.message))
}

/// The owner side of `live_view_close_tab` from another machine (`PeerRpcBody::UiThreadPanel`),
/// after the caller admitted the peer's live control ticket and checked the thread: `peer_allowed`
/// (the peer still may control threads here) and the ticket are read again while the close runs,
/// and the close follows the person's remote Pause here.
pub(crate) async fn close_live_view_tab_for_peer(
    host: &dyn WsHost,
    thread_id: &ThreadId,
    tab_id: &goat2_contracts::screen_relay::ScreenRelayTabId,
    ticket: Option<goat2_host_kit::live_access::LiveAccessTicket>,
    peer_allowed: Arc<dyn Fn() -> bool + Send + Sync>,
) -> Result<(), goat2_contracts::CommandError> {
    let ticket = Arc::new(ticket);
    let still_allowed: Arc<dyn Fn() -> bool + Send + Sync> = {
        let ticket = ticket.clone();
        Arc::new(move || {
            peer_allowed() && super::live_access::ticket_refusal(ticket.as_ref().as_ref()).is_none()
        })
    };
    let closed = close_live_view_tab(host, thread_id, tab_id, true, still_allowed).await;
    match super::live_access::ticket_refusal(ticket.as_ref().as_ref()) {
        Some(denied) if closed.is_err() => Err(super::live_access::denied_error(denied)),
        _ => closed,
    }
}

/// Gives back this connection's lease on one live view (a take that lost its live access ticket).
async fn release_connection_lease(
    host: &Arc<dyn WsHost>,
    conn_id: u64,
    thread_id: &ThreadId,
    surface: goat2_contracts::PreviewFrameSurface,
    tab_id: Option<&goat2_contracts::screen_relay::ScreenRelayTabId>,
) {
    match surface {
        goat2_contracts::PreviewFrameSurface::Browser => {
            if let Some(hub) = host.browser_preview_frames() {
                let _ = hub
                    .release_control(conn_id, thread_id, tab_id.map(|t| t.as_str()))
                    .await;
            }
        }
        goat2_contracts::PreviewFrameSurface::Desktop => {
            if let Some(hub) = host.preview_frames() {
                let _ = hub.release_control(conn_id, thread_id).await;
            }
        }
    }
}
