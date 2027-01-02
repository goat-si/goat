//! Readiness probing, probe sample commit ordering, and synchronous availability gating.

use super::stop::{
    ProbeSampleCommit, ProbeSideEffects, grants_missing_for_readiness,
    should_confirm_recovery_for_ready,
};
use super::*;
use std::sync::PoisonError;

/// Readiness while the permission check has not answered (only with
/// [ProbeWait::Peek](crate::cua::status::ProbeWait::Peek)).
pub(super) const PERMISSION_PENDING_CODE: &str = "computer_use_permission_pending";
const PERMISSION_PENDING_NEXT_STEP: &str = "Computer use permissions are still being checked. A screen.app() call waits for the check; observe again if it refuses.";

fn permission_pending() -> AppReadiness {
    AppReadiness::NotReady {
        code: PERMISSION_PENDING_CODE,
        next_step: PERMISSION_PENDING_NEXT_STEP,
    }
}

fn unavailable_diagnostic(
    reason: AppAvailabilityReason,
    code: &str,
    message: impl Into<String>,
    next_step: &str,
) -> AppAvailabilityDiagnostic {
    AppAvailabilityDiagnostic {
        available: false,
        reason,
        code: code.to_owned(),
        message: message.into(),
        next_step: Some(next_step.to_owned()),
    }
}

impl CuaAppEngine {
    /// Validates `(sampled_at, preflight_seq)` against explicit invalidations and newer applied
    /// observations under `ready` -> `ready_invalidation`, applying synchronous side effects
    /// atomically before releasing the lock.
    #[cfg(any(test, not(target_os = "linux")))]
    pub(super) fn commit_probe_sample(
        &self,
        sampled_at: std::time::Instant,
        preflight_seq: u64,
        start_epoch: u64,
        ready: AppReadiness,
        reuse_cache: bool,
        fx: ProbeSideEffects,
    ) -> ProbeSampleCommit {
        let mut cached = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        let mut inv = self
            .ready_invalidation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if inv.epoch != start_epoch || inv.at.is_some_and(|inv_at| sampled_at < inv_at) {
            return ProbeSampleCommit::PreInvalidation;
        }
        if super::stop::is_sample_superseded(
            &inv,
            sampled_at,
            preflight_seq,
            &ready,
            fx.preflight_blocked,
        ) {
            return ProbeSampleCommit::Superseded(
                cached
                    .as_ref()
                    .filter(|(at, r)| {
                        at.elapsed() < READY_FOR
                            && (*r != AppReadiness::Ready || !self.is_stop_fenced())
                    })
                    .map(|(_, r)| r.clone()),
            );
        }
        if ready == AppReadiness::Ready && sampled_at.elapsed() >= READY_FOR {
            return ProbeSampleCommit::Expired;
        }
        super::stop::record_sample_watermarks(&mut inv, sampled_at, preflight_seq);
        inv.commit_seq = inv.commit_seq.saturating_add(1);
        let commit_seq = inv.commit_seq;
        let cache_ready = !(ready == AppReadiness::Ready && self.is_stop_fenced());
        *cached = (reuse_cache && cache_ready && sampled_at.elapsed() < READY_FOR)
            .then(|| (sampled_at, ready.clone()));
        let publish_activity = self.apply_probe_side_effects_locked(fx, &mut cached, &mut inv);
        let fenced = ready == AppReadiness::Ready && self.is_stop_fenced();
        if fenced {
            *cached = None;
        }
        ProbeSampleCommit::Accepted {
            ready,
            commit_seq,
            publish_activity,
            fenced,
        }
    }

    /// True when a previously verified `AppReadiness::Ready` is still held and no invalidation
    /// occurred since `start_epoch`. Never preserves `NotReady` (which could inject stale
    /// errors into Settings after a fresh grant check).
    pub(super) fn has_verified_ready(&self, start_epoch: u64) -> bool {
        let cached = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        let inv = self
            .ready_invalidation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        inv.epoch == start_epoch
            && matches!(&*cached, Some((_, AppReadiness::Ready)))
            && !self.is_stop_fenced()
    }

