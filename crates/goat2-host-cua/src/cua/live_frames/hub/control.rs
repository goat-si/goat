use super::*;

impl LiveFramesHub {
    /// Reconcile a viewer-free hub and wait for its existing capture worker to settle.
    pub(crate) async fn wait_capture_idle(&self) {
        #[cfg(test)]
        self.capture_idle_waiting.notify_one();
        self.reconcile().await;
        let mut idle = self.source_idle.subscribe();
        while !*idle.borrow_and_update() {
            if idle.changed().await.is_err() {
                break;
            }
        }
    }

    /// Only the unix idle-reclaim tests wait for the capture-idle handshake.
    #[cfg(all(test, unix))]
    pub(crate) async fn capture_idle_wait_started(&self) {
        self.capture_idle_waiting.notified().await;
    }

    pub(crate) async fn abandon_capture_wait(self: &Arc<Self>) {
        self.source.cancel_pending();
        let old = self
            .source_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(old) = old {
            old.abort();
            let _ = old.await;
        }
        if self.shutdown.load(Ordering::Acquire) {
            return;
        }
        let mut task = self
            .source_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.shutdown.load(Ordering::Acquire) {
            return;
        }
        let pending = self
            .pending_source_cmd
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if pending.is_none() {
            self.source_idle.send_replace(true);
        }
        drop(pending);
        let runner = Arc::downgrade(self);
        let wake = self.source_wake.clone();
        let shutdown = self.shutdown.clone();
        *task = Some(tokio::spawn(async move {
            Self::source_loop(runner, wake, shutdown).await;
        }));
        self.source_wake.notify_one();
    }

    /// [Self::take_control] for the person at this host: see
    /// [crate::cua::live_control::DesktopLiveControl::take_control_local].
    pub async fn take_control_local(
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
        ctrl.take_control_local(conn_id, alive, thread_id, on_revoked)
            .await
    }

    pub async fn release_control(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        let Some(ctrl) = &self.control else {
            return Ok(LiveViewControlState {
                thread_id: thread_id.clone(),
                surface: PreviewFrameSurface::Desktop,
                tab_id: None,
                controller: LiveViewController::None,
                can_operate: false,
                generation: 0,
                viewport_width: None,
                viewport_height: None,
            });
        };
        ctrl.release_control(conn_id, thread_id).await
    }

    pub fn release_thread_for_connection(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> LiveViewControlState {
        match &self.control {
            Some(ctrl) => ctrl.release_thread_for_connection(conn_id, thread_id),
            None => LiveViewControlState {
                thread_id: thread_id.clone(),
                surface: PreviewFrameSurface::Desktop,
                tab_id: None,
                controller: LiveViewController::None,
                can_operate: false,
                generation: 0,
                viewport_width: None,
                viewport_height: None,
            },
        }
    }

    /// See [crate::cua::live_control::DesktopLiveControlState::end_front].
    pub fn end_front(&self, conn_id: u64, thread_id: &ThreadId) {
        if let Some(ctrl) = &self.control {
            ctrl.state().end_front(conn_id, thread_id);
        }
    }

    pub fn release_all_for_connection(&self, conn_id: u64) {
        if let Some(ctrl) = &self.control {
            ctrl.release_all_for_connection(conn_id);
        }
    }

    pub async fn send_input(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        event: LiveViewInputEvent,
    ) -> Result<LiveViewInputAck, LiveViewControlError> {
        let Some(ctrl) = &self.control else {
            return Err(LiveViewControlError::new(
                "not_available",
                "Desktop computer-use interactive input is not available on this host.",
            ));
        };
        ctrl.send_input(conn_id, thread_id, event).await
    }
}

impl LiveFramesHub {
    /// Ends the hub's tasks and closes every viewer (shared by [Self::shutdown] and drop).
    pub(super) fn stop_tasks(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.source.cancel_pending();
        self.wake.notify_one();
        self.source_wake.notify_one();
        if let Some(handle) = self
            .state_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        if let Some(handle) = self
            .source_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        if let Some(handle) = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        if let Ok(mut st) = self.state.lock() {
            for entry in st.viewers.values() {
                entry.queue.close();
            }
            st.viewers.clear();
        }
    }

    /// Host shutdown: ends the hub's tasks and viewers, then stops the capture source (the
    /// helper or driver process that streams frames) within [HUB_SOURCE_STOP_BUDGET]. The host
    /// keeps the hub alive until it exits, so drop alone would never stop that process.
    pub async fn shutdown(&self) {
        self.stop_tasks();
        if tokio::time::timeout(HUB_SOURCE_STOP_BUDGET, self.source.stop())
            .await
            .is_err()
        {
            tracing::warn!("live frames source did not stop within its shutdown budget");
        }
    }
}
