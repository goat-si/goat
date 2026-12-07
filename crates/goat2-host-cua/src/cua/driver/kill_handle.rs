//! [DriverKillHandle]: stopping a running driver from outside the call path.

use super::*;

/// Non-blocking kill handle for an active driver process, stored outside the engine's async
/// mutex so emergency stop can immediately abort in-flight calls and terminate the driver
/// without waiting on any call deadline.
pub struct DriverKillHandle {
    pub(super) cancel_token: Option<rmcp::service::RunningServiceCancellationToken>,
    // Windows kills through `win_lifecycle`; the pid, group flag and endpoint drive the Unix path.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) pid: Option<u32>,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) is_process_group: bool,
    #[cfg(target_os = "macos")]
    pub(super) lifecycle: Option<std::sync::Arc<macos_spawn::ChildLifecycle>>,
    #[cfg(windows)]
    pub(super) win_lifecycle: Option<std::sync::Arc<win_process::WinChildLifecycle>>,
    pub(super) daemon_liveness_stdin:
        Option<std::sync::Arc<std::sync::Mutex<Option<tokio::process::ChildStdin>>>>,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) daemon_endpoint: Option<String>,
    pub(super) abort_tx: tokio::sync::watch::Sender<bool>,
    pub(super) overlay_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    /// Control handle for a driver multiplexed over a shared helper service (`openSession`);
    /// provides liveness without `waitid` on grandchild PIDs and routes `kill_now()` to
    /// `stopSession` (C-Gate P1).
    pub(super) shared_session_handle: Option<crate::cua::helper::SharedSessionHandle>,
}

impl DriverKillHandle {
    /// Queues an overlay command JSON line (`{"seq":0,"command":<command>}\n`) on the helper's
    /// fd 3 channel without taking/closing the sender, so non-blocking callbacks and drop guards
    /// can hide or transition the overlay without holding the engine mutex.
    pub fn send_overlay_command(&self, command: Value) {
        if let Some(tx) = self.overlay_tx.as_ref() {
            let payload = serde_json::json!({
                "seq": 0,
                "command": command,
            });
            let _ = tx.send(format!("{payload}\n"));
        }
    }

    /// Immediately hides any active native overlay without taking/closing the overlay sender.
    pub fn send_overlay_hide(&self) {
        self.send_overlay_command(serde_json::json!({"op": "hide"}));
    }

    /// Immediately hides any active native overlay with an explicit machine reason (e.g.
    /// `"human_input"` or `"screen_locked"`) without taking/closing the overlay sender.
    pub fn send_overlay_hide_with_reason(&self, reason: &str) {
        self.send_overlay_command(serde_json::json!({"op": "hide", "reason": reason}));
    }

    /// True when this kill handle tracks a directly-owned OS process or process group whose
    /// termination can be positively observed by the kernel via [`Self::is_alive`].
    ///
    /// Shared helper sessions ALWAYS return `false`: their `SharedSessionHandle::is_alive()` flips
    /// `false` client-side as soon as `lease.close()` runs (even if `closeSession` timed out while
    /// sibling claims kept the helper service alive), so shared sessions MUST keep requiring
    /// `cancel_ok && !kill.is_alive()` to preserve `unconfirmed_stop_fence`.
    pub(crate) fn has_process_handle(&self) -> bool {
        if self.shared_session_handle.is_some() {
            return false;
        }
        #[cfg(target_os = "macos")]
        if self.lifecycle.is_some() {
            return true;
        }
        #[cfg(windows)]
        if self.win_lifecycle.is_some() {
            return true;
        }
        #[cfg(unix)]
        if self.pid.is_some() {
            return true;
        }
        false
    }

    /// True when the underlying driver process (or its process group) is still alive and unreaped.
    pub fn is_alive(&self) -> bool {
        if let Some(shared) = self.shared_session_handle.as_ref() {
            return shared.is_alive();
        }
        #[cfg(target_os = "macos")]
        if let Some(lifecycle) = self.lifecycle.as_ref() {
            return lifecycle.is_alive(self.is_process_group);
        }
        #[cfg(windows)]
        if let Some(win_lifecycle) = self.win_lifecycle.as_ref() {
            return win_lifecycle.is_alive();
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            if !is_child_leader_unreaped(pid) {
                return false;
            }
            return if self.is_process_group {
                process_group_alive(pid)
            } else {
                is_child_pid_running(pid)
            };
        }
        false
    }

