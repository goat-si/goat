use super::*;

/// An unchanged picture still goes out this often, so a viewer's "not updating" badge
/// (`PREVIEW_FRAME_STALE_MS` after the shown frame's capture) never shows for a still window.
pub(super) const IDENTICAL_FRAME_REFRESH_MS: u64 = (limits::PREVIEW_FRAME_STALE_MS / 3) as u64;

/// The last picture fanned out for one target key, and to whom.
pub(super) struct DeliveredFrame {
    frames_id: u64,
    generation: u64,
    at_mono_ms: u64,
    /// Viewer ids that received it (sorted).
    viewers: Vec<u64>,
    /// The frame without its per-delivery fields (`seq`, `capturedAt`, `ageMs`).
    picture: PreviewFrameEvent,
}

/// `event` without the fields that change on every delivery of the same picture.
fn picture_of(event: &PreviewFrameEvent) -> PreviewFrameEvent {
    let mut picture = event.clone();
    if let PreviewFrameEvent::Frame {
        seq,
        captured_at,
        age_ms,
        ..
    } = &mut picture
    {
        *seq = 0;
        *captured_at = None;
        *age_ms = None;
    }
    picture
}

impl HubState {
    /// `true` when every viewer of `key` already holds this exact picture (same pixels, size,
    /// viewport and cursor) from the same capture plan and gate generation, delivered less than
    /// [`IDENTICAL_FRAME_REFRESH_MS`] ago, and none of them was told "no picture" since: fanning it
    /// out again would only re-send bytes the viewers already show.
    fn repeats_delivered_frame(
        &self,
        key: &str,
        event: &PreviewFrameEvent,
        frames_id: u64,
        generation: u64,
        mono_now: u64,
    ) -> bool {
        let Some(last) = self.last_delivered.get(key) else {
            return false;
        };
        if last.frames_id != frames_id
            || last.generation != generation
            || mono_now.saturating_sub(last.at_mono_ms) >= IDENTICAL_FRAME_REFRESH_MS
        {
            return false;
        }
        let all_hold_it = self
            .viewers
            .iter()
            .filter(|(_, entry)| entry.watch.key() == key)
            .all(|(id, entry)| {
                last.viewers.binary_search(id).is_ok()
                    && entry.last_unavailable.is_none()
                    && !entry.private_sticky
            });
        all_hold_it && last.picture == picture_of(event)
    }
}

impl LiveFramesHub {
    pub(super) async fn reconcile(&self) {
        let _guard = self.reconcile_lock.lock().await;
        let gen_at_start = self.state_signal.generation();

        let watches_by_key: BTreeMap<String, (PreviewFrameWatch, Vec<ViewerAsk>)> = {
            let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let mut map: BTreeMap<String, (PreviewFrameWatch, Vec<ViewerAsk>)> = BTreeMap::new();
            for entry in st.viewers.values() {
                let key = entry.watch.key();
                map.entry(key)
                    .or_insert_with(|| (entry.watch.clone(), Vec::new()))
                    .1
                    .push(entry.watch.ask);
            }
            map
        };

        let mut gates = BTreeMap::new();
        let mut asks = BTreeMap::new();
        let mut closed_threads: Vec<ThreadId> = Vec::new();
        for (key, (watch, viewer_asks)) in &watches_by_key {
            let gate = self.gate_for(watch).await;
            if matches!(gate, FrameGate::Closed(_)) && !closed_threads.contains(&watch.thread_id) {
                closed_threads.push(watch.thread_id.clone());
            }
            gates.insert(key.clone(), gate);
            asks.insert(key.clone(), viewer_asks.clone());
        }

        let desired_targets = plan_frames(&gates, &asks);
        let current_gen = self.state_signal.generation();

        let pending_cmd = {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let was_retry = st.needs_retry;
            let changed = was_retry || st.active_targets != desired_targets;
            let update_id = if changed {
                if was_retry {
                    st.next_frame_at.clear();
                } else {
                    let prev_intervals: HashMap<String, u32> = st
                        .active_targets
                        .iter()
                        .map(|t| (t.key.clone(), t.interval_ms))
                        .collect();
                    st.next_frame_at.retain(|key, _| {
                        desired_targets.iter().any(|t| {
                            t.key == *key
                                && prev_intervals
                                    .get(key)
                                    .is_some_and(|&prev| t.interval_ms >= prev)
                        })
                    });
                }
                st.active_frames_id = st.active_frames_id.saturating_add(1);
                st.active_targets = desired_targets.clone();
                st.last_helper_unavailable
                    .retain(|key, _| desired_targets.iter().any(|t| t.key == *key));
                st.last_delivered
                    .retain(|key, _| desired_targets.iter().any(|t| t.key == *key));
                st.needs_retry = false;
                Some(st.active_frames_id)
            } else {
                None
            };

            // Publish closed-gate refusals and late-joiner cached refusals IMMEDIATELY, before
            // dispatching any helper I/O, so stop/pause/private/revoke never wait on the helper.
            let needs_retry = st.needs_retry;
            let cached_unavailable = st.last_helper_unavailable.clone();
            for entry in st.viewers.values_mut() {
                let key = entry.watch.key();
                if let Some(FrameGate::Closed(reason)) = gates.get(&key) {
                    entry.send_gate_closed(*reason, current_gen);
                } else if update_id.is_some()
                    && matches!(gates.get(&key), Some(FrameGate::Open { .. }))
                    && !needs_retry
                {
                    if !entry.private_sticky {
                        entry.last_unavailable = None;
                    }
                } else if update_id.is_none()
                    && matches!(gates.get(&key), Some(FrameGate::Open { .. }))
                    && !needs_retry
                    && entry.last_unavailable.is_none()
                    && let Some(&cached) = cached_unavailable.get(&key)
                {
                    entry.send_unavailable(cached, current_gen);
                }
            }

            update_id.map(|frames_id| {
                if desired_targets.is_empty() {
                    SourceCommand::Stop { frames_id }
                } else {
                    SourceCommand::Apply {
                        frames_id,
                        targets: desired_targets,
                    }
                }
            })
        };

        // Privacy Rule 4: any closed gate in `reconcile` must synchronously revoke active desktop
        // takeover leases even before any helper frame arrives (outside `self.state.lock()`).
        if let Some(ctrl) = &self.control {
            for tid in &closed_threads {
                ctrl.state().revoke_thread(tid);
            }
        }
        if let Some(cmd) = pending_cmd {
            self.source.cancel_pending();
            {
                let mut pending = self
                    .pending_source_cmd
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                *pending = Some(cmd);
                self.source_idle.send_replace(false);
            }
            self.source_wake.notify_one();
        }
        if self.state_signal.generation() != gen_at_start {
            self.wake.notify_one();
        }
    }