    async fn readiness_without_server(&self) -> AppReadiness {
        if let Some(ready) = self.cached_readiness() {
            return ready;
        }
        let (probe, _diagnostic) = self.resolve_probe().await;
        let exe = probe.or_else(|| self.boot_launch()).map(|c| c.executable);
        let missing_cause = self.driver_missing_cause();
        let ready = if exe.as_deref().is_some_and(is_valid_driver_executable) {
            tokio::task::spawn_blocking(move || {
                let preflight =
                    crate::cua::permissions::probe_platform_preflight(exe.as_deref(), None);
                evaluate_non_macos_readiness(exe.as_deref(), &preflight, missing_cause)
            })
            .await
            .unwrap_or(AppReadiness::NotReady {
                code: "computer_use_unavailable",
                next_step: "Start GOAT 2 inside an interactive desktop session with display access configured, then make a new request.",
            })
        } else {
            evaluate_non_macos_readiness(
                exe.as_deref(),
                &crate::cua::permissions::PlatformPreflightDiagnostics::default(),
                missing_cause,
            )
        };
        if ready == AppReadiness::Ready {
            let escape_avail = self
                .escape_tap_available
                .load(std::sync::atomic::Ordering::Acquire)
                || Self::host_escape_tap_available();
            self.update_escape_tap_available(escape_avail);
            self.grants_missing
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if self.is_stop_fenced() {
                self.confirm_driver_recovery().await;
            }
        }
        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((std::time::Instant::now(), ready.clone()));
        ready
    }

    fn map_probe_readiness(
        &self,
        state: &goat2_contracts::ComputerUseReadiness,
        has_helper: bool,
        preflight_block: Option<&'static str>,
    ) -> AppReadiness {
        use goat2_contracts::ComputerUseReadiness as R;
        match state {
            R::Ready => AppReadiness::Ready,
            // Through the helper a call asks the person and waits for the grants (returning needs_human).
            R::PermissionMissing if has_helper => AppReadiness::Ready,
            R::PermissionMissing => AppReadiness::NotReady {
                code: "computer_use_permission_missing",
                next_step: "Open System Settings > Privacy & Security, turn on Accessibility and Screen Recording for GOAT 2, quit and reopen it, then make a new request.",
            },
            R::HelperUnreachable => AppReadiness::NotReady {
                code: "computer_use_helper_unreachable",
                next_step: "Helper did not answer. Quit and reopen GOAT 2, then check again.",
            },
            // A macOS host outside the GOAT 2 app (a server install, a launchd service) can never
            // prove its grants: say so instead of sending the person to a terminal-free relaunch.
            R::IdentityUnverified
                if self.driver_missing_cause()
                    == crate::cua::driver_setup::DriverMissingCause::MacOutsideApp =>
            {
                AppReadiness::NotReady {
                    code: "computer_use_identity_unverified",
                    next_step: crate::cua::driver_setup::DriverMissingCause::MacOutsideApp
                        .next_step(),
                }
            }
            R::IdentityUnverified => AppReadiness::NotReady {
                code: "computer_use_identity_unverified",
                next_step: "Use computer use from the GOAT 2 app itself (not from a terminal), then make a new request.",
            },
            // Keep the first platform blocker and its recovery step from the live probe.
            R::DriverUnavailable if preflight_block.is_some() => {
                platform_preflight_not_ready(preflight_block).unwrap_or(AppReadiness::NotReady {
                    code: "computer_use_unavailable",
                    next_step: "Quit and reopen GOAT 2, then make a new request.",
                })
            }
            _ => AppReadiness::NotReady {
                code: "computer_use_unavailable",
                next_step: "Quit and reopen GOAT 2, then make a new request.",
            },
        }
    }

