//! What stands between the driver's picture and the agent: the verdict, the redaction and the last stop check.

use super::settings_overlay::CaptureStopMark;
use super::*;
use crate::cua::desktop::frames::bounds_of;
use crate::cua::driver::SizedImage;

/// Only [Self::admit] retains the capture. Dropping it, including on cancellation, keeps the
/// overlay hidden and clears `latest_screenshot` so `cached_zoom` cannot recover refused pixels
/// before a fresh capture.
pub(super) struct UnadmittedCapture<'a> {
    pub(super) inner: &'a mut Inner,
    pub(super) key: &'a (ThreadId, String),
    /// None once the driver is gone: there is nothing to restore.
    pub(super) overlay: Option<CaptureOverlayGuard>,
    pub(super) watch: Option<SecureWatch>,
    /// The cursor session to show again, when the driver draws the cursor itself.
    pub(super) cursor_session: Option<String>,
    pub(super) cursor_synced: Option<(u64, HostCursorConfig)>,
    pub(super) safety_generation: u64,
    pub(super) stop_mark: CaptureStopMark,
    /// Why the overlay stays hidden. Without a reason its own guard treats the capture as cancelled.
    pub(super) refused: Option<&'static str>,
    pub(super) admitted: bool,
}

impl UnadmittedCapture<'_> {
    fn refuse(mut self, reason: &'static str) {
        self.refused = Some(reason);
    }

    fn admit(&mut self) {
        self.admitted = true;
    }
}

impl Drop for UnadmittedCapture<'_> {
    fn drop(&mut self) {
        if self.admitted {
            return;
        }
        match (self.overlay.take(), self.refused) {
            (Some(overlay), Some(reason)) => overlay.suppress(reason),
            (overlay, _) => drop(overlay),
        }
        let Some(bound) = self.inner.bound.get_mut(self.key) else {
            return;
        };
        let (pid, window_id) = (bound.pid, bound.window_id);
        if let Some(shot) = bound.latest_screenshot.take() {
            bound.screenshots.remove(&shot.region_id);
        }
        bound.snapshot_id = None;
        self.inner.forget_window_reads(&self.key.0, pid, window_id);
    }
}

/// The picture with every secure region blacked out. An error names why that could not be proven, and
/// then no picture leaves.
fn redacted_image(
    picture: &SizedImage,
    metadata: &Value,
    value: &Value,
    redact_rects: &[RedactRect],
    basis_unknown: bool,
    basis: Option<Rect>,
) -> Result<Option<AppImage>, &'static str> {
    let mime_type = crate::screen::app_port::APP_IMAGE_MIME_TYPES
        .into_iter()
        .find(|m| *m == picture.mime_type);
    let decoded = mime_type.and_then(|mime| {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(&picture.data_base64)
            .ok()
            .map(|bytes| (mime, bytes))
    });
    let image_ref = value
        .get("imageRef")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if redact_rects.is_empty() && !basis_unknown {
        return Ok(decoded
            .zip(image_ref)
            .map(|((mime_type, bytes), image_ref)| AppImage {
                image_ref,
                mime_type,
                bytes,
            }));
    }
    // Server-side pixel blackout for every secure/password region; fail closed
    // (drop image with structured refusal) on any decode/bounds/encode failure.
    if basis_unknown {
        return Err("window_basis_unknown");
    }
    let (mime_type, raw_bytes) = decoded.ok_or("invalid_image_payload")?;
    let coord_space =
        screenshot_redact_coord_space(metadata, basis).ok_or("missing_window_bounds")?;
    if picture.width == 0 || picture.height == 0 {
        return Err("invalid_image_dimensions");
    }
    let bytes = redact_image_bytes(
        &raw_bytes,
        mime_type,
        redact_rects,
        coord_space,
        Some((picture.width, picture.height)),
        DEFAULT_REDACT_MARGIN_PX,
    )
    .map_err(|err| {
        tracing::warn!(
            target: "goat2_host::cua::engine",
            reason = err.reason_code(),
            "dropping screenshot: server-side pixel redaction failed"
        );
        err.reason_code()
    })?;
    let image_ref = image_ref.ok_or("missing_image_ref")?;
    Ok(Some(AppImage {
        image_ref,
        mime_type,
        bytes,
    }))
}

