//! The capture worker: plans due captures, captures each tab and delivers frames to viewers.
use super::attached::AttachedResolve;
use super::*;

/// Only emit destructive `CaptureFailed` after sustained transient capture skips (3-5s window).
const TRANSIENT_FAILURE_DEBOUNCE: Duration = Duration::from_millis(3_500);

fn is_transient_capture_refusal(reason: &ScreenTabRefusalReason, attached: bool) -> bool {
    matches!(
        reason,
        ScreenTabRefusalReason::Expired | ScreenTabRefusalReason::TransientFrameNavigation
    ) || (attached && matches!(reason, ScreenTabRefusalReason::Unavailable))
        || matches!(
            reason.as_str(),
            "expired" | "unpainted_tab" | "page_changed" | "transient_frame_navigation"
        )
}

impl BrowserLiveFramesHub {
    pub(super) async fn run_worker(
        self: Arc<Self>,
        owners_rx: Option<tokio::sync::broadcast::Receiver<TabOwner>>,
    ) {
        // Drain desktop TabOwner events concurrently in a dedicated task so mid-flight captures
        // or multi-tab workloads can NEVER block or starve owner/close fencing.
        let _owner_watcher = OwnerWatcherGuard(owners_rx.map(|mut rx| {
            let hub = Arc::clone(&self);
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(owner) => hub.handle_desktop_owner_event(owner),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            hub.handle_desktop_owner_lag();
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            })
        }));

        let mut in_flight: HashSet<CaptureKey> = HashSet::new();
        let mut in_flight_tasks: tokio::task::JoinSet<CaptureKey> = tokio::task::JoinSet::new();

        loop {
            let plan = self.build_capture_plan(&in_flight);
            if plan.empty {
                in_flight_tasks.abort_all();
                in_flight.clear();
                self.worker_running.store(false, Ordering::Release);
                // Re-check after clearing flag so a concurrent subscribe or take_control never orphans the hub.
                let still_empty = self
                    .viewers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_empty()
                    && !self.control.has_leases();
                if !still_empty
                    && self
                        .worker_running
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    continue;
                }
                break;
            }

            if !plan.due.is_empty() {
                for target in plan.due {
                    let key = target.key();
                    if in_flight.insert(key.clone()) {
                        let hub = Arc::clone(&self);
                        in_flight_tasks.spawn(async move {
                            if target.cast {
                                hub.follow_cast(&target).await;
                            } else {
                                hub.capture_target(target).await;
                            }
                            key
                        });
                    }
                }
            }

            let wake = self.wake.notified();
            tokio::pin!(wake);
            if let Some(sleep_until) = plan.next_wake {
                let sleep = tokio::time::sleep_until(sleep_until);
                tokio::pin!(sleep);
                tokio::select! {
                    biased;
                    Some(joined) = in_flight_tasks.join_next(), if !in_flight_tasks.is_empty() => {
                        if let Ok(key) = joined {
                            in_flight.remove(&key);
                        }
                    }
                    () = &mut wake => {}
                    () = &mut sleep => {}
                }
            } else {
                tokio::select! {
                    biased;
                    Some(joined) = in_flight_tasks.join_next(), if !in_flight_tasks.is_empty() => {
                        if let Ok(key) = joined {
                            in_flight.remove(&key);
                        }
                    }
                    () = &mut wake => {}
                }
            }
        }
    }

    pub(super) fn build_capture_plan(&self, in_flight: &HashSet<CaptureKey>) -> CapturePlan {
        let now = Instant::now();
        let viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        if viewers.is_empty() {
            return CapturePlan {
                empty: !self.control.has_leases(),
                due: Vec::new(),
                next_wake: None,
            };
        }

        // Viewers of one tab share one capture tick. HD viewers share it only at the same width, so
        // nobody is sent an HD frame they did not ask for.
        let mut grouped: HashMap<CaptureKey, GroupedTarget> = HashMap::new();
        let mut earliest_wake: Option<Instant> = None;

        let has_attached = self.attached.get().is_some();
        for (&id, entry) in viewers.iter() {
            let key = entry.key(now, has_attached);
            if in_flight.contains(&key) {
                continue;
            }
            let due_at = entry.next_due_at.unwrap_or(now);
            if due_at > now {
                earliest_wake = Some(match earliest_wake {
                    Some(prev) => prev.min(due_at),
                    None => due_at,
                });
                continue;
            }
            let cast = key.3;
            let local_owner = key.4;
            let group = grouped.entry(key).or_insert_with(|| GroupedTarget {
                thread_id: entry.watch.thread_id.clone(),
                tab_id: entry.watch.tab_id.clone(),
                max_width: entry.watch.ask.max_width,
                max_bytes: entry.watch.ask.max_bytes,
                dpr: entry.watch.ask.dpr,
                cast,
                local_owner,
                wants_port_cast: entry.watch.ask.cast_interval_ms.is_some(),
                viewer_ids: Vec::new(),
            });
            group.include(&entry.watch.ask);
            group.viewer_ids.push(id);
        }

        CapturePlan {
            empty: false,
            due: grouped.into_values().collect(),
            next_wake: earliest_wake,
        }
    }

    pub(super) async fn capture_target(&self, target: GroupedTarget) {
        let now = Instant::now();
        let attached = self.attached.get();
        if !self.port.enabled() && attached.is_none() {
            self.deliver_unavailable(
                &target.viewer_ids,
                PreviewFrameNoPicture::Unsupported,
                false,
                now,
            );
            return;
        }
        // Explicit Follow-Active always follows the connected external browser; otherwise GOAT browser comes first.
        let (thread, wanted) = (&target.thread_id, target.tab_id.as_deref());
        let follow_active = target.local_owner && wanted == Some(FOLLOW_ACTIVE_TAB_ID);
        let found = if follow_active {
            None
        } else {
            self.port.resolve_live_tab(thread, wanted)
        };
        let attached = attached.filter(|_| found.is_none());
        let tab_ref = match (found, attached) {
            (Some(tab), _) => tab,
            (None, Some(tabs)) => match tabs.resolve(thread, wanted, target.local_owner) {
                AttachedResolve::Tab(tab) => tab,
                AttachedResolve::Private => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::Private,
                        true,
                        now,
                    );
                    return;
                }
                AttachedResolve::None => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::WindowGone,
                        false,
                        now,
                    );
                    return;
                }
            },
            (None, None) => {
                self.deliver_unavailable(
                    &target.viewer_ids,
                    PreviewFrameNoPicture::WindowGone,
                    false,
                    now,
                );
                return;
            }
        };

        let allow_human_owner = self.is_human_takeover(&target.thread_id, tab_ref.tab_id.as_str());
        let gen_before = self.signal.generation();
        let request = ScreenTabRequest::LiveFrame {
            tab_ref: tab_ref.clone(),
            // A desktop before frameCap refuses a width above 960 and ignores the cap: without the
            // width it answers its 960 px frame.
            max_width: (target.max_width <= LEGACY_BROWSER_MAX_WIDTH).then_some(target.max_width),
            quality: Some(DEFAULT_LIVE_FRAME_QUALITY),
            allow_human_owner: Some(allow_human_owner),
            frame_cap: target.frame_cap(),
        };
        let deadline = now + CAPTURE_DEADLINE;
        let sent = match attached {
            Some(tabs) => {
                tabs.live_frame(thread, &tab_ref, request, deadline, target.local_owner)
                    .await
            }
            None => self.port.send_live_frame(thread, request, deadline).await,
        };

        let captured_done = Instant::now();
        match sent {
            TabSend::Answered(ScreenTabOutcome::Ok {
                value: Some(val), ..
            }) => {
                // Fail closed if the gate generation advanced while the capture was in flight.
                if self.signal.generation() != gen_before {
                    self.mark_sent_at(&target.viewer_ids, captured_done);
                    return;
                }
                let seq = self.next_frame_seq.fetch_add(1, Ordering::Relaxed);
                let age_ms =
                    u64::try_from(captured_done.saturating_duration_since(now).as_millis())
                        .unwrap_or(0);
                match validate_live_frame_value_with_len(
                    val.as_value(),
                    seq,
                    age_ms,
                    target.max_width,
                ) {
                    Some((event, frame_bytes)) => {
                        self.deliver_frame(
                            &target.viewer_ids,
                            event,
                            frame_bytes,
                            gen_before,
                            captured_done,
                        );
                    }
                    None => {
                        self.deliver_unavailable(
                            &target.viewer_ids,
                            PreviewFrameNoPicture::CaptureFailed,
                            false,
                            captured_done,
                        );
                    }
                }
            }
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => match reason {
                ScreenTabRefusalReason::RedactionRefused
                | ScreenTabRefusalReason::DevtoolsOpen
                | ScreenTabRefusalReason::RedactionHistoryLost
                | ScreenTabRefusalReason::RestrictedUrl
                | ScreenTabRefusalReason::BlockedHost => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::Private,
                        true,
                        captured_done,
                    );
                }
                ScreenTabRefusalReason::UserInControl => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::Paused,
                        true,
                        captured_done,
                    );
                }
                ScreenTabRefusalReason::TabClosed | ScreenTabRefusalReason::NotOwner => {
                    self.port
                        .forget_live_tab(&target.thread_id, tab_ref.tab_id.as_str());
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::WindowGone,
                        true,
                        captured_done,
                    );
                }
                ScreenTabRefusalReason::StaleGeneration => {
                    if attached.is_some() {
                        self.deliver_transient_failure(&target.viewer_ids, captured_done);
                    } else {
                        self.port
                            .forget_live_tab(&target.thread_id, tab_ref.tab_id.as_str());
                        self.deliver_unavailable(
                            &target.viewer_ids,
                            PreviewFrameNoPicture::WindowGone,
                            true,
                            captured_done,
                        );
                    }
                }
                ScreenTabRefusalReason::UnsupportedOp => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::Unsupported,
                        false,
                        captured_done,
                    );
                }
                ref other if is_transient_capture_refusal(other, attached.is_some()) => {
                    self.deliver_transient_failure(&target.viewer_ids, captured_done);
                }
                _ => {
                    self.deliver_unavailable(
                        &target.viewer_ids,
                        PreviewFrameNoPicture::CaptureFailed,
                        false,
                        captured_done,
                    );
                }
            },
            TabSend::Unavailable => {
                self.deliver_unavailable(
                    &target.viewer_ids,
                    PreviewFrameNoPicture::WindowGone,
                    false,
                    captured_done,
                );
            }
            TabSend::Answered(_) | TabSend::NotSent | TabSend::NoAnswer => {
                self.deliver_transient_failure(&target.viewer_ids, captured_done);
            }
        }
    }

    pub(super) fn mark_sent_at(&self, viewer_ids: &[u64], at: Instant) {
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        for id in viewer_ids {
            if let Some(entry) = viewers.get_mut(id) {
                let interval = Duration::from_millis(u64::from(entry.watch.ask.frame_interval_ms));
                entry.next_due_at = Some(at + interval);
            }
        }
    }

    pub(super) fn deliver_frame(
        &self,
        viewer_ids: &[u64],
        event: PreviewFrameEvent,
        frame_bytes: usize,
        generation: u64,
        at: Instant,
    ) {
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        for id in viewer_ids {
            if let Some(entry) = viewers.get_mut(id) {
                let interval = Duration::from_millis(u64::from(entry.watch.ask.frame_interval_ms));
                entry.next_due_at = Some(at + interval);
                entry.cast_shown = None;
                if frame_bytes > entry.watch.ask.max_bytes {
                    let reason = PreviewFrameNoPicture::CaptureFailed;
                    let should_send = entry.last_unavailable != Some(reason);
                    entry.last_unavailable = Some(reason);
                    if should_send {
                        entry.queue.push_unavailable(reason, generation);
                    }
                } else {
                    entry.last_unavailable = None;
                    entry.transient_failure_since = None;
                    entry.queue.push_frame(event.clone(), generation);
                }
            }
        }
    }

    /// Debounces transient capture skips (`expired`, `unpainted_tab`, `page_changed`,
    /// `stale_generation`, etc.) so single skips never emit destructive `CaptureFailed`.
    /// Only emits `CaptureFailed` after sustained failure for [TRANSIENT_FAILURE_DEBOUNCE].
    pub(super) fn deliver_transient_failure(&self, viewer_ids: &[u64], at: Instant) {
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        let gate_gen = self.signal.generation();
        for id in viewer_ids {
            if let Some(entry) = viewers.get_mut(id) {
                let interval = Duration::from_millis(u64::from(entry.watch.ask.frame_interval_ms));
                entry.next_due_at = Some(at + interval);
                entry.cast_shown = None;
                let since = *entry.transient_failure_since.get_or_insert(at);
                if at.saturating_duration_since(since) >= TRANSIENT_FAILURE_DEBOUNCE {
                    let reason = PreviewFrameNoPicture::CaptureFailed;
                    let should_send = entry.last_unavailable != Some(reason);
                    entry.last_unavailable = Some(reason);
                    if should_send {
                        entry.queue.push_unavailable(reason, gate_gen);
                    }
                }
            }
        }
    }

    pub(super) fn deliver_unavailable(
        &self,
        viewer_ids: &[u64],
        reason: PreviewFrameNoPicture,
        bump_generation: bool,
        at: Instant,
    ) {
        let mut viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        // A refusal that only repeats itself closes no gate again: every bump makes all casts draw anew.
        let is_news = viewer_ids
            .iter()
            .filter_map(|id| viewers.get(id))
            .any(|entry| entry.last_unavailable != Some(reason));
        let gate_gen = if bump_generation && is_news {
            self.signal.bump()
        } else {
            self.signal.generation()
        };
        for id in viewer_ids {
            if let Some(entry) = viewers.get_mut(id) {
                let retry_delay = match reason {
                    PreviewFrameNoPicture::WindowGone | PreviewFrameNoPicture::Unsupported => {
                        Duration::from_millis(NO_TAB_RETRY_MS)
                    }
                    _ => Duration::from_millis(u64::from(entry.watch.ask.frame_interval_ms)),
                };
                entry.next_due_at = Some(at + retry_delay);
                // Always emit Private wipes; deduplicate repeated non-Private unavailable notices.
                let should_send = reason == PreviewFrameNoPicture::Private
                    || entry.last_unavailable != Some(reason);
                entry.last_unavailable = Some(reason);
                if reason != PreviewFrameNoPicture::CaptureFailed {
                    entry.transient_failure_since = None;
                }
                entry.cast_shown = None;
                if should_send {
                    entry.queue.push_unavailable(reason, gate_gen);
                }
            }
        }
    }
}

