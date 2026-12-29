//! Takes the picture: every cursor of ours is confirmed hidden first, and what the driver answers with stays
//! refused until [super::admit] has judged it.

use super::admit::UnadmittedCapture;
use super::*;
use crate::cua::cursor_sync::CursorCaptureError;

impl CuaAppEngine {
    /// Hides the native overlay and waits until the helper says so.
    async fn hide_overlay_for_capture(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
    ) -> Result<CaptureOverlayGuard, AppError> {
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        // Confirm BOTH the native helper fd 3 overlay (v1 ComputerUseCaptureHide.ts:8-31;
        // ScreenCaptureKit ignores window sharing flags) and the driver cursor are hidden
        // BEFORE every screenshot. Enqueue the fd 3 capture hide while holding
        // `overlay_bridge` so no concurrent settings redraw or phase event can overtake it.
        let (mut capture_guard, hide_wait, hide_cmd) = CaptureOverlayGuard::enter_and_enqueue(
            self.overlay_bridge.clone(),
            self.active_kill.clone(),
            self.capture_cancel_dirty.clone(),
            driver,
        );
        let configured_hide_timeout = *self
            .overlay_hide_ack_timeout
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let hide_timeout = configured_hide_timeout.min(
            ctx.deadline
                .saturating_duration_since(tokio::time::Instant::now()),
        );
        let mut hide_outcome = hide_wait.wait(hide_timeout).await;
        if !matches!(
            hide_outcome,
            OverlayHideOutcome::NoChannel | OverlayHideOutcome::Confirmed
        ) {
            if !matches!(hide_outcome, OverlayHideOutcome::ChannelClosed) {
                let retry_timeout = configured_hide_timeout.min(
                    ctx.deadline
                        .saturating_duration_since(tokio::time::Instant::now()),
                );
                if !retry_timeout.is_zero() {
                    hide_outcome = driver.send_overlay_and_wait(hide_cmd, retry_timeout).await;
                }
            }
            if !matches!(
                hide_outcome,
                OverlayHideOutcome::NoChannel | OverlayHideOutcome::Confirmed
            ) {
                capture_guard.abort_hide_unconfirmed();
                tracing::warn!(
                    target: "goat2_host::cua::engine",
                    outcome = ?hide_outcome,
                    "refusing screenshot capture: native helper overlay hide was not confirmed"
                );
                if matches!(hide_outcome, OverlayHideOutcome::ChannelClosed)
                    || connection_lost(inner)
                {
                    self.handle_driver_drop_locked(inner).await;
                }
                return Err(crate::cua::cursor_sync::cursor_hide_unconfirmed_error());
            }
        }
        capture_guard.mark_hide_confirmed();
        Ok(capture_guard)
    }

    /// The driver did not confirm that its own cursor is hidden, so no picture is asked for.
    async fn cursor_stayed_visible(
        &self,
        inner: &mut Inner,
        read: &WindowRead<'_>,
        overlay: CaptureOverlayGuard,
        watch: SecureWatch,
        hide: CursorCaptureError,
    ) -> AppError {
        inner.cursor_synced = None;
        let _ = watch.finish(|| self.is_secure_input_active());
        let mark_dirty = || {
            self.capture_cancel_dirty
                .store(true, std::sync::atomic::Ordering::SeqCst);
        };
        if hide.transport_lost || connection_lost(inner) {
            overlay.suppress("capture_error");
            self.handle_driver_drop_locked(inner).await;
            if inner.unconfirmed_stop_fence {
                mark_dirty();
            }
        } else if read.optional {
            overlay.suppress("capture_error");
        } else if hide.session_dead {
            overlay.suppress("capture_error");
            self.recover_ended_session(inner, read.ctx).await;
        } else {
            mark_dirty();
            overlay.suppress("capture_error");
        }
        hide.error
    }

    /// The cursor call was answered with an ended session.
    pub(super) async fn recover_ended_session(&self, inner: &mut Inner, ctx: &AppCallCtx) {
        let dead_env = json!({
            "result": {
                "isError": true,
                "structuredContent": {"code": "session_ended"}
            }
        });
        let _ = self
            .recover_dead_session_locked(inner, &dead_env, Some(&ctx.thread), ctx.deadline)
            .await;
    }