    /// Immediately hides any active native overlay, aborts all in-flight calls on this driver,
    /// cancels the client service, and terminates the child process/group (`SIGTERM` on Unix or
    /// graceful `shutdown` + stdin liveness EOF on Windows, escalating to `SIGKILL` /
    /// `TerminateJobObject` after a 200 ms grace window if still alive).
    pub fn kill_now(&mut self) {
        self.kill_now_with_grace(SIGTERM_GRACE);
    }

    /// Like [DriverKillHandle::kill_now], with a configurable graceful-to-forceful grace window.
    // On Windows the early return after `kill_with_grace` is the last statement.
    #[cfg_attr(windows, allow(clippy::needless_return))]
    pub fn kill_now_with_grace(&mut self, grace: Duration) {
        if let Some(tx) = self.overlay_tx.take() {
            let _ = tx.send("{\"seq\":0,\"command\":{\"op\":\"hide\"}}\n".to_owned());
        }
        let _ = self.abort_tx.send(true);
        if let Some(token) = self.cancel_token.take() {
            token.cancel();
        }
        if let Some(stdin) = self.daemon_liveness_stdin.as_ref() {
            let _ = stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        if let Some(shared) = self.shared_session_handle.as_ref() {
            shared.stop_now();
            return;
        }
        #[cfg(windows)]
        if let Some(win_lifecycle) = self.win_lifecycle.as_ref() {
            win_lifecycle.kill_with_grace(grace);
            return;
        }
        #[cfg(not(any(unix, windows)))]
        let _ = grace;
        #[cfg(target_os = "macos")]
        if let Some(lifecycle) = self.lifecycle.as_ref() {
            let is_group = self.is_process_group;
            if lifecycle.signal(is_group, libc::SIGTERM) {
                let lifecycle = std::sync::Arc::clone(lifecycle);
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(async move {
                        let deadline = tokio::time::Instant::now() + grace;
                        while tokio::time::Instant::now() < deadline {
                            if !lifecycle.is_alive(is_group) {
                                return;
                            }
                            tokio::time::sleep(SIGTERM_POLL).await;
                        }
                        if lifecycle.is_alive(is_group) {
                            lifecycle.signal(is_group, libc::SIGKILL);
                        }
                    });
                } else {
                    let _ = std::thread::Builder::new()
                        .name("cua-sigkill-escalate".into())
                        .spawn(move || {
                            let deadline = tokio::time::Instant::now() + grace;
                            while tokio::time::Instant::now() < deadline {
                                if !lifecycle.is_alive(is_group) {
                                    return;
                                }
                                std::thread::sleep(SIGTERM_POLL);
                            }
                            if lifecycle.is_alive(is_group) {
                                lifecycle.signal(is_group, libc::SIGKILL);
                            }
                        });
                }
            }
            return;
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid
            && is_child_leader_unreaped(pid)
        {
            let is_group = self.is_process_group;
            let endpoint = self.daemon_endpoint.clone();
            let still_alive = |pid: u32, is_group: bool| -> bool {
                if !is_child_leader_unreaped(pid) {
                    return false;
                }
                if is_group {
                    process_group_alive(pid)
                } else {
                    is_child_pid_running(pid)
                }
            };
            signal_child(pid, is_group, libc::SIGTERM);
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    if let Some(ep) = endpoint.as_deref() {
                        send_daemon_shutdown(ep, grace.min(Duration::from_millis(50))).await;
                    }
                    let deadline = tokio::time::Instant::now() + grace;
                    while tokio::time::Instant::now() < deadline {
                        if !still_alive(pid, is_group) {
                            return;
                        }
                        tokio::time::sleep(SIGTERM_POLL).await;
                    }
                    if still_alive(pid, is_group) {
                        signal_child(pid, is_group, libc::SIGKILL);
                    }
                });
            } else {
                let _ = std::thread::Builder::new()
                    .name("cua-sigkill-escalate".into())
                    .spawn(move || {
                        let deadline = std::time::Instant::now() + grace;
                        while std::time::Instant::now() < deadline {
                            if !still_alive(pid, is_group) {
                                return;
                            }
                            std::thread::sleep(SIGTERM_POLL);
                        }
                        if still_alive(pid, is_group) {
                            signal_child(pid, is_group, libc::SIGKILL);
                        }
                    });
            }
        }
    }
}