impl CuaAppEngine {
    pub(super) async fn admit_capture(
        &self,
        outcome: ObserveOutcome,
        mut pending: UnadmittedCapture<'_>,
        read: &WindowRead<'_>,
        shot: &shot_ingest::WindowShot,
    ) -> Result<AppReply, AppError> {
        let ctx = read.ctx;
        let title = observed_title(&outcome);
        let mut value = outcome.value;
        let (active_window_id, basis) =
            self.note_read_window(pending.inner, read, title.as_deref());
        // An ephemeral picture is not kept, so the window it shows is in its own metadata only.
        let shown = value.get("region").and_then(bounds_of).or(basis);
        let (mut redact_rects, mut focused_secure, mut basis_unknown) = value
            .as_object_mut()
            .map(|map| extract_capture_reply_secure_state(map, shown))
            .unwrap_or_default();
        let (bound_rects, bound_focused, bound_basis_unknown) = collect_bound_window_secure_state(
            pending.inner.bound.get(&read.key),
            &pending.inner.secure_fields,
            shown,
        );
        focused_secure |= bound_focused;
        basis_unknown |= bound_basis_unknown;
        for rect in bound_rects {
            push_unique_redact_rect(&mut redact_rects, rect);
        }
        if !redact_rects.is_empty()
            && let Some(map) = value.as_object_mut()
        {
            map.insert("redactRects".into(), json!(redact_rects));
        }
        let watch_saw_secure = pending
            .watch
            .take()
            .is_none_or(|w| w.finish(|| self.is_secure_input_active()));
        // Partial masking requires a focused secure field on an allowed, non-private window,
        // known geometry and rectangles for all secure fields. Any secure-input signal must
        // belong to the bound PID.
        let bundle_id = read.bundle_id.as_deref();
        let window_masked = read.mask_policy.should_mask_window(read.pid, bundle_id);
        let private_title = read.mask_policy.private_mode_enabled
            && title.as_deref().is_some_and(|title| {
                crate::cua::private_mode::is_private_browsing_title(title, bundle_id)
            });
        let secure_owner_matches = !watch_saw_secure
            || self
                .effective_secure_input_owner_pid()
                .is_some_and(|owner_pid| u64::from(owner_pid) == read.pid);
        let partial_secure_allowed = !window_masked
            && !private_title
            && focused_secure
            && !redact_rects.is_empty()
            && !basis_unknown
            && secure_owner_matches;
        let saw_secure = (focused_secure || watch_saw_secure) && !partial_secure_allowed;
        if let Some((reason, error)) = privacy_refusal(evaluate_capture_privacy(
            &read.mask_policy,
            read.pid,
            bundle_id,
            title.as_deref(),
            saw_secure,
        )) {
            pending.refuse(reason);
            return Err(error);
        }
        // Admitted: a window a refused tree read took out of live view comes back.
        if let Some(b) = pending.inner.bound.get(&read.key) {
            self.restore_live_target_if_missing(&ctx.thread, b, title.as_deref());
        }
        let redacted = match outcome.image.as_ref() {
            Some((picture, metadata)) => redacted_image(
                picture,
                metadata,
                &value,
                &redact_rects,
                basis_unknown,
                basis,
            ),
            None => Ok(None),
        };
        let image = match redacted {
            Ok(image) => image,
            Err(reason) => {
                pending.refuse("redaction_failed");
                return Err(redaction_failed_refusal(reason));
            }
        };
        // Last synchronous check before the frame leaves: a stop, lock or turn-off that
        // landed while the driver captured drops it (the gate only checked at entry).
        if let Some((reason, error)) = self.capture_stop_refusal(&pending.stop_mark) {
            pending.refuse(reason);
            return Err(error);
        }
        pending.admit();
        self.restore_after_capture(&mut pending, read).await;
        let inner = &mut *pending.inner;
        let ephemeral =
            crate::cua::desktop::ephemeral_screenshot::requests_ephemeral_screenshot(read.args);
        let bound = inner.bound.get_mut(&read.key);
        let image =
            shot_ingest::deliver(bound, &mut value, image, shot, ephemeral, ctx).map_err(|e| *e)?;
        if !ephemeral {
            inner.keep_newest_screenshot(&read.key);
            self.watch_screenshot_age(inner);
        }
        if image.is_none()
            && let Some(map) = value.as_object_mut()
        {
            map.remove("imageRef");
        }
        self.apply_display_layout_guard(read.args, basis, &mut value)?;
        if ephemeral && let Some(ref img) = image {
            Self::store_ephemeral_frame_locked(inner, &ctx.thread, read.pid, active_window_id, img);
        }
        // A picture without a title says nothing about the window, and the listing may know it is private.
        let named = |title: &&str| !title.trim().is_empty();
        if title
            .as_deref()
            .filter(named)
            .or(read.known_title.as_deref().filter(named))
            .is_some_and(|title| {
                !crate::cua::private_mode::is_private_browsing_title(title, bundle_id)
            })
        {
            inner.admit_window(&read.key);
        }
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image,
        })
    }

    /// Shows the driver's cursor and the overlay again after an admitted picture, unless a person or a
    /// safety stop keeps them hidden.
    async fn restore_after_capture(
        &self,
        pending: &mut UnadmittedCapture<'_>,
        read: &WindowRead<'_>,
    ) {
        if let Some(reason) = self.capture_restore_blocker(pending.safety_generation) {
            if let Some(overlay) = pending.overlay.take() {
                overlay.suppress(reason);
            }
            return;
        }
        let session = pending.cursor_session.take();
        if let Some(session) = session
            && let Some(driver) = pending.inner.driver.as_ref()
            && !driver.helper_owns_overlay()
            && self.cursor_config().effective_enabled()
        {
            let restored = restore_driver_cursor_for(driver, &session).await;
            if restored.transport_lost || connection_lost(pending.inner) {
                if let Some(overlay) = pending.overlay.take() {
                    overlay.disarm_without_restore();
                }
                self.handle_driver_drop_locked(pending.inner).await;
                return;
            }
            if restored.session_dead {
                self.recover_ended_session(pending.inner, read.ctx).await;
            } else if restored.restore_ok
                && let Some(synced) = pending.cursor_synced.take()
                && synced.0 == pending.inner.generation
                && synced.1 == self.cursor_config()
            {
                pending.inner.cursor_synced = Some(synced);
            }
        }
        let Some(overlay) = pending.overlay.take() else {
            return;
        };
        let Some(driver) = pending.inner.driver.as_ref() else {
            overlay.disarm_without_restore();
            return;
        };
        if !overlay.finish_and_send(|| self.cursor_config(), driver) {
            self.show_thinking_overlay(driver, read);
        }
    }
}
