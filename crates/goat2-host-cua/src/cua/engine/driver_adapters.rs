//! Driver trait adapters bridging CuaAppEngine and CuaDriver to cua::desktop traits.

use super::*;

/// The driver as the observe path reads it.
pub(super) struct ObserveVia<'a> {
    pub(super) engine: &'a CuaAppEngine,
    pub(super) driver: &'a CuaDriver,
    pub(super) session: String,
    pub(super) timed_out: std::sync::atomic::AtomicBool,
    pub(super) settled: std::sync::atomic::AtomicU64,
    pub(super) session_revived: std::sync::atomic::AtomicBool,
    pub(super) session_dead_unrevived: std::sync::atomic::AtomicBool,
}

impl<'a> ObserveVia<'a> {
    pub(super) fn new(engine: &'a CuaAppEngine, driver: &'a CuaDriver, session: String) -> Self {
        Self {
            engine,
            driver,
            session,
            timed_out: std::sync::atomic::AtomicBool::new(false),
            settled: std::sync::atomic::AtomicU64::new(0),
            session_revived: std::sync::atomic::AtomicBool::new(false),
            session_dead_unrevived: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub(super) fn note_reply(&self, envelope: &Value) -> bool {
        match driver_envelope_wedge_kind(envelope) {
            DriverWedgeKind::Immediate => {
                self.timed_out
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            DriverWedgeKind::LockContended => {}
            DriverWedgeKind::None => {
                if envelope.get("status").and_then(Value::as_str) == Some("settled") {
                    self.settled
                        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                }
            }
        }
        self.engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, envelope)
    }

    pub(super) fn snapshot(&self) -> (bool, u64, bool, bool) {
        (
            self.timed_out.load(std::sync::atomic::Ordering::Acquire),
            self.settled.load(std::sync::atomic::Ordering::Acquire),
            self.session_revived
                .load(std::sync::atomic::Ordering::Acquire),
            self.session_dead_unrevived
                .load(std::sync::atomic::Ordering::Acquire),
        )
    }

    pub(super) fn apply_stats(inner: &mut Inner, timed_out: bool, settled: u64) {
        if timed_out {
            inner.timeout_suspect = true;
        }
        if settled > 0 {
            inner.answered_calls_in_generation =
                inner.answered_calls_in_generation.saturating_add(settled);
            inner.zero_rt_consecutive_crashes = 0;
        }
    }
}

#[async_trait]
impl ObserveDriver for ObserveVia<'_> {
    async fn read(
        &self,
        _bound: &mut BoundWindow,
        args: Value,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        let mut forwarded = with_cursor_session_for(args, &self.session);
        if forwarded.get("include_ocr").is_some()
            && self
                .driver
                .tool_param_support("get_window_state", "include_ocr")
                .await
                != crate::cua::driver::ToolParamSupport::Supported
            && let Some(obj) = forwarded.as_object_mut()
        {
            obj.remove("include_ocr");
        }
        let deadline = instant_of(deadline_ms);
        let mut reply = self
            .driver
            .call_envelope("get_window_state", forwarded.clone(), deadline)
            .await;
        if self.note_reply(&reply.envelope) {
            return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
        }
        if !is_driver_connection_lost(&reply.envelope) && is_session_dead_envelope(&reply.envelope)
        {
            if self
                .engine
                .revive_session_on_driver(self.driver, &self.session, deadline)
                .await
            {
                self.session_revived
                    .store(true, std::sync::atomic::Ordering::Release);
                reply = self
                    .driver
                    .call_envelope("get_window_state", forwarded, deadline)
                    .await;
                if self.note_reply(&reply.envelope) {
                    return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
                }
            } else {
                self.session_dead_unrevived
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
        Ok(reply)
    }
    async fn list_windows(
        &self,
        pid: u64,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        let deadline = instant_of(deadline_ms);
        let mut reply = self
            .driver
            .call_envelope("list_windows", json!({"pid": pid}), deadline)
            .await;
        if self.note_reply(&reply.envelope) {
            return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
        }
        if !is_driver_connection_lost(&reply.envelope) && is_session_dead_envelope(&reply.envelope)
        {
            if self
                .engine
                .revive_session_on_driver(self.driver, &self.session, deadline)
                .await
            {
                self.session_revived
                    .store(true, std::sync::atomic::Ordering::Release);
                reply = self
                    .driver
                    .call_envelope("list_windows", json!({"pid": pid}), deadline)
                    .await;
                if self.note_reply(&reply.envelope) {
                    return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
                }
            } else {
                self.session_dead_unrevived
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
        Ok(reply)
    }
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
    async fn reports_ax_revision(&self) -> bool {
        self.driver.reports_ax_revision().await
    }
    /// #5973. On Windows a driver window_id is the window's handle: once it names no window,
    /// the window is closed whatever the driver's refusal says.
    fn window_gone(&self, window_id: u64) -> Option<bool> {
        #[cfg(windows)]
        {
            Some(crate::cua::uipi::window_owner_pid(window_id).is_none())
        }
        #[cfg(not(windows))]
        {
            let _ = window_id;
            None
        }
    }
}

/// The driver as the launch path reads it.
pub(super) struct LaunchVia<'a> {
    pub(super) engine: &'a CuaAppEngine,
    pub(super) driver: &'a CuaDriver,
    pub(super) generation: u64,
    pub(super) session: String,
    pub(super) deadline: tokio::time::Instant,
    pub(super) timed_out: std::sync::atomic::AtomicBool,
    pub(super) session_revived: std::sync::atomic::AtomicBool,
    pub(super) session_dead_unrevived: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl crate::cua::desktop::launch::LaunchDriver for LaunchVia<'_> {
    async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>> {
        // GOAT 2 has one control per host driver; its generation names it.
        Ok(Some(format!("driver:{}", self.generation)))
    }
    async fn request(
        &self,
        tool: &str,
        args: Value,
        _generation: Option<u64>,
    ) -> Result<(EnvelopeReply, u64), Box<ScreenRunError>> {
        let forwarded = if matches!(tool, "list_apps" | "list_windows" | "check_permissions") {
            args
        } else {
            with_cursor_session_for(args, &self.session)
        };
        let mut reply = self
            .driver
            .call_envelope(tool, forwarded.clone(), self.deadline)
            .await;
        if driver_envelope_wedge_kind(&reply.envelope) == DriverWedgeKind::Immediate {
            self.timed_out
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if self
            .engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
        {
            return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
        }
        if !is_driver_connection_lost(&reply.envelope)
            && is_session_dead_envelope(&reply.envelope)
            && !driver_outcome_safety(Some(tool), &reply.envelope, Some(&forwarded)).possible_commit
        {
            if self
                .engine
                .revive_session_on_driver(self.driver, &self.session, self.deadline)
                .await
            {
                self.session_revived
                    .store(true, std::sync::atomic::Ordering::Release);
                reply = self
                    .driver
                    .call_envelope(tool, forwarded.clone(), self.deadline)
                    .await;
                if driver_envelope_wedge_kind(&reply.envelope) == DriverWedgeKind::Immediate {
                    self.timed_out
                        .store(true, std::sync::atomic::Ordering::Release);
                }
                if self
                    .engine
                    .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
                {
                    return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
                }
            } else {
                self.session_dead_unrevived
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
        if let Some(error) = driver_error(&reply.envelope, Some(tool), Some(&forwarded)) {
            return Err(Box::new(error));
        }
        Ok((reply, self.generation))
    }
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}

/// The driver as `app.waitFor` reads it: acquires `engine.inner` only for each individual poll
/// tick, releases `inner` across every sleep interval, and fails fast if the host
/// pauses/stops/locks mid-wait or the transport is suspect. After a driver restart
/// (`connection_generation` changed) it rebinds like v1 `boundRequest`
/// (`DesktopTargetHost.ts:307-365`): a wait needs nothing of the old driver, so it goes on once the
/// new driver still lists the bound window, and fails when the window is gone.
pub(super) struct UnlockedWaitVia<'a> {
    pub(super) engine: &'a CuaAppEngine,
    pub(super) thread: &'a ThreadId,
    pub(super) target_pid: Option<u32>,
    pub(super) target_window_id: u64,
    /// The driver generation the wait is bound to; a rebind moves it to the new driver's.
    pub(super) generation: std::sync::atomic::AtomicU64,
    pub(super) deadline: tokio::time::Instant,
}

impl UnlockedWaitVia<'_> {
    /// v1 `boundRequest` rebind: asks the restarted driver for the bound process's windows and
    /// adopts its generation only when the bound window is still listed.
    async fn rebind_locked(&self, inner: &mut Inner) -> bool {
        let (Some(pid), Some(driver)) = (self.target_pid, inner.driver.as_ref()) else {
            return false;
        };
        if driver.is_connection_lost() || self.target_window_id == 0 {
            return false;
        }
        let args = json!({ "pid": pid });
        let reply = driver
            .call_envelope("list_windows", args.clone(), self.deadline)
            .await;
        CuaAppEngine::record_driver_call_outcome(inner, &reply.envelope);
        if driver_error(&reply.envelope, Some("list_windows"), Some(&args)).is_some() {
            return false;
        }
        let still_listed = crate::cua::desktop::driver_replies::driver_value(&reply.envelope)
            .and_then(|value| value.get("windows"))
            .and_then(Value::as_array)
            .is_some_and(|windows| {
                windows.iter().any(|window| {
                    window.get("window_id").and_then(Value::as_u64) == Some(self.target_window_id)
                        && window.get("pid").and_then(Value::as_u64) == Some(u64::from(pid))
                })
            });
        if still_listed {
            self.generation
                .store(inner.generation, std::sync::atomic::Ordering::Release);
        }
        still_listed
    }
}

#[async_trait]
impl crate::cua::desktop::wait::WaitDriver for UnlockedWaitVia<'_> {
    async fn request(&self, tool: &str, args: Value) -> Result<Value, Box<ScreenRunError>> {
        if self.engine.is_emergency_stopped() {
            return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
        }
        if self.engine.is_session_locked() {
            return Err(Box::new(fail("screen_locked", "The screen is locked.")));
        }
        if self.engine.pause().is_paused() {
            return Err(Box::new(fail(
                "screen_paused",
                "Paused, you used the screen.",
            )));
        }
        if self
            .engine
            .live_control_state
            .is_thread_or_pid_controlled(self.thread, self.target_pid)
        {
            return Err(Box::new(fail(
                "user_in_control",
                "The person is currently controlling this app from live view.",
            )));
        }
        let Ok(mut inner) = tokio::time::timeout_at(self.deadline, self.engine.inner.lock()).await
        else {
            return Err(Box::new(fail(
                "deadline",
                "waitFor timed out waiting for engine lock.",
            )));
        };
        if self
            .engine
            .live_control_state
            .is_thread_or_pid_controlled(self.thread, self.target_pid)
        {
            return Err(Box::new(fail(
                "user_in_control",
                "The person is currently controlling this app from live view.",
            )));
        }
        if inner.timeout_suspect {
            return Err(Box::new(fail(
                "unavailable",
                "The computer use driver connection recycled during waitFor; observe again.",
            )));
        }
        if inner.generation != self.generation.load(std::sync::atomic::Ordering::Acquire)
            && !self.rebind_locked(&mut inner).await
        {
            return Err(Box::new(fail(
                "unavailable",
                "The computer use driver restarted during waitFor and no longer lists this window; observe again.",
            )));
        }
        // The rebind awaited the driver: the person may have stopped, locked or paused meanwhile.
        if self.engine.is_emergency_stopped() {
            return Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use (Esc).",
            )));
        }
        if self.engine.is_session_locked() {
            return Err(Box::new(fail("screen_locked", "The screen is locked.")));
        }
        if self.engine.pause().is_paused() {
            return Err(Box::new(fail(
                "screen_paused",
                "Paused, you used the screen.",
            )));
        }
        let session = host_cursor_session_for_generation(
            self.generation.load(std::sync::atomic::Ordering::Acquire),
        );
        let forwarded = if tool == "list_windows" {
            args
        } else {
            with_cursor_session_for(args, &session)
        };
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Box::new(fail(
                "unavailable",
                "The computer use driver stopped during waitFor.",
            )));
        };
        if driver.is_connection_lost() {
            self.engine.handle_driver_drop_locked(&mut inner).await;
            return Err(Box::new(fail(
                "unavailable",
                "The computer use driver connection was lost during waitFor.",
            )));
        }
        let mut reply = driver
            .call_envelope(tool, forwarded.clone(), self.deadline)
            .await;
        let mut person_stopped = self
            .engine
            .dispatch_embedded_daemon_signals(&inner, &reply.envelope);
        CuaAppEngine::record_driver_call_outcome(&mut inner, &reply.envelope);
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.engine.handle_driver_drop_locked(&mut inner).await;
        } else if !person_stopped
            && self
                .engine
                .recover_dead_session_locked(
                    &mut inner,
                    &reply.envelope,
                    Some(self.thread),
                    self.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver
                .call_envelope(tool, forwarded.clone(), self.deadline)
                .await;
            person_stopped = self
                .engine
                .dispatch_embedded_daemon_signals(&inner, &reply.envelope);
            CuaAppEngine::record_driver_call_outcome(&mut inner, &reply.envelope);
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.engine.handle_driver_drop_locked(&mut inner).await;
            }
        }
        drop(inner);
        if person_stopped {
            return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
        }
        if let Some(error) = driver_error(&reply.envelope, Some(tool), Some(&forwarded)) {
            return Err(Box::new(error));
        }
        Ok(reply.envelope)
    }
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}