pub(super) struct CapturePlan {
    empty: bool,
    due: Vec<GroupedTarget>,
    next_wake: Option<Instant>,
}

/// What one capture serves: a thread, its tab, the width its viewers negotiated when it is HD or they follow a cast,
/// whether they follow a cast, and whether they are local-owner viewers.
pub(super) type CaptureKey = (String, Option<String>, Option<u32>, bool, bool);

impl ViewerEntry {
    pub(super) fn key(&self, now: Instant, has_attached: bool) -> CaptureKey {
        let ask = &self.watch.ask;
        let cast = (ask.cast_interval_ms.is_some() || (self.watch.local_owner && has_attached))
            && self.cast_after.is_none_or(|at| at <= now);
        (
            self.watch.thread_id.as_str().to_owned(),
            self.watch.tab_id.clone(),
            own_width(ask.max_width, cast),
            cast,
            self.watch.local_owner,
        )
    }
}

/// A cast keeps the width it was opened with, so its viewers never share it with another width.
fn own_width(max_width: u32, cast: bool) -> Option<u32> {
    (cast || max_width > LEGACY_BROWSER_MAX_WIDTH).then_some(max_width)
}

pub(super) struct GroupedTarget {
    pub(super) thread_id: ThreadId,
    pub(super) tab_id: Option<String>,
    pub(super) max_width: u32,
    max_bytes: usize,
    /// None while no viewer in the group sent a frameCap.
    dpr: Option<PreviewFrameDpr>,
    cast: bool,
    pub(super) local_owner: bool,
    pub(super) wants_port_cast: bool,
    pub(super) viewer_ids: Vec<u64>,
}

