//! A running [CuaDriver]'s session: overlay commands, turn ends, host cursor frames, liveness and shutdown.

use super::*;

impl CuaDriver {
    /// Creates a lock-free kill handle for immediately aborting calls and stopping this driver.
    pub fn kill_handle(&self) -> DriverKillHandle {
        #[cfg(target_os = "macos")]
        let is_process_group = self.child_lifecycle.is_some() || self._group.is_some();
        #[cfg(not(target_os = "macos"))]
        let is_process_group = self._group.is_some();
        let (cancel_token, daemon_liveness_stdin, daemon_endpoint) = match &self.backend {
            DriverBackend::McpStdio(client) => (Some(client.cancellation_token()), None, None),
            DriverBackend::EmbeddedDaemon(daemon) => (
                None,
                Some(daemon.liveness_stdin.clone()),
                Some(daemon.endpoint.clone()),
            ),
        };
        DriverKillHandle {
            cancel_token,
            pid: self.pid,
            is_process_group,
            #[cfg(target_os = "macos")]
            lifecycle: self.child_lifecycle.clone(),
            #[cfg(windows)]
            win_lifecycle: self.win_lifecycle.clone(),
            daemon_liveness_stdin,
            daemon_endpoint,
            abort_tx: self.abort_tx.clone(),
            overlay_tx: self.overlay_tx.clone(),
            shared_session_handle: self
                .shared_session
                .as_ref()
                .map(crate::cua::helper::SharedHelperSessionLease::control_handle),
        }
    }

    /// Sends a native overlay command JSON line (`{"seq": N, "command": <command>}\n`) to the
    /// helper over fd 3. Returns `true` when queued on an active overlay channel.
    pub fn send_overlay(&self, command: Value) -> bool {
        let Some(tx) = self.overlay_tx.as_ref() else {
            return false;
        };
        let seq = self
            .overlay_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let payload = serde_json::json!({
            "seq": seq,
            "command": command,
        });
        tx.send(format!("{payload}\n")).is_ok()
    }

