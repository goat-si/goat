//! A screen cell checks readiness once. Recheck its admitted local listener under the
//! driver lock too, so a later call cannot silently cross a desktop restart.

use super::*;
use crate::cua::driver::LinuxDesktop;
use crate::cua::permissions::{
    is_linux_blocking_code, linux_gate_join_error, linux_preflight_next_step,
    probe_linux_session_gate,
};
use std::sync::PoisonError;

#[derive(Default)]
pub(super) enum LinuxSession {
    #[default]
    Unchecked,
    Blocked(&'static str),
    Admitted(Arc<LinuxDesktop>),
}

impl CuaAppEngine {
    pub(super) async fn linux_display_probe(&self) -> Result<Arc<LinuxDesktop>, AppReadiness> {
        let result = match tokio::task::spawn_blocking(probe_linux_session_gate).await {
            Ok(res) => res,
            Err(join_err) => {
                tracing::warn!(
                    target: "goat2_host::cua::engine",
                    error = %join_err,
                    "Linux session gate task failed"
                );
                Err(linux_gate_join_error(join_err))
            }
        };
        let mut session = self
            .linux_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let LinuxSession::Admitted(previous) = &*session
            && result.as_ref().ok() != Some(previous)
        {
            let code = result
                .as_ref()
                .err()
                .map_or("display_unavailable", |e| e.code);
            self.block_linux_display(&mut session, code);
        }
        result.map_err(|err| {
            tracing::debug!(
                target: "goat2_host::cua::engine",
                code = err.code,
                cause = err.cause,
                detail = %err.detail,
                "Linux session gate refused computer use"
            );
            AppReadiness::NotReady {
                code: err.code,
                next_step: linux_preflight_next_step(err.code),
            }
        })
    }

    fn block_linux_display(&self, session: &mut LinuxSession, code: &'static str) {
        *session = LinuxSession::Blocked(code);
        self.invalidate_readiness();
        // call_inner consumes this through shutdown_driver_cancel_safe before reuse.
        self.restart_driver
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn record_linux_display(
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
                    self.block_linux_display(&mut session, "display_unavailable");
                    return AppReadiness::NotReady {
                        code: "display_unavailable",
                        next_step: linux_preflight_next_step("display_unavailable"),
                    };
                }
                if let LinuxSession::Admitted(previous) = &*session
                    && previous != &display
                {
                    self.block_linux_display(&mut session, "display_unavailable");
                }
                *session = LinuxSession::Admitted(display);
                *self.ready.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some((std::time::Instant::now(), ready.clone()));
            }
            AppReadiness::NotReady { code, .. } if is_linux_blocking_code(code) => {
                self.block_linux_display(&mut session, code);
            }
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
            LinuxSession::Blocked(code) => {
                return Err(crate::cua::CuaError::Start(format!(
                    "Linux display session blocked ({code})"
                )));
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

    pub(crate) fn linux_display_refusal(&self) -> Option<AppError> {
        let mut session = self
            .linux_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let code = match &*session {
            LinuxSession::Unchecked => return None,
            LinuxSession::Admitted(display) if display.still_current() => return None,
            LinuxSession::Admitted(_) => {
                self.block_linux_display(&mut session, "display_unavailable");
                "display_unavailable"
            }
            LinuxSession::Blocked(code) => *code,
        };
        Some(not_sent(
            code,
            "The Linux display session is unavailable or changed.",
            linux_preflight_next_step(code),
        ))
    }
}