    pub(super) async fn capture_window<'a>(
        &self,
        inner: &'a mut Inner,
        read: &'a WindowRead<'_>,
        watch: SecureWatch,
    ) -> Result<(ObserveOutcome, UnadmittedCapture<'a>), AppError> {
        let ctx = read.ctx;
        let safety_generation = self.pause().safety_generation();
        let stop_mark = self.capture_stop_mark();
        let target_id = self.bind_overlay_target(
            ctx,
            read.window_id,
            read.pid,
            &read.app,
            inner.bound.get(&read.key),
        );
        let mut overlay = self.hide_overlay_for_capture(inner, ctx).await?;
        // Paused only once the helper confirmed the hide, so a refused capture leaves the
        // agent cursor where it was.
        self.pause_cursor_target_by_key(&read.key, CursorHideReason::Capture);
        overlay.mark_capture_started();
        let session = host_cursor_session_for_generation(read.generation);
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        let helper_owns_overlay = driver.helper_owns_overlay();
        let hide_state = match confirm_cursor_hidden_for(driver, &session, ctx.deadline).await {
            Ok(state) => state,
            Err(hide) => {
                return Err(self
                    .cursor_stayed_visible(inner, read, overlay, watch, hide)
                    .await);
            }
        };
        // Invalidate `cursor_synced` the moment the driver cursor is confirmed hidden on the
        // driver-owned cursor path so any early return (error, privacy refusal, redaction
        // failure, safety blocker, or task cancellation) never leaves a stale cache entry
        // pretending the driver cursor is enabled. When the helper owns the overlay (fd 3),
        // the driver's native cursor is already synced disabled and `CaptureOverlayGuard`
        // owns the overlay lifecycle.
        let mut cursor_synced = None;
        let mut cursor_session = None;
        if hide_state == CursorHideConfirmation::Hidden && !helper_owns_overlay {
            cursor_synced = inner.cursor_synced.take();
            cursor_session = Some(session.clone());
        }
        let Some((driver, bound, mut deps)) = read.parts(inner) else {
            return Err(Self::driver_unavailable_error());
        };
        let mut via = ObserveVia::new(self, driver, session);
        via.revives = !read.optional;
        let captured = run_observe(&via, &mut deps, bound, &read.call, read.args).await;
        let evicted = captured.as_ref().is_err_and(|error| error.evict_target);
        if evicted {
            deps.observations.evict_target(&read.key.1);
        }
        let (timed_out, settled, session_revived, session_dead_unrevived) = via.snapshot();
        ObserveVia::apply_stats(inner, timed_out && !read.optional, settled);
        if session_revived {
            inner.session_recycle_pending = false;
            inner.cursor_synced = None;
            cursor_synced = None;
        }
        let error = match captured {
            Ok(outcome) => {
                let mut pending = UnadmittedCapture {
                    inner,
                    key: &read.key,
                    overlay: Some(overlay),
                    watch: Some(watch),
                    cursor_session,
                    cursor_synced,
                    safety_generation,
                    stop_mark,
                    refused: None,
                    admitted: false,
                };
                // Otherwise the restore waits for the verdict, the redaction and the stop check.
                if connection_lost(pending.inner) {
                    if let Some(overlay) = pending.overlay.take() {
                        overlay.disarm_without_restore();
                    }
                    pending.cursor_session = None;
                    self.handle_driver_drop_locked(pending.inner).await;
                }
                return Ok((outcome, pending));
            }
            Err(error) => app_error(&error.error),
        };
        let _ = watch.finish(|| self.is_secure_input_active());
        if evicted {
            self.drop_evicted_window(inner, read);
            self.unbind_evicted_overlay(read, &target_id);
        }
        if connection_lost(inner) {
            overlay.suppress("capture_error");
            self.handle_driver_drop_locked(inner).await;
            if inner.unconfirmed_stop_fence {
                self.capture_cancel_dirty
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
        } else if session_dead_unrevived && !read.optional {
            overlay.suppress("capture_error");
            let _ = self
                .apply_unrevived_session_dead_locked(inner, Some(&ctx.thread))
                .await;
        } else {
            // Capture errored before evaluate_capture_privacy returned Allowed;
            // never resurrect the overlay or driver cursor, and mark the driver dirty
            // when the capture outcome may still be unsettled so the next call
            // recycles it.
            if !evicted && !read.optional {
                self.capture_cancel_dirty
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
            overlay.suppress("capture_error");
        }
        Err(error)
    }
}