    /// Synchronously enqueues an overlay command on fd 3 and registers its ack waiter so callers
    /// can hold an ordering lock while pushing onto the FIFO channel and await the ack outside it.
    pub fn enqueue_overlay_wait(&self, command: Value) -> PendingOverlayWait {
        let Some(tx) = self.overlay_tx.as_ref() else {
            // L3b fail-closed: a helper-backed driver whose fd 3 channel is gone reports
            // ChannelClosed (the overlay may still be on screen); only a driver without a helper
            // overlay at all reports NoChannel.
            let outcome = if self.helper.is_some() {
                OverlayHideOutcome::ChannelClosed
            } else {
                OverlayHideOutcome::NoChannel
            };
            return PendingOverlayWait {
                acks: self.overlay_acks.clone(),
                seq: 0,
                rx: None,
                immediate: Some(outcome),
            };
        };
        let seq = self
            .overlay_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        self.overlay_acks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(seq, ack_tx);
        let payload = serde_json::json!({
            "seq": seq,
            "command": command,
        });
        if tx.send(format!("{payload}\n")).is_err() {
            self.overlay_acks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&seq);
            return PendingOverlayWait {
                acks: self.overlay_acks.clone(),
                seq,
                rx: None,
                immediate: Some(OverlayHideOutcome::ChannelClosed),
            };
        }
        PendingOverlayWait {
            acks: self.overlay_acks.clone(),
            seq,
            rx: Some(ack_rx),
            immediate: None,
        }
    }

    /// Sends a native overlay command JSON line (`{"seq": N, "command": <command>}\n`) to the
    /// helper over fd 3 and waits up to `timeout` for the matching `{"ack": N, ...}` reply.
    pub async fn send_overlay_and_wait(
        &self,
        command: Value,
        timeout: Duration,
    ) -> OverlayHideOutcome {
        self.enqueue_overlay_wait(command).wait(timeout).await
    }

    /// True when the child process is still running (neither exited/zombie nor reaped).
    pub fn is_child_running(&self) -> bool {
        #[cfg(test)]
        if self.in_memory_test_driver {
            return true;
        }
        if let Some(shared) = self.shared_session.as_ref() {
            return shared.is_alive();
        }
        #[cfg(target_os = "macos")]
        if let Some(lifecycle) = self.child_lifecycle.as_ref() {
            return lifecycle.is_running();
        }
        #[cfg(windows)]
        if let Some(win_lifecycle) = self.win_lifecycle.as_ref() {
            // The driver process itself, as `is_running` on macOS; stop confirmation counts
            // the whole Job Object through `DriverKillHandle::is_alive`.
            return win_lifecycle.is_leader_running();
        }
        #[cfg(unix)]
        {
            self.pid.is_some_and(is_child_pid_running)
        }
        // Without a Job Object lifecycle there is no handle to poll; report not running, as `is_alive` does.
        #[cfg(windows)]
        {
            false
        }
        #[cfg(not(any(unix, windows)))]
        {
            self.pid.is_some()
        }
    }

    /// True when the driver transport or child process is dead/closed/aborted.
    pub fn is_connection_lost(&self) -> bool {
        #[cfg(not(target_os = "macos"))]
        if self.transport_eof.as_ref().is_some_and(|rx| *rx.borrow()) {
            return true;
        }
        #[cfg(target_os = "macos")]
        if self
            .child_lifecycle
            .as_ref()
            .is_some_and(|lifecycle| lifecycle.is_transport_eof())
        {
            return true;
        }
        let backend_closed = match &self.backend {
            DriverBackend::McpStdio(client) => client.is_transport_closed() || client.is_closed(),
            DriverBackend::EmbeddedDaemon(daemon) => {
                daemon.closed.load(std::sync::atomic::Ordering::Acquire) || *daemon.eof_rx.borrow()
            }
        };
        backend_closed || *self.abort_rx.borrow() || !self.is_child_running()
    }

    /// Sends the embedded daemon's `turn_ended` lifecycle RPC (`stop` | `interrupt` |
    /// `subagent_stop`) to release held inputs, focus leases, and cursor overlays deterministically.
    ///
    /// On `DriverTransport::McpStdio`, returns `Ok(None)` as a clean no-op.
    pub async fn send_turn_ended(
        &self,
        session_id: &str,
        turn_id: &str,
        reason: TurnEndReason,
        timeout: Duration,
    ) -> Result<Option<TurnEndedOutcome>, CuaError> {
        let DriverBackend::EmbeddedDaemon(daemon) = &self.backend else {
            return Ok(None);
        };
        if session_id.trim().is_empty() || turn_id.trim().is_empty() {
            return Err(CuaError::Invalid {
                tool: "turn_ended".into(),
                reason: "session_id and turn_id must be non-empty".into(),
            });
        }
        let req = DaemonRequest {
            method: "turn_ended".into(),
            name: None,
            args: Some(serde_json::json!({
                "session_id": session_id,
                "turn_id": turn_id,
                "reason": reason,
            })),
            session_id: Some(session_id.to_owned()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        let deadline = tokio::time::Instant::now() + timeout;
        let mut abort_rx = self.abort_rx.clone();
        let mut eof_rx = daemon.eof_rx.clone();
        let resp = daemon
            .exchange_control(&req, deadline, &mut abort_rx, &mut eof_rx)
            .await
            .map_err(|err| CuaError::Unverifiable {
                tool: "turn_ended".into(),
                reason: format!("{err:?}"),
            })?;
        if !resp.ok {
            return Err(CuaError::Tool {
                tool: "turn_ended".into(),
                code: None,
                message: resp.error.unwrap_or_else(|| "turn_ended failed".into()),
                structured: None,
            });
        }
        let result = resp.result.ok_or_else(|| CuaError::Protocol {
            tool: "turn_ended".into(),
            reason: "turn_ended response omitted result".into(),
        })?;
        let outcome =
            serde_json::from_value::<TurnEndedOutcome>(result).map_err(|e| CuaError::Protocol {
                tool: "turn_ended".into(),
                reason: e.to_string(),
            })?;
        Ok(Some(outcome))
    }

    /// Streams one monotonic [HostCursorFrame] over `host_cursor_frame` on `EmbeddedDaemon`.
    ///
    /// On `McpStdio` (macOS `.app` helper, which uses fd-3 overlay commands), or on invalid
    /// non-finite coordinates / transport failure, returns [FrameOutcome::NotDelivered].
    pub async fn send_host_cursor_frame(&self, frame: &HostCursorFrame) -> FrameOutcome {
        let DriverBackend::EmbeddedDaemon(daemon) = &self.backend else {
            return FrameOutcome::NotDelivered;
        };
        if !frame.is_valid() {
            return FrameOutcome::NotDelivered;
        }
        let args = frame.to_daemon_wire_value();
        let req = DaemonRequest {
            method: "host_cursor_frame".into(),
            name: None,
            args: Some(args),
            session_id: Some(frame.key.clone()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        let deadline = tokio::time::Instant::now() + DAEMON_CONTROL_TIMEOUT;
        let mut abort_rx = self.abort_rx.clone();
        let mut eof_rx = daemon.eof_rx.clone();
        let Ok(resp) = daemon
            .exchange_control(&req, deadline, &mut abort_rx, &mut eof_rx)
            .await
        else {
            return FrameOutcome::NotDelivered;
        };
        if !resp.ok {
            return FrameOutcome::NotDelivered;
        }
        let Some(result) = resp.result else {
            return FrameOutcome::Applied;
        };
        match result.get("outcome").and_then(Value::as_str) {
            Some("applied") | None => FrameOutcome::Applied,
            Some("stale") => FrameOutcome::Stale,
            Some("not_delivered") | Some(_) => FrameOutcome::NotDelivered,
        }
    }

    /// Releases host-driven cursor tracking for `key` over `host_cursor_forget` on
    /// `EmbeddedDaemon`. Clean no-op (`false`) on `McpStdio`.
    pub async fn send_host_cursor_forget(&self, key: &str) -> bool {
        let DriverBackend::EmbeddedDaemon(daemon) = &self.backend else {
            return false;
        };
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return false;
        }
        let req = DaemonRequest {
            method: "host_cursor_forget".into(),
            name: None,
            args: Some(serde_json::json!({ "key": trimmed })),
            session_id: Some(trimmed.to_owned()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        let deadline = tokio::time::Instant::now() + DAEMON_CONTROL_TIMEOUT;
        let mut abort_rx = self.abort_rx.clone();
        let mut eof_rx = daemon.eof_rx.clone();
        daemon
            .exchange_control(&req, deadline, &mut abort_rx, &mut eof_rx)
            .await
            .is_ok_and(|resp| resp.ok)
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The helper service that holds the grants, when the driver runs through one.
    pub fn helper(&self) -> Option<&HelperHello> {
        self.helper.as_ref()
    }

    pub fn version(&self) -> &str {
        &self.version
    }
}

impl CuaDriver {
    /// Close the driver cleanly and wait for it to exit. If `kill_now()` already triggered
    /// graceful shutdown, wait up to the grace window for the child to exit cleanly
    /// (`HeldJournal::drop`) before forcing termination.
    ///
    /// For directly-owned OS process/group handles (`has_process_handle() == true`), returns `true`
    /// once the child process/group is positively confirmed not alive after bounded `client.cancel`
    /// and escalation through `SIGTERM -> SIGKILL`. For shared helper sessions and handle-less
    /// transports, returns `true` ONLY when transport shutdown succeeded (`cancel_ok`) AND the
    /// session is no longer alive.
    pub async fn shutdown(self) -> bool {
        if *self.abort_rx.borrow() && self.is_child_running() {
            let deadline = tokio::time::Instant::now() + SIGTERM_GRACE;
            while tokio::time::Instant::now() < deadline && self.is_child_running() {
                tokio::time::sleep(SIGTERM_POLL).await;
            }
        }
        let mut kill = self.kill_handle();
        let cancel_ok = match self.backend {
            DriverBackend::McpStdio(client) => {
                match tokio::time::timeout(MCP_CANCEL_GRACE, client.cancel()).await {
                    Ok(Ok(_)) => true,
                    Ok(Err(e)) => {
                        tracing::warn!(target: "goat2_host_cua::cua::driver", "cua-driver shutdown: {e}");
                        false
                    }
                    Err(_) => {
                        tracing::warn!(target: "goat2_host_cua::cua::driver",
                            "cua-driver shutdown: client.cancel() exceeded {}ms grace; escalating to process termination",
                            MCP_CANCEL_GRACE.as_millis()
                        );
                        false
                    }
                }
            }
            DriverBackend::EmbeddedDaemon(daemon) => {
                if !*self.abort_rx.borrow() {
                    if daemon.reads.two_lane {
                        let control = window_reads::control_endpoint(&daemon.endpoint);
                        send_daemon_shutdown(&control, DAEMON_CONTROL_TIMEOUT).await;
                    }
                    send_daemon_shutdown(&daemon.endpoint, DAEMON_CONTROL_TIMEOUT).await;
                }
                daemon
                    .closed
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = daemon.eof_tx.send_replace(true);
                let _ = daemon
                    .liveness_stdin
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let wait_deadline = tokio::time::Instant::now() + SIGTERM_GRACE;
                let mut child_guard = daemon.child.lock().await;
                if let Some(child) = child_guard.as_mut() {
                    let _ = tokio::time::timeout_at(wait_deadline, child.wait()).await;
                    if child.try_wait().ok().flatten().is_none() {
                        #[cfg(windows)]
                        if let Some(lc) = self.win_lifecycle.as_ref() {
                            lc.terminate_job();
                        }
                        let _ = child.start_kill();
                        let _ =
                            tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
                    }
                }
                drop(child_guard);
                drop(daemon);
                true
            }
        };
        drop(self.overlay_tx);
        drop(self._overlay_tasks);
        if let Some(lease) = self.shared_session {
            lease.close().await;
        }
        drop(self._group);
        drop(self._active_helper);
        #[cfg(windows)]
        if kill.is_alive()
            && let Some(lc) = self.win_lifecycle.as_ref()
        {
            lc.terminate_job();
        }
        if kill.is_alive() {
            // Escalate through `kill_now()` (`SIGTERM` -> `SIGTERM_GRACE` -> `SIGKILL`) when a
            // wedged child ignored stdin EOF or survived initial teardown, and poll past the
            // escalation window so the OS reaps the process and releases `desktop-input.lock`.
            kill.kill_now();
            let deadline = tokio::time::Instant::now() + SIGTERM_GRACE + Duration::from_millis(300);
            while tokio::time::Instant::now() < deadline && kill.is_alive() {
                tokio::time::sleep(SIGTERM_POLL).await;
            }
        }
        if kill.has_process_handle() {
            !kill.is_alive()
        } else {
            cancel_ok && !kill.is_alive()
        }
    }
}