    pub(super) async fn deliver(&self, msg: HelperFrameMessage) {
        let _guard = self.reconcile_lock.lock().await;
        let (msg_frames_id, key) = match &msg {
            HelperFrameMessage::SourceExited { frames_id } => {
                let current_gen = self.state_signal.generation();
                let exited_threads = {
                    let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if st.active_frames_id != *frames_id || st.active_targets.is_empty() {
                        return;
                    }
                    st.active_frames_id = st.active_frames_id.saturating_add(1);
                    st.next_frame_at.clear();
                    st.needs_retry = true;
                    let active_keys: Vec<String> =
                        st.active_targets.iter().map(|t| t.key.clone()).collect();
                    let mut threads: Vec<ThreadId> = Vec::new();
                    for entry in st.viewers.values_mut() {
                        let key = entry.watch.key();
                        if active_keys.contains(&key) {
                            entry.send_unavailable(
                                PreviewFrameNoPicture::CaptureFailed,
                                current_gen,
                            );
                            if !threads.contains(&entry.watch.thread_id) {
                                threads.push(entry.watch.thread_id.clone());
                            }
                        }
                    }
                    threads
                };
                if let Some(ctrl) = &self.control {
                    for tid in &exited_threads {
                        ctrl.state().revoke_thread(tid);
                    }
                }
                return;
            }
            HelperFrameMessage::Frame { frames_id, key, .. }
            | HelperFrameMessage::PrivateAndRevoke { frames_id, key }
            | HelperFrameMessage::Unavailable { frames_id, key, .. } => (*frames_id, key.clone()),
        };
        let (sample_watch, active_frames_id, active_targets) = {
            let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if st.active_frames_id != msg_frames_id {
                return;
            }
            let Some(sample) = st.viewers.values().find(|v| v.watch.key() == key) else {
                return;
            };
            (
                sample.watch.clone(),
                st.active_frames_id,
                st.active_targets.clone(),
            )
        };

        // Re-evaluate live gate at arrival time under the synchronous state-generation fence.
        let gen_before = self.state_signal.generation();
        let gate = self.gate_for(&sample_watch).await;
        if self.state_signal.generation() != gen_before {
            self.wake.notify_one();
            return;
        }
        let now_ms = wall_ms();
        let Some(mut event) =
            admit_frame(&msg, active_frames_id, &active_targets, Some(&gate), now_ms)
        else {
            match gate {
                FrameGate::Closed(reason) => {
                    let current_gen = self.state_signal.generation();
                    let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    for entry in st.viewers.values_mut() {
                        if entry.watch.key() == key {
                            entry.send_gate_closed(reason, current_gen);
                        }
                    }
                    drop(st);
                    if let Some(ctrl) = &self.control {
                        ctrl.state().revoke_thread(&sample_watch.thread_id);
                    }
                    self.wake.notify_one();
                }
                FrameGate::Open { .. } => {
                    self.wake.notify_one();
                }
            }
            return;
        };

        let (viewport_size, cursor_candidate) = if matches!(event, PreviewFrameEvent::Frame { .. })
        {
            (
                self.provider.target_viewport_size(&sample_watch),
                self.provider.target_cursor(&sample_watch),
            )
        } else {
            (None, None)
        };
        if let Some(candidate) = cursor_candidate {
            pair_frame_cursor(
                &mut event,
                candidate.window_id,
                candidate.cursor_at_ms,
                candidate.legacy_cursor,
                candidate.snapshot,
            );
        }

        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Final synchronous fence right before fan-out: if control state or active_frames_id
        // changed since gate_for, drop any pixels immediately and wake reconcile.
        if st.active_frames_id != active_frames_id || self.state_signal.generation() != gen_before {
            drop(st);
            self.wake.notify_one();
            return;
        }
        let mono_now = st.mono_ms();
        if let PreviewFrameEvent::Frame {
            ref mut viewport_width,
            ref mut viewport_height,
            ..
        } = event
        {
            let interval_ms = st
                .active_targets
                .iter()
                .find(|t| t.key == key)
                .map_or(u64::from(limits::PREVIEW_FRAME_MIN_INTERVAL_MS), |t| {
                    u64::from(t.interval_ms)
                });
            let next_at = st.next_frame_at.get(&key).copied();
            let Some(updated_next) = pace(mono_now, next_at, interval_ms) else {
                return;
            };
            st.next_frame_at.insert(key.clone(), updated_next);
            if let Some((vw, vh)) = viewport_size {
                *viewport_width = Some(vw);
                *viewport_height = Some(vh);
            }
        }
        // The picture every viewer of this target already shows: no new seq, nothing re-sent.
        if matches!(event, PreviewFrameEvent::Frame { .. })
            && st.repeats_delivered_frame(&key, &event, active_frames_id, gen_before, mono_now)
        {
            return;
        }
        if let PreviewFrameEvent::Frame { ref mut seq, .. } = event {
            let next_seq = st
                .frame_seq
                .get(&key)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            st.frame_seq.insert(key.clone(), next_seq);
            *seq = next_seq;
        }

        let mut revoke_for_unavail = matches!(msg, HelperFrameMessage::PrivateAndRevoke { .. });
        let event_gen = match &event {
            PreviewFrameEvent::Frame { .. } => {
                st.last_helper_unavailable.remove(&key);
                gen_before
            }
            PreviewFrameEvent::Unavailable { reason } => {
                st.last_helper_unavailable.insert(key.clone(), *reason);
                if *reason == PreviewFrameNoPicture::Private {
                    // The owner gate is still open. Wipe queued and in-flight pixels
                    // without ending control on a private title or secure field.
                    self.state_signal.bump()
                } else {
                    revoke_for_unavail = true;
                    gen_before
                }
            }
        };
        for entry in st.viewers.values_mut() {
            if entry.watch.key() != key {
                continue;
            }
            match &event {
                PreviewFrameEvent::Frame { .. } => {
                    entry.send_frame(event.clone(), event_gen);
                }
                PreviewFrameEvent::Unavailable { reason } => {
                    entry.send_unavailable(*reason, event_gen);
                }
            }
        }
        if matches!(event, PreviewFrameEvent::Frame { .. }) {
            let mut viewers: Vec<u64> = st
                .viewers
                .iter()
                .filter(|(_, entry)| entry.watch.key() == key)
                .map(|(id, _)| *id)
                .collect();
            viewers.sort_unstable();
            let delivered = DeliveredFrame {
                frames_id: active_frames_id,
                generation: event_gen,
                at_mono_ms: mono_now,
                viewers,
                picture: picture_of(&event),
            };
            st.last_delivered.insert(key.clone(), delivered);
        } else {
            st.last_delivered.remove(&key);
        }
        drop(st);
        if revoke_for_unavail && let Some(ctrl) = &self.control {
            ctrl.state().revoke_thread(&sample_watch.thread_id);
        }
        // The capture path looked for exactly this window and it no longer exists: the thread's next open window takes
        // over on the reconcile this wakes. Window 0 names no window, so nothing was confirmed about it.
        if matches!(
            event,
            PreviewFrameEvent::Unavailable {
                reason: PreviewFrameNoPicture::WindowGone
            }
        ) && let Some(target) = active_targets.iter().find(|t| t.key == key)
            && target.window_id != 0
        {
            self.provider
                .window_closed(&sample_watch.thread_id, target.pid, target.window_id);
        }
    }

    pub async fn take_control(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        let Some(ctrl) = &self.control else {
            return Err(LiveViewControlError::new(
                "not_available",
                "Desktop computer-use interactive takeover is not available on this host.",
            ));
        };
        ctrl.take_control(conn_id, alive, thread_id, on_revoked)
            .await
    }
}
