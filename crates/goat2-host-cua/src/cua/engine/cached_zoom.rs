//! A close-up cut from the driver's cached capture of a window.

use super::*;
use crate::cua::desktop::shot_delivery::capture_rect;

impl CuaAppEngine {
    /// Opt-in `0.73.1-goat.2` cached zoom path (`zoom` with `cached_zoom: true`).
    ///
    /// Fails closed with `screenshot_required` (`Effect::NotSent`) if the bound window has no
    /// screenshot at the current `connection_generation` or if the driver reports cache eviction /
    /// resize, without ever substituting a stale frame.
    pub(super) async fn cached_zoom(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Map<String, Value>,
        generation: u64,
    ) -> Result<AppReply, AppError> {
        let key = Self::bound_key(ctx).ok_or_else(|| {
            not_sent(
                "stale_reference",
                "The target is not bound on this host.",
                "Bind the window again with screen.app(...).",
            )
        })?;
        let (pid, window_id, bundle_id, source_snapshot_id, shot_basis, fresh_frame) = {
            let Some(bound) = inner.bound.get(&key) else {
                return Err(not_sent(
                    "stale_reference",
                    "The target is not bound on this host.",
                    "Bind the window again with screen.app(...).",
                ));
            };
            let fresh =
                bound.connection_generation == generation && bound.latest_screenshot.is_some();
            let shot_basis = bound
                .latest_screenshot
                .as_ref()
                .map(|s| s.basis)
                .or(bound.window_bounds)
                .or(bound.frames_basis);
            (
                bound.pid,
                bound.window_id,
                bound.bundle_id.clone(),
                bound.snapshot_id.clone(),
                shot_basis,
                fresh,
            )
        };
        let mask_policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env())
            .with_allowed_pids(u32::try_from(pid).ok());
        let (bound_secure_rects, bound_focused_secure, bound_basis_unknown) =
            collect_bound_window_secure_state(
                inner.bound.get(&key),
                &inner.secure_fields,
                shot_basis,
            );
        match evaluate_capture_privacy(
            &mask_policy,
            pid,
            bundle_id.as_deref(),
            None,
            bound_focused_secure || self.is_secure_input_active(),
        ) {
            CapturePrivacyVerdict::Allowed => {}
            CapturePrivacyVerdict::Refused {
                code: "appNotApproved",
                ..
            } => {
                inner.forget_window_screenshots(&ctx.thread, pid, window_id);
                self.suppress_overlay_for_privacy("app_excluded");
                return Err(not_sent(
                    "app_excluded",
                    "This window is excluded from screen capture by privacy mask policy.",
                    "Capture only approved, non-excluded application windows.",
                ));
            }
            CapturePrivacyVerdict::Refused { .. } => {
                inner.forget_window_screenshots(&ctx.thread, pid, window_id);
                self.suppress_overlay_for_privacy("secure_input");
                return Err(secure_refusal());
            }
        }
        if !bound_secure_rects.is_empty() || bound_basis_unknown {
            // Driver's cached backing frame is unredacted; refuse cached_zoom fail-closed rather
            // than returning an unredacted crop over a window containing secure fields.
            inner.forget_window_screenshots(&ctx.thread, pid, window_id);
            return Err(redaction_failed_refusal("cached_zoom_secure_window"));
        }
        if !fresh_frame {
            return Err(not_sent(
                "screenshot_required",
                "Screenshot required",
                "No cached backing frame matches this window; take a fresh screenshot before zooming or acting on pixels.",
            ));
        }
        let region_coords = if let Some(region) = args.get("region").and_then(Value::as_object) {
            let x = region.get("x").and_then(Value::as_f64);
            let y = region.get("y").and_then(Value::as_f64);
            let w = region
                .get("w")
                .or_else(|| region.get("width"))
                .and_then(Value::as_f64);
            let h = region
                .get("h")
                .or_else(|| region.get("height"))
                .and_then(Value::as_f64);
            match (x, y, w, h) {
                (Some(x), Some(y), Some(w), Some(h))
                    if x.is_finite()
                        && y.is_finite()
                        && w.is_finite()
                        && h.is_finite()
                        && w > 0.0
                        && h > 0.0 =>
                {
                    Some((x, y, x + w, y + h))
                }
                _ => None,
            }
        } else {
            let x1 = args.get("x1").and_then(Value::as_f64);
            let y1 = args.get("y1").and_then(Value::as_f64);
            let x2 = args.get("x2").and_then(Value::as_f64);
            let y2 = args.get("y2").and_then(Value::as_f64);
            match (x1, y1, x2, y2) {
                (Some(x1), Some(y1), Some(x2), Some(y2))
                    if x1.is_finite()
                        && y1.is_finite()
                        && x2.is_finite()
                        && y2.is_finite()
                        && x2 > x1
                        && y2 > y1 =>
                {
                    Some((x1, y1, x2, y2))
                }
                _ => None,
            }
        };
        let Some((x1, y1, x2, y2)) = region_coords else {
            return Err(not_sent(
                "invalid_argument",
                "cached_zoom requires finite x1/y1/x2/y2 (or region {x, y, w, h}).",
                "Pass a valid crop rectangle with cached_zoom: true.",
            ));
        };
        // The rectangle was read off the delivered picture; the driver cuts its own capture.
        let (x1, y1, x2, y2) = match inner.bound.get(&key) {
            Some(bound) => capture_rect(bound, (x1, y1, x2, y2)).map_err(|e| app_error(&e))?,
            None => (x1, y1, x2, y2),
        };
        let mut zoom_args = json!({
            "pid": pid,
            "window_id": window_id,
            "x1": x1,
            "y1": y1,
            "x2": x2,
            "y2": y2,
            "cached_zoom": true,
        });
        if let (Some(map), Some(snap)) = (zoom_args.as_object_mut(), source_snapshot_id) {
            map.insert("source_snapshot_id".into(), json!(snap));
        }
        let session = host_cursor_session_for_generation(inner.generation);
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        let forwarded = with_cursor_session_for(zoom_args, &session);
        let mut reply = driver
            .call_envelope("zoom", forwarded.clone(), ctx.deadline)
            .await;
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(
                    inner,
                    &reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver
                .call_envelope("zoom", forwarded.clone(), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
            Self::record_driver_call_outcome(inner, &reply.envelope);
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(error) = driver_error(&reply.envelope, Some("zoom"), Some(&forwarded)) {
            return Err(app_error(&error));
        }
        let mut value = driver_value(&reply.envelope)
            .cloned()
            .unwrap_or_else(|| json!({}));
        let image = reply.images.first().and_then(|picture| {
            let mime_type = crate::screen::app_port::APP_IMAGE_MIME_TYPES
                .into_iter()
                .find(|m| *m == picture.mime_type)?;
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&picture.data_base64)
                .ok()?;
            let image_ref = format!("zoom-{}-{}", ctx.cell_id, ctx.call_id);
            if let Some(map) = value.as_object_mut() {
                map.insert("imageRef".into(), json!(image_ref));
                map.insert("cached_zoom".into(), json!(true));
                map.insert("clickable".into(), json!(false));
            }
            Some(AppImage {
                image_ref,
                mime_type,
                bytes,
            })
        });
        if image.is_some()
            && let Some(bound) = inner.bound.get_mut(&key)
        {
            bound.latest_not_clickable = true;
        }
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image,
        })
    }
}