/// The driver as bounded window-settle observation reads it.
pub(super) struct SettleVia<'a> {
    pub(super) engine: &'a CuaAppEngine,
    pub(super) driver: &'a CuaDriver,
}

#[async_trait]
impl SettleProbe for SettleVia<'_> {
    async fn try_native_settle(
        &self,
        pid: u64,
        window_id: u64,
        quiet_ms: u64,
        timeout_ms: u64,
        deadline_ms: i64,
    ) -> Option<Result<Value, Box<ScreenRunError>>> {
        let caps = self.driver.probe_capabilities().await;
        let allowed = if cfg!(windows) {
            self.driver.allow_advertised_settle(&caps)
        } else {
            caps.native_wait_for_window_settle
                && self
                    .driver
                    .manifest_allows_tool(crate::cua::capabilities::WAIT_FOR_WINDOW_SETTLE_TOOL)
        };
        if !allowed {
            return None;
        }
        let (quiet_ms, timeout_ms) = if cfg!(windows) {
            crate::cua::desktop::settle::uia_settle_bounds(quiet_ms, timeout_ms)
        } else {
            (quiet_ms, timeout_ms)
        };
        let args = json!({
            "pid": pid,
            "window_id": window_id,
            "quiet_ms": quiet_ms,
            "timeout_ms": timeout_ms,
        });
        let reply = self
            .driver
            .call_envelope(
                crate::cua::capabilities::WAIT_FOR_WINDOW_SETTLE_TOOL,
                args.clone(),
                instant_of(deadline_ms),
            )
            .await;
        if self
            .engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
        {
            return Some(Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use.",
            ))));
        }
        if let Some(error) = driver_error(
            &reply.envelope,
            Some(crate::cua::capabilities::WAIT_FOR_WINDOW_SETTLE_TOOL),
            Some(&args),
        ) {
            // Waiting changes nothing, so a Windows driver that refuses its listeners is polled instead.
            if cfg!(windows) && !matches!(error.code, "stopped_by_person" | "screen_locked") {
                return None;
            }
            return Some(Err(Box::new(error)));
        }
        Some(Ok(driver_value(&reply.envelope)
            .cloned()
            .unwrap_or(Value::Null)))
    }

    async fn list_windows(&self, pid: u64, deadline_ms: i64) -> Result<Value, Box<ScreenRunError>> {
        let args = json!({"pid": pid});
        let reply = self
            .driver
            .call_envelope("list_windows", args.clone(), instant_of(deadline_ms))
            .await;
        if self
            .engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
        {
            return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
        }
        if let Some(error) = driver_error(&reply.envelope, Some("list_windows"), Some(&args)) {
            return Err(Box::new(error));
        }
        Ok(driver_value(&reply.envelope)
            .cloned()
            .unwrap_or(Value::Null))
    }

    fn now_ms(&self) -> i64 {
        now_ms()
    }

    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}
