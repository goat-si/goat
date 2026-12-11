use super::*;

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
        let mut desired_private_mode = false;
        let mut closed_threads: Vec<ThreadId> = Vec::new();
        for (key, (watch, viewer_asks)) in &watches_by_key {
            let (gate, private_mode) = self.gate_for(watch).await;
            desired_private_mode |= private_mode;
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
            let changed = was_retry
                || st.active_targets != desired_targets
                || (!desired_targets.is_empty() && st.active_private_mode != desired_private_mode);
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
                st.active_private_mode = desired_private_mode;
                st.last_helper_unavailable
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
                    entry.send_unavailable(*reason, current_gen);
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
                        private_mode: desired_private_mode,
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
        let (gate, _) = self.gate_for(&sample_watch).await;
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
                            entry.send_unavailable(reason, current_gen);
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
        if let PreviewFrameEvent::Frame {
            ref mut seq,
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
            let mono_now = st.mono_ms();
            let next_at = st.next_frame_at.get(&key).copied();
            let Some(updated_next) = pace(mono_now, next_at, interval_ms) else {
                return;
            };
            st.next_frame_at.insert(key.clone(), updated_next);
            let next_seq = st
                .frame_seq
                .get(&key)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            st.frame_seq.insert(key.clone(), next_seq);
            *seq = next_seq;
            if let Some((vw, vh)) = viewport_size {
                *viewport_width = Some(vw);
                *viewport_height = Some(vh);
            }
        }

        let mut revoke_for_unavail = false;
        let event_gen = match &event {
            PreviewFrameEvent::Frame { .. } => {
                st.last_helper_unavailable.remove(&key);
                gen_before
            }
            PreviewFrameEvent::Unavailable { reason } => {
                st.last_helper_unavailable.insert(key.clone(), *reason);
                revoke_for_unavail = true;
                if *reason == PreviewFrameNoPicture::Private {
                    // Helper-detected privacy (live private browsing title or focused secure field)
                    // synchronously advances the shared fence so any queued or stalled in-flight
                    // JPEG socket write cancels immediately before finishing.
                    self.state_signal.bump()
                } else {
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
        drop(st);
        if revoke_for_unavail && let Some(ctrl) = &self.control {
            ctrl.state().revoke_thread(&sample_watch.thread_id);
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
