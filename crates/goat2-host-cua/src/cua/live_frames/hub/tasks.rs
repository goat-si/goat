use super::*;

impl LiveFramesHub {
    pub fn new(
        provider: Arc<dyn LiveControlProvider>,
        source: Arc<dyn FrameCaptureSource>,
    ) -> Arc<Self> {
        Self::with_control(provider, source, None)
    }

    pub fn with_control(
        provider: Arc<dyn LiveControlProvider>,
        source: Arc<dyn FrameCaptureSource>,
        control: Option<Arc<DesktopLiveControl>>,
    ) -> Arc<Self> {
        let (frame_tx, frame_rx) = mpsc::unbounded_channel();
        let state_signal = provider.state_signal();
        let hub = Arc::new(Self {
            state: Arc::new(Mutex::new(HubState {
                next_viewer_id: 1,
                viewers: HashMap::new(),
                active_frames_id: 0,
                active_targets: Vec::new(),
                active_private_mode: false,
                frame_seq: HashMap::new(),
                next_frame_at: HashMap::new(),
                last_helper_unavailable: HashMap::new(),
                started_at: Instant::now(),
                needs_retry: false,
            })),
            provider,
            source,
            control,
            state_signal: state_signal.clone(),
            wake: Arc::new(Notify::new()),
            source_wake: Arc::new(Notify::new()),
            retry_wake: Arc::new(Notify::new()),
            pending_source_cmd: Arc::new(Mutex::new(None)),
            source_idle: tokio::sync::watch::channel(true).0,
            #[cfg(test)]
            capture_idle_waiting: Notify::new(),
            #[cfg(test)]
            timer_wakes: std::sync::atomic::AtomicU64::new(0),
            reconcile_lock: Arc::new(tokio::sync::Mutex::new(())),
            frame_tx,
            shutdown: Arc::new(AtomicBool::new(false)),
            task: Mutex::new(None),
            state_task: Mutex::new(None),
            source_task: Mutex::new(None),
        });

        // Dedicated listener keeps a `Notified` waiter registered continuously so control-state
        // bumps are never missed while reconcile or deliver is running.
        let state_wake = hub.wake.clone();
        let state_shutdown = hub.shutdown.clone();
        let state_handle = tokio::spawn(async move {
            loop {
                let notified = state_signal.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if state_shutdown.load(Ordering::Acquire) {
                    break;
                }
                notified.await;
                if state_shutdown.load(Ordering::Acquire) {
                    break;
                }
                state_wake.notify_one();
            }
        });
        *hub.state_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(state_handle);

        // Dedicated helper-I/O task applies the latest capture plan asynchronously so stop,
        // pause, private, and revocation refusals are published immediately without waiting on
        // helper stdin writes or RPC acknowledgements.
        let source_runner = Arc::downgrade(&hub);
        let source_wake = hub.source_wake.clone();
        let source_shutdown = hub.shutdown.clone();
        let source_handle = tokio::spawn(async move {
            Self::source_loop(source_runner, source_wake, source_shutdown).await;
        });
        *hub.source_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(source_handle);

        let runner = Arc::downgrade(&hub);
        let wake = hub.wake.clone();
        let retry_wake = hub.retry_wake.clone();
        let shutdown = hub.shutdown.clone();
        let handle = tokio::spawn(async move {
            Self::run_loop(runner, wake, retry_wake, frame_rx, shutdown).await;
        });
        *hub.task.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle);
        hub
    }

    /// Subscribes a viewer to live desktop frames for `watch`.
    pub fn subscribe(&self, watch: PreviewFrameWatch) -> PreviewFrameSubscription {
        let queue = ViewerQueue::new();
        let viewer_id = {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let id = st.next_viewer_id;
            st.next_viewer_id = st.next_viewer_id.saturating_add(1);
            st.viewers.insert(
                id,
                ViewerEntry {
                    watch,
                    queue: queue.clone(),
                    last_unavailable: None,
                    private_sticky: false,
                },
            );
            id
        };
        self.wake.notify_one();
        self.state_signal.bump();
        PreviewFrameSubscription {
            viewer_id,
            hub_state: self.state.clone(),
            hub_wake: self.wake.clone(),
            state_signal: self.state_signal.clone(),
            queue,
        }
    }

    /// Number of currently subscribed viewers (for diagnostics and tests).
    pub fn viewer_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .viewers
            .len()
    }

    /// Each timer is armed only while it has work (Perf-R7): the reconcile tick while a viewer
    /// watches, the retry tick while a failed capture waits. An idle hub sleeps on its channels
    /// alone; a viewer or a failure wakes it at once through `wake` / `retry_wake`.
    pub(super) async fn run_loop(
        hub_weak: std::sync::Weak<Self>,
        wake: Arc<Notify>,
        retry_wake: Arc<Notify>,
        mut frame_rx: mpsc::UnboundedReceiver<HelperFrameMessage>,
        shutdown: Arc<AtomicBool>,
    ) {
        let reconcile_every = Duration::from_millis(RECONCILE_MS);
        let retry_every = Duration::from_millis(RETRY_MS);
        let mut reconcile_at: Option<tokio::time::Instant> = None;
        let mut retry_at: Option<tokio::time::Instant> = None;

        loop {
            if shutdown.load(Ordering::Acquire) {
                break;
            }
            {
                let Some(hub) = hub_weak.upgrade() else {
                    break;
                };
                let (watched, needs_retry) = {
                    let st = hub.state.lock().unwrap_or_else(PoisonError::into_inner);
                    (!st.viewers.is_empty(), st.needs_retry)
                };
                let now = tokio::time::Instant::now();
                reconcile_at = watched.then(|| reconcile_at.unwrap_or(now + reconcile_every));
                retry_at = needs_retry.then(|| retry_at.unwrap_or(now + retry_every));
            }
            tokio::select! {
                biased;
                _ = wake.notified() => {
                    let Some(hub) = hub_weak.upgrade() else { break; };
                    hub.reconcile().await;
                }
                msg = frame_rx.recv() => {
                    let Some(msg) = msg else { break; };
                    let Some(hub) = hub_weak.upgrade() else { break; };
                    hub.deliver(msg).await;
                }
                _ = retry_wake.notified() => {}
                _ = sleep_until_armed(retry_at), if retry_at.is_some() => {
                    retry_at = None;
                    let Some(hub) = hub_weak.upgrade() else { break; };
                    #[cfg(test)]
                    hub.timer_wakes.fetch_add(1, Ordering::Relaxed);
                    let needs_retry = hub.state.lock().unwrap_or_else(PoisonError::into_inner).needs_retry;
                    if needs_retry {
                        hub.reconcile().await;
                    }
                }
                _ = sleep_until_armed(reconcile_at), if reconcile_at.is_some() => {
                    reconcile_at = None;
                    let Some(hub) = hub_weak.upgrade() else { break; };
                    #[cfg(test)]
                    hub.timer_wakes.fetch_add(1, Ordering::Relaxed);
                    if hub.viewer_count() > 0 {
                        hub.reconcile().await;
                    }
                }
            }
        }
    }

    pub(super) async fn source_loop(
        hub_weak: std::sync::Weak<Self>,
        source_wake: Arc<Notify>,
        shutdown: Arc<AtomicBool>,
    ) {
        loop {
            let cmd = {
                let Some(hub) = hub_weak.upgrade() else {
                    break;
                };
                let next = hub
                    .pending_source_cmd
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                (hub, next)
            };
            let (hub, maybe_cmd) = cmd;
            let Some(cmd) = maybe_cmd else {
                drop(hub);
                if shutdown.load(Ordering::Acquire) {
                    break;
                }
                source_wake.notified().await;
                continue;
            };
            match cmd {
                SourceCommand::Stop { frames_id } => {
                    let stop = async {
                        let _ = hub
                            .source
                            .set_targets(frames_id, Vec::new(), false, hub.frame_tx.clone())
                            .await;
                        // Only stop the helper if no newer Apply command arrived while stopping.
                        let has_newer = hub
                            .pending_source_cmd
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .is_some();
                        if !has_newer {
                            hub.source.stop().await;
                        }
                    };
                    if tokio::time::timeout(CAPTURE_STOP_DEADLINE, stop)
                        .await
                        .is_err()
                    {
                        hub.source.cancel_pending();
                        tracing::warn!("live frames capture did not stop within its deadline");
                    }
                }
                SourceCommand::Apply {
                    frames_id,
                    targets,
                    private_mode,
                } => {
                    if let Err(err) = hub
                        .source
                        .set_targets(frames_id, targets, private_mode, hub.frame_tx.clone())
                        .await
                    {
                        let current_gen = hub.state_signal.generation();
                        let mut st = hub.state.lock().unwrap_or_else(PoisonError::into_inner);
                        // Ignore errors from a superseded request: a newer reconcile already took over.
                        if st.active_frames_id != frames_id {
                            continue;
                        }
                        tracing::warn!(
                            target: "goat2_host::cua::live_frames",
                            "failed to apply live capture targets: {err}"
                        );
                        // Invalidate the failed request's frames_id so late frames never pass
                        // (mirrors v1 `DesktopFrames.ts` UNSENT semantics).
                        st.active_frames_id = st.active_frames_id.saturating_add(1);
                        st.next_frame_at.clear();
                        st.needs_retry = true;
                        hub.retry_wake.notify_one();
                        let active_keys: Vec<String> =
                            st.active_targets.iter().map(|t| t.key.clone()).collect();
                        for entry in st.viewers.values_mut() {
                            let key = entry.watch.key();
                            if active_keys.contains(&key) {
                                entry.send_unavailable(
                                    PreviewFrameNoPicture::CaptureFailed,
                                    current_gen,
                                );
                            }
                        }
                    }
                }
            }
            let pending = hub
                .pending_source_cmd
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if pending.is_none() {
                hub.source_idle.send_replace(true);
            }
        }
    }

    pub(super) async fn gate_for(&self, watch: &PreviewFrameWatch) -> (FrameGate, bool) {
        let mut snap = self.provider.snapshot(watch).await;
        if !self.source.supports_frames() {
            snap.frames_supported = false;
        }
        let private_mode = snap.private_mode_enabled;
        let mask = DisplayMaskPolicy::default_security(private_mode);
        (frame_gate(&snap, &mask), private_mode)
    }
}

/// Sleeps until an armed deadline; an unarmed one never fires (its select arm is also disabled).
async fn sleep_until_armed(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}
