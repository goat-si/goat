//! A screen cell checks readiness once. Recheck its admitted local listener under the
//! driver lock too, so a later call cannot silently cross a desktop restart.

use super::*;
use crate::cua::driver::LinuxDesktop;
use crate::cua::permissions::{linux_preflight_next_step, probe_linux_session_gate};
use std::sync::PoisonError;

#[derive(Default)]
pub(super) enum LinuxSession {
    #[default]
    Unchecked,
    Blocked,
    Admitted(Arc<LinuxDesktop>),
}

impl CuaAppEngine {
    pub(super) async fn linux_display_probe(&self) -> Result<Arc<LinuxDesktop>, AppReadiness> {
        let result = tokio::task::spawn_blocking(probe_linux_session_gate)
            .await
            .unwrap_or(Err("computer_use_unavailable"));
        let mut session = self
            .linux_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let LinuxSession::Admitted(previous) = &*session
            && result.as_ref().ok() != Some(previous)
        {
            self.block_linux_display(&mut session);
        }
        result.map_err(|code| AppReadiness::NotReady {
            code,
            next_step: linux_preflight_next_step(code),
        })
    }

    fn block_linux_display(&self, session: &mut LinuxSession) {
        *session = LinuxSession::Blocked;
        self.invalidate_readiness();
        // call_inner consumes this through shutdown_driver_cancel_safe before reuse.
        self.restart_driver
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn record_linux_display(
        &self,
        display: Arc<LinuxDesktop>,
        ready: AppReadiness,
    ) -> AppReadiness {
        let mut session = self
            .linux_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match ready {
            AppReadiness::Ready => {
                // The server may have changed while check_permissions was in flight.
                if !display.still_current() {
                    self.block_linux_display(&mut session);
                    return AppReadiness::NotReady {
                        code: "display_unavailable",
                        next_step: linux_preflight_next_step("display_unavailable"),
                    };
                }
                if let LinuxSession::Admitted(previous) = &*session
                    && previous != &display
                {
                    self.block_linux_display(&mut session);
                }
                *session = LinuxSession::Admitted(display);
                *self.ready.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some((std::time::Instant::now(), ready.clone()));
            }
            AppReadiness::NotReady {
                code: "display_unavailable",
                ..
            } => self.block_linux_display(&mut session),
            _ => self.invalidate_readiness(),
        }
        ready
    }

    pub(super) async fn start_on_linux_desktop<F>(
        &self,
        start: F,
    ) -> Result<CuaDriver, crate::cua::CuaError>
    where
        F: std::future::Future<Output = Result<CuaDriver, crate::cua::CuaError>>,
    {
        let desktop = match &*self
            .linux_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            LinuxSession::Admitted(desktop) => Some(desktop.clone()),
            LinuxSession::Unchecked => None,
            LinuxSession::Blocked => {
                return Err(crate::cua::CuaError::Start("Linux display changed".into()));
            }
        };
        match desktop {
            Some(desktop) => desktop.scope(start).await,
            None => start.await,
        }
    }

    // With the driver lock held, only a subsequent call can consume a pending restart.
    // Fresh readiness for B cannot authorize dispatch through A's still-running driver.
    pub(super) fn linux_input_refusal(&self) -> Option<AppError> {
        self.linux_display_refusal().or_else(|| {
            self.restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
                .then(|| {
                    not_sent(
                        "display_unavailable",
                        "The driver must restart before sending input.",
                        linux_preflight_next_step("display_unavailable"),
                    )
                })
        })
    }

    pub(super) fn linux_display_refusal(&self) -> Option<AppError> {
        let mut session = self
            .linux_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &*session {
            LinuxSession::Unchecked => return None,
            LinuxSession::Admitted(display) if display.still_current() => return None,
            LinuxSession::Admitted(_) => self.block_linux_display(&mut session),
            LinuxSession::Blocked => {}
        }
        Some(not_sent(
            "display_unavailable",
            "The Linux display session ended or changed.",
            linux_preflight_next_step("display_unavailable"),
        ))
    }
}
