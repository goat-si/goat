//! Live frame targets and the live frames hub.

use super::*;

impl CuaAppEngine {
    pub(super) fn record_live_target(&self, info: crate::cua::live_frames::LiveTargetInfo) {
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            let entries = map.entry(info.thread_id.clone()).or_default();
            entries.retain(|e| !(e.pid == info.pid && e.window_id == info.window_id));
            entries.insert(0, info);
            if entries.len() > 16 {
                entries.truncate(16);
            }
        }
        self.live_frames_signal.bump();
    }

    /// Ends the previews of a window that other conversations knew as another app.
    pub(super) fn drop_live_targets_of_other_apps(&self, pid: u32, window_id: u64, app_id: &str) {
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            for entries in map.values_mut() {
                entries.retain(|entry| {
                    entry.pid != pid
                        || entry.window_id != window_id
                        || entry.app_id.eq_ignore_ascii_case(app_id)
                });
            }
        }
        self.live_frames_signal.bump();
    }

    /// Promotes an already-bound window to the front of `live_targets` when an admitted observe
    /// or input call targets it, so switching between two windows of the same app updates the
    /// live preview card to follow the window currently being controlled.
    pub(super) fn promote_live_target(&self, thread: &ThreadId, pid: u32, window_id: u64) {
        let mut promoted = false;
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entries) = map.get_mut(thread)
                && let Some(idx) = entries
                    .iter()
                    .position(|e| e.pid == pid && e.window_id == window_id)
                && idx > 0
            {
                let mut entry = entries.remove(idx);
                entry.updated_at_ms = now_ms();
                entries.insert(0, entry);
                promoted = true;
            }
        }
        if promoted {
            self.live_frames_signal.bump();
        }
    }

    pub(super) fn update_live_target_title(
        &self,
        thread: &ThreadId,
        pid: u32,
        window_id: u64,
        title: &str,
    ) {
        let mut changed = false;
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entries) = map.get_mut(thread)
                && let Some(entry) = entries
                    .iter_mut()
                    .find(|e| e.pid == pid && e.window_id == window_id)
                && entry.window_title.as_deref() != Some(title)
            {
                entry.window_title = Some(title.to_owned());
                entry.updated_at_ms = now_ms();
                changed = true;
            }
        }
        if changed {
            self.live_frames_signal.bump();
        }
    }

    /// The title a read last saw on this thread's live target window, if any.
    pub(super) fn live_target_title(
        &self,
        thread: &ThreadId,
        pid: u32,
        window_id: u64,
    ) -> Option<String> {
        let map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
        map.get(thread)?
            .iter()
            .find(|e| e.pid == pid && e.window_id == window_id)?
            .window_title
            .clone()
    }

    /// Records the bound window as a live target again when an admitted read finds it missing
    /// (a privacy refusal removed it). Callers run this only after the read passed its privacy
    /// check, never for a refused one.
    pub(super) fn restore_live_target_if_missing(
        &self,
        thread: &ThreadId,
        bound: &BoundWindow,
        window_title: Option<&str>,
    ) {
        let Ok(pid) = u32::try_from(bound.pid) else {
            return;
        };
        if bound.window_id == 0 {
            return;
        }
        let present = self
            .live_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .is_some_and(|entries| {
                entries
                    .iter()
                    .any(|e| e.pid == pid && e.window_id == bound.window_id)
            });
        if present {
            return;
        }
        self.record_live_target(crate::cua::live_frames::LiveTargetInfo {
            thread_id: thread.clone(),
            pid,
            window_id: bound.window_id,
            app_id: bound.app_id.clone(),
            bundle_id: bound.bundle_id.clone(),
            app_name: None,
            window_title: window_title.map(str::to_owned),
            updated_at_ms: now_ms(),
        });
    }

    pub(super) fn remove_live_target(&self, thread: &ThreadId, pid: u32, window_id: u64) {
        let mut changed = false;
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entries) = map.get_mut(thread) {
                let before = entries.len();
                entries.retain(|e| !(e.pid == pid && e.window_id == window_id));
                changed = entries.len() != before;
                if entries.is_empty() {
                    map.remove(thread);
                }
            }
        }
        self.live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(thread.clone(), pid, window_id));
        if changed {
            self.live_control_state.revoke_thread(thread);
            self.live_frames_signal.bump();
        }
    }

    pub(super) fn record_live_approved(&self, thread: &ThreadId, app: &str) {
        let key = app_key(app);
        {
            let mut denied = self.live_denied.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(set) = denied.get_mut(thread) {
                set.remove(&key);
            }
        }
        let inserted = self
            .live_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(thread.clone())
            .or_default()
            .insert(key);
        if inserted {
            self.live_frames_signal.bump();
        }
    }

    pub(super) fn record_live_denied(&self, thread: &ThreadId, app: &str) {
        let key = app_key(app);
        {
            let mut approved = self.live_approved.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(set) = approved.get_mut(thread) {
                set.remove(&key);
            }
        }
        let inserted = self
            .live_denied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(thread.clone())
            .or_default()
            .insert(key);
        self.live_control_state.revoke_app(Some(thread), app);
        if inserted {
            self.live_frames_signal.bump();
        }
    }

    pub(super) fn clear_live_targets(&self, thread: &ThreadId) {
        let removed_target = self
            .live_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread)
            .is_some();
        let removed_approved = self
            .live_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread)
            .is_some();
        let removed_denied = self
            .live_denied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread)
            .is_some();
        let removed_full_access = self
            .live_full_access_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread)
            .is_some();
        self.live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(tid, _, _), _| tid != thread);
        self.live_control_state.revoke_thread(thread);
        self.self_ui_leases.revoke_thread(thread);
        if removed_target || removed_approved || removed_denied || removed_full_access {
            self.live_frames_signal.bump();
        }
    }

    pub(super) fn resolve_live_target(
        &self,
        watch: &crate::cua::live_frames::PreviewFrameWatch,
    ) -> Option<crate::cua::live_frames::LiveTargetInfo> {
        let map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
        let entries = map.get(&watch.thread_id)?;
        if let Some(bundle_id) = watch.bundle_id.as_deref() {
            let want = app_key(bundle_id);
            return entries
                .iter()
                .find(|entry| app_key(entry.bundle_id.as_deref().unwrap_or(&entry.app_id)) == want)
                .cloned();
        }
        if let Some(label) = watch.target.as_deref() {
            let want = app_key(label);
            return entries
                .iter()
                .find(|entry| {
                    entry
                        .app_name
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(label))
                        || app_key(&entry.app_id) == want
                        || entry
                            .bundle_id
                            .as_deref()
                            .is_some_and(|b| app_key(b) == want)
                })
                .cloned();
        }
        entries.first().cloned()
    }

    /// Builds a host-owned [crate::cua::live_frames::LiveFramesHub] wired to this engine's live
    /// bindings, approval/privacy/stop gates, paired-person takeover/input controller, and the
    /// platform capture path (`HelperFrameSource` on macOS, `DriverFrameSource` on Windows/Linux).
    pub fn build_live_frames_hub(self: &Arc<Self>) -> Arc<crate::cua::live_frames::LiveFramesHub> {
        let engine_for_provider = self.clone();
        let engine_for_source = self.clone();
        let engine_for_control = self.clone();
        let provider: Arc<dyn crate::cua::live_frames::LiveControlProvider> =
            Arc::new(EngineLiveControlProvider(engine_for_provider));
        #[cfg(target_os = "macos")]
        let source: Arc<dyn crate::cua::live_frames::FrameCaptureSource> =
            Arc::new(crate::cua::live_frames::HelperFrameSource::new(move || {
                let engine = engine_for_source.clone();
                async move {
                    engine
                        .resolve_launch(crate::cua::driver::is_helper_busy())
                        .await
                        .and_then(|launch| launch.helper)
                }
            }));
        #[cfg(not(target_os = "macos"))]
        let source: Arc<dyn crate::cua::live_frames::FrameCaptureSource> = {
            let engine_for_apps = self.clone();
            let engine_for_bounds = self.clone();
            Arc::new(crate::cua::live_frames::DriverFrameSource::new(
                move || {
                    let engine = engine_for_source.clone();
                    async move {
                        engine
                            .resolve_launch(crate::cua::driver::is_helper_busy())
                            .await
                    }
                },
                move |pid, window_id| {
                    let map = engine_for_apps
                        .live_targets
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let mut apps = Vec::new();
                    for entries in map.values() {
                        for entry in entries {
                            if entry.pid == pid && (window_id == 0 || entry.window_id == window_id)
                            {
                                let id = entry
                                    .bundle_id
                                    .as_deref()
                                    .unwrap_or(entry.app_id.as_str())
                                    .trim();
                                if !id.is_empty() {
                                    apps.push(id.to_owned());
                                }
                            }
                        }
                    }
                    apps
                },
                move |pid, window_id, bounds| {
                    let engine = &engine_for_bounds;
                    let targets = engine
                        .live_targets
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let mut live = engine
                        .live_target_bounds
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    for (thread, entries) in targets.iter() {
                        if entries
                            .iter()
                            .any(|e| (e.pid, e.window_id) == (pid, window_id))
                        {
                            live.insert((thread.clone(), pid, window_id), bounds);
                        }
                    }
                },
            ))
        };
        let control = Arc::new(crate::cua::live_control::DesktopLiveControl::new(
            self.live_control_state.clone(),
            Arc::new(EngineDesktopLiveControlProvider(engine_for_control)),
        ));
        let hub =
            crate::cua::live_frames::LiveFramesHub::with_control(provider, source, Some(control));
        // Host shutdown stops this hub's capture process with the engine ([CuaAppEngine::shutdown]).
        *self
            .live_frames_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&hub);
        hub
    }
}