impl GroupedTarget {
    pub(super) fn key(&self) -> CaptureKey {
        (
            self.thread_id.as_str().to_owned(),
            self.tab_id.clone(),
            own_width(self.max_width, self.cast),
            self.cast,
            self.local_owner,
        )
    }

    /// Grows the capture to what this viewer asked for as well.
    fn include(&mut self, ask: &BrowserViewerAsk) {
        self.max_width = self.max_width.max(ask.max_width);
        self.max_bytes = self.max_bytes.max(ask.max_bytes);
        self.wants_port_cast |= ask.cast_interval_ms.is_some();
        if let Some(dpr) = ask.dpr
            && self.dpr.is_none_or(|known| known.get() < dpr.get())
        {
            self.dpr = Some(dpr);
        }
    }

    fn frame_cap(&self) -> Option<PreviewFrameCap> {
        self.dpr.map(|dpr| PreviewFrameCap {
            max_width: Some(self.max_width),
            dpr: Some(dpr),
            max_bytes: u32::try_from(self.max_bytes).ok(),
            ..PreviewFrameCap::default()
        })
    }
}

/// Validates a `live_frame` JSON payload at the hub ceiling (`PREVIEW_FRAME_MAX_BYTES`) and
/// returns both the event and decoded JPEG byte length so individual viewers can enforce their
/// own `max_bytes` budgets without poisoning co-viewers on the same tab.
pub(super) fn validate_live_frame_value_with_len(
    val: &serde_json::Value,
    seq: u64,
    age_ms: u64,
    target_max_width: u32,
) -> Option<(PreviewFrameEvent, usize)> {
    let obj = val.as_object()?;
    if obj.get("mimeType")?.as_str()? != "image/jpeg" {
        return None;
    }
    let width = u32::try_from(obj.get("width")?.as_u64()?).ok()?;
    let height = u32::try_from(obj.get("height")?.as_u64()?).ok()?;
    let max_width = target_max_width.min(HD_BROWSER_MAX_WIDTH);
    if !(1..=max_width).contains(&width) || !(1..=MAX_BROWSER_FRAME_HEIGHT).contains(&height) {
        return None;
    }
    let data = obj.get("base64")?.as_str()?;
    // Reject oversized base64 strings BEFORE allocating and decoding the full payload.
    let max_b64_len = limits::PREVIEW_FRAME_MAX_BYTES.div_ceil(3) * 4;
    if data.len() > max_b64_len {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let decoded_len = decoded.len();
    if !(2..=limits::PREVIEW_FRAME_MAX_BYTES).contains(&decoded_len)
        || decoded[0] != 0xFF
        || decoded[1] != 0xD8
    {
        return None;
    }
    let captured_at = match obj.get("capturedAt") {
        Some(raw) => {
            let v = raw.as_u64()?;
            if v > limits::MAX_SAFE_WIRE_INTEGER {
                return None;
            }
            v
        }
        None => now_millis(),
    };
    let viewport_width = obj
        .get("viewportWidth")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&w| (1..=16_384).contains(&w));
    let viewport_height = obj
        .get("viewportHeight")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&h| (1..=16_384).contains(&h));
    Some((
        PreviewFrameEvent::Frame {
            seq,
            mime: PreviewFrameMime::ImageJpeg,
            width,
            height,
            viewport_width,
            viewport_height,
            data: data.to_owned(),
            captured_at: Some(captured_at),
            age_ms: Some(age_ms),
            cursor: None,
            cursor_state: None,
            window_id: None,
        },
        decoded_len,
    ))
}

pub(super) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