    /// A pending [Peek](crate::cua::status::ProbeWait::Peek) preserves verified
    /// [AppReadiness::Ready] while a background refresh runs, returning
    /// [PERMISSION_PENDING_CODE] only when no verified readiness exists (cold start or after
    /// invalidation). Completed probes refresh `self.ready` with their conservative probe start
    /// instant (`sampled_at`) so `Full` still enforces `READY_FOR` and pre-invalidation or
    /// out-of-order probes can never resurrect cleared state or overwrite newer results.
    pub(super) async fn readiness_waiting(
        &self,
        wait: crate::cua::status::ProbeWait,
    ) -> AppReadiness {
        for attempt in 0..2 {
            if !self.is_enabled() {
                return AppReadiness::NotReady {
                    code: "computer_use_disabled",
                    next_step: super::COMPUTER_USE_DISABLED_TEXT,
                };
            }
            if self.is_emergency_stopped() {
                return AppReadiness::NotReady {
                    code: "computer_use_emergency_stopped",
                    next_step: "Stopped computer use. Resume computer use explicitly before making a new request.",
                };
            }
            if self.is_session_locked() {
                return AppReadiness::NotReady {
                    code: "screen_locked",
                    next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
                };
            }
            if !crate::cua::status::serves() {
                return self.readiness_without_server().await;
            }
            if let Some(ready) = self.cached_readiness() {
                #[cfg(target_os = "linux")]
                {
                    // Cells may reuse Ready, but only while the admitted display stays live.
                    if self.linux_display_refusal().is_none() {
                        return ready;
                    }
                }
                #[cfg(not(target_os = "linux"))]
                return ready;
            }
            // Recheck TCC after `READY_FOR` even with a running driver to catch revocation. Resolve
            // or provision the driver before blaming a headless session, but defer session probes
            // until after the gate.
            let start_epoch = self.readiness_epoch();
            let (probe, diagnostic) = self.resolve_probe().await;
            if probe.is_none() && self.boot_launch().is_none() {
                let cause = self.driver_missing_cause();
                if let Some(reason) = diagnostic
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    tracing::warn!(
                        target: "goat2_host::cua::engine",
                        cause = cause.as_str(),
                        diagnostic_reason = reason,
                        "computer use driver resolution failed"
                    );
                }
                return AppReadiness::NotReady {
                    code: crate::cua::driver_setup::DRIVER_MISSING_CODE,
                    next_step: cause.next_step(),
                };
            }
            // Check Linux display, session bus and runtime directory before a probe can hang on an
            // unattended portal prompt.
            #[cfg(target_os = "linux")]
            let display = match self.linux_display_probe().await {
                Ok(display) => display,
                Err(refusal) => return refusal,
            };
            let has_helper = probe.as_ref().and_then(|l| l.helper.as_ref()).is_some();
            let probed_a_launch = probe.is_some();
            let check =
                crate::cua::status::read_waiting(probe, self.is_enabled(), diagnostic, wait);
            #[cfg(target_os = "linux")]
            let probed = Arc::clone(&display).scope(Box::pin(check)).await;
            #[cfg(not(target_os = "linux"))]
            let probed = check.await;
            if probed.check_pending {
                // Record any newer blocking platform preflight even while the driver probe is
                // pending so older healthy preflights cannot commit Ready or clear a stop fence.
                if probed.preflight_block.is_some() || probed.secure_desktop {
                    self.record_blocking_pending_preflight(
                        probed.preflight_seq,
                        probed.preflight_block,
                    );
                } else if wait == crate::cua::status::ProbeWait::Peek
                    && self.has_verified_ready(start_epoch)
                {
                    #[cfg(target_os = "linux")]
                    if self.linux_display_matches_admitted(&display) {
                        return AppReadiness::Ready;
                    }
                    #[cfg(not(target_os = "linux"))]
                    return AppReadiness::Ready;
                }
                return permission_pending();
            }
            let sampled_at = probed.sampled_at.unwrap_or_else(std::time::Instant::now);
            let preflight_seq = probed.preflight_seq;
            let preflight_block = probed.preflight_block;
            let state = probed.permissions.state;
            let ready = self.map_probe_readiness(&state, has_helper, preflight_block);
            let fx = ProbeSideEffects {
                has_helper,
                probed_a_launch,
                preflight_blocked: preflight_block.is_some() && ready != AppReadiness::Ready,
                input_monitoring: probed.input_monitoring,
                grants_missing: grants_missing_for_readiness(&state, has_helper),
            };
            // Commit ordering, invalidation checks, cache update, and synchronous grant/escape-tap
            // updates atomically under one critical section so no concurrent reader observes cached
            // Ready before grants_missing is updated and older observations cannot overwrite newer
            // state.
            #[cfg(target_os = "linux")]
            let commit = self.commit_linux_probe_sample(
                display,
                ready,
                sampled_at,
                preflight_seq,
                start_epoch,
                fx,
            );
            #[cfg(not(target_os = "linux"))]
            let commit = {
                // A failed Windows launch can recover immediately after a restart. Let the next
                // request rejoin the probe slot instead of replaying ten seconds of failure.
                let reuse = !(cfg!(windows)
                    && state == goat2_contracts::ComputerUseReadiness::DriverUnavailable);
                self.commit_probe_sample(sampled_at, preflight_seq, start_epoch, ready, reuse, fx)
            };
            match commit {
                ProbeSampleCommit::PreInvalidation | ProbeSampleCommit::Expired => {
                    if wait == crate::cua::status::ProbeWait::Full && attempt == 0 {
                        continue;
                    }
                    return permission_pending();
                }
                ProbeSampleCommit::Superseded(newer) => {
                    if let Some(fresh) = newer {
                        return fresh;
                    }
                    if wait == crate::cua::status::ProbeWait::Full && attempt == 0 {
                        continue;
                    }
                    return permission_pending();
                }
                ProbeSampleCommit::Accepted {
                    ready: committed,
                    commit_seq,
                    publish_activity,
                    fenced,
                } => {
                    if publish_activity {
                        self.publish_activity();
                    }
                    let is_fenced = fenced || self.is_stop_fenced();
                    if let Some(can_confirm) =
                        should_confirm_recovery_for_ready(&committed, &state, is_fenced)
                        && (!can_confirm
                            || !self
                                .confirm_driver_recovery_if_commit(commit_seq, sampled_at)
                                .await)
                    {
                        if wait == crate::cua::status::ProbeWait::Full
                            && can_confirm
                            && attempt == 0
                        {
                            continue;
                        }
                        if self.is_stop_fenced() {
                            return AppReadiness::NotReady {
                                code: "driver_stop_unconfirmed",
                                next_step: "Observe the desktop or check readiness to confirm recovery before acting again.",
                            };
                        }
                        return permission_pending();
                    }
                    return committed;
                }
            }
        }
        permission_pending()
    }

    /// The answers that need no permission check: computer use off, an emergency stop, a locked
    /// screen, a person using the screen, an unconfirmed driver stop.
    pub(super) fn availability_gate(&self) -> Option<AppAvailabilityDiagnostic> {
        if !self.is_enabled() {
            return Some(unavailable_diagnostic(
                AppAvailabilityReason::DisabledInSettings,
                "computer_use_disabled",
                super::COMPUTER_USE_DISABLED_MESSAGE,
                super::COMPUTER_USE_DISABLED_NEXT_STEP,
            ));
        }
        if let Some(stopped) = self.emergency_stop_state() {
            return Some(unavailable_diagnostic(
                AppAvailabilityReason::EmergencyStopped,
                "computer_use_emergency_stopped",
                stopped.reason,
                "Resume computer use explicitly before making a new request.",
            ));
        }
        if self.is_session_locked() {
            return Some(AppAvailabilityDiagnostic::from_readiness(
                &AppReadiness::NotReady {
                    code: "screen_locked",
                    next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
                },
            ));
        }
        if self.pause().is_paused() {
            return Some(unavailable_diagnostic(
                AppAvailabilityReason::PausedByHumanInput,
                "screen_paused",
                "Paused, you used the screen · Resume",
                "Resume computer use after finishing your screen interaction.",
            ));
        }
        if self.is_stop_fenced() {
            return Some(unavailable_diagnostic(
                AppAvailabilityReason::DriverStopUnconfirmed,
                "driver_stop_unconfirmed",
                "The previous computer use driver stop was not confirmed; follow-up actions are fenced until recovery.",
                "Observe the desktop or check readiness to confirm recovery before acting again.",
            ));
        }
        None
    }
}
