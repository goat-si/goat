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
        #[cfg(test)]
        if let Some(desktop) = LinuxDesktop::current() {
            return Ok(desktop);
        }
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

    pub(super) fn linux_display_matches_admitted(&self, display: &Arc<LinuxDesktop>) -> bool {
        let session = self
            .linux_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        matches!(&*session, LinuxSession::Admitted(admitted) if admitted == display)
            && display.still_current()
    }

    pub(super) fn commit_linux_probe_sample(
        &self,
        display: Arc<LinuxDesktop>,
        ready: AppReadiness,
        sampled_at: std::time::Instant,
        preflight_seq: u64,
        start_epoch: u64,
        fx: super::stop::ProbeSideEffects,
    ) -> super::stop::ProbeSampleCommit {
        let mut session = self
            .linux_session
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut cached = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        let mut inv = self
            .ready_invalidation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if inv.epoch != start_epoch || inv.at.is_some_and(|inv_at| sampled_at < inv_at) {
            return super::stop::ProbeSampleCommit::PreInvalidation;
        }
        if super::stop::is_sample_superseded(
            &inv,
            sampled_at,
            preflight_seq,
            &ready,
            fx.preflight_blocked,
        ) {
            let fresh = cached
                .as_ref()
                .filter(|(at, r)| {
                    at.elapsed() < READY_FOR
                        && (*r != AppReadiness::Ready
                            || (!self.is_stop_fenced()
                                && matches!(&*session, LinuxSession::Admitted(a) if a.still_current())))
                })
                .map(|(_, r)| r.clone());
            return super::stop::ProbeSampleCommit::Superseded(fresh);
        }
        if ready == AppReadiness::Ready && sampled_at.elapsed() >= READY_FOR {
            return super::stop::ProbeSampleCommit::Expired;
        }
        super::stop::record_sample_watermarks(&mut inv, sampled_at, preflight_seq);
        inv.commit_seq = inv.commit_seq.saturating_add(1);
        let commit_seq = inv.commit_seq;
        match ready {
            AppReadiness::Ready => {
                // The server may have changed while check_permissions was in flight.
                if !display.still_current() {
                    *session = LinuxSession::Blocked("display_unavailable");
                    *cached = None;
                    inv.epoch = inv.epoch.saturating_add(1);
                    inv.commit_seq = inv.commit_seq.saturating_add(1);
                    inv.at = Some(std::time::Instant::now());
                    self.restart_driver
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    return super::stop::ProbeSampleCommit::Accepted {
                        ready: AppReadiness::NotReady {
                            code: "display_unavailable",
                            next_step: linux_preflight_next_step("display_unavailable"),
                        },
                        commit_seq: inv.commit_seq,
                        publish_activity: false,
                        fenced: false,
                    };
                }
                if let LinuxSession::Admitted(previous) = &*session
                    && previous != &display
                {
                    self.restart_driver
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                *session = LinuxSession::Admitted(display);
                *cached = (!self.is_stop_fenced()).then(|| (sampled_at, ready.clone()));
            }
            AppReadiness::NotReady { code, .. } if is_linux_blocking_code(code) => {
                *session = LinuxSession::Blocked(code);
                *cached = None;
                inv.epoch = inv.epoch.saturating_add(1);
                inv.commit_seq = inv.commit_seq.saturating_add(1);
                inv.at = Some(std::time::Instant::now());
                self.restart_driver
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            _ => {
                *cached = None;
            }
        }
        let publish_activity = self.apply_probe_side_effects_locked(fx, &mut cached, &mut inv);
        let fenced = ready == AppReadiness::Ready && self.is_stop_fenced();
        if fenced {
            *cached = None;
        }
        super::stop::ProbeSampleCommit::Accepted {
            ready,
            commit_seq,
            publish_activity,
            fenced,
        }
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

#[cfg(test)]
#[tokio::test]
async fn commit_linux_probe_sample_rejects_expired_ready_without_mutating_session() {
    use super::app_engine::availability_snapshot_tests::NoopDesk;
    use super::stop::{ProbeSampleCommit, ProbeSideEffects};
    use std::{
        os::unix::{fs::PermissionsExt, net::UnixListener},
        sync::atomic::Ordering::SeqCst,
    };
    let dir = tempfile::Builder::new()
        .prefix("cua-lx-")
        .tempdir_in("/tmp")
        .unwrap();
    let (rt, dbus) = (dir.path().join("rt"), dir.path().join("rt/bus"));
    std::fs::create_dir_all(&rt).unwrap();
    std::fs::set_permissions(&rt, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _wl = UnixListener::bind(rt.join("wayland-0")).unwrap();
    let _db = UnixListener::bind(&dbus).unwrap();
    let env = vec![
        ("XDG_SESSION_TYPE".into(), "wayland".into()),
        ("WAYLAND_DISPLAY".into(), "wayland-0".into()),
        ("XDG_RUNTIME_DIR".into(), rt.to_string_lossy().into_owned()),
        (
            "DBUS_SESSION_BUS_ADDRESS".into(),
            format!("unix:path={}", dbus.display()),
        ),
    ];
    let display = crate::cua::permissions::linux_display::local_display(&env).unwrap();
    let desktop = Arc::new(LinuxDesktop { display, env });
    let e = CuaAppEngine::new(None, None, Arc::new(NoopDesk));
    e.grants_missing.store(true, SeqCst);
    let exp = std::time::Instant::now()
        .checked_sub(READY_FOR + Duration::from_secs(1))
        .unwrap();
    let fx = ProbeSideEffects {
        grants_missing: Some(false),
        ..Default::default()
    };
    let r = e.commit_linux_probe_sample(
        desktop,
        AppReadiness::Ready,
        exp,
        1,
        e.readiness_epoch(),
        fx,
    );
    assert_eq!(r, ProbeSampleCommit::Expired);
    assert!(e.ready.lock().unwrap().is_none() && e.grants_missing.load(SeqCst));
    assert!(matches!(
        *e.linux_session.lock().unwrap(),
        LinuxSession::Unchecked
    ));
}
