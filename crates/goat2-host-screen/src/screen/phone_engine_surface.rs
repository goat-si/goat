//! Fail-closed `phone.openUrl` and `phone.clipboard` handlers for [`Goat2PhoneEngine`].

use goat2_phone::{ClipboardAction, ClipboardCapabilityScope, validate_open_url};

use super::*;

pub(super) fn is_cache_evicting_refusal(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            "hard_denied_app"
                | "blocked_bundle"
                | "device_locked"
                | "device_lock_state_unknown"
                | "privacy_curtain_active"
                | "secure_screen_detected"
                | "secure_screen_active"
                | "secure_element_blocked"
                | "sensitive_window_visible"
                | "recents_sensitive_preview"
                | "sensitive_notification_shade"
                | "secure_overlay_detected"
                | "protected_surface"
                | "emergency_stopped"
                | "control_paused"
                | "device_paused"
                | "foreground_changed"
                | "screen_context_mismatch"
                | "wait_auth_pending"
                | "app_switched"
        )
    )
}

/// How a swipe moves: duration, motion and edge. A batch reads it before its first step.
pub(super) fn swipe_style(args: &Value) -> Result<(u64, SwipeMotion, DigitizerEdge), PhoneError> {
    let given = |key: &str| args.get(key).filter(|v| !v.is_null());
    let duration_ms = match given("durationMs") {
        None => 250,
        Some(ms) => ms
            .as_u64()
            .filter(|ms| *ms > 0)
            .ok_or_else(|| invalid_arg("swipe durationMs must be a positive whole number."))?,
    };
    let motion = match given("motion").map(Value::as_str) {
        None | Some(Some("flick")) => SwipeMotion::Flick,
        Some(Some("place")) => SwipeMotion::Place,
        Some(_) => return Err(invalid_arg("swipe motion must be 'flick' or 'place'.")),
    };
    let edge = match given("edge").map(Value::as_str) {
        None | Some(Some("none")) => DigitizerEdge::None,
        Some(Some("top")) => DigitizerEdge::Top,
        Some(Some("bottom")) => DigitizerEdge::Bottom,
        Some(Some("left")) => DigitizerEdge::Left,
        Some(Some("right")) => DigitizerEdge::Right,
        Some(_) => {
            return Err(invalid_arg(
                "swipe edge must be none, top, bottom, left, or right.",
            ));
        }
    };
    Ok((duration_ms, motion, edge))
}

impl Goat2PhoneEngine {
    /// Propagates a host-side device pause by revoking control and pausing `device_id`.
    ///
    /// Never triggers unsolicited sidecar provisioning or spawning when no sidecar is active.
    pub async fn sync_device_paused(&self, device_id: &str) {
        self.screenshot_cache.evict_device(device_id);
        let has_local = self.adapter.has_local_device(device_id).await;
        let has_sidecar = self.adapter.has_active_sidecar().await;
        // Upgrade any existing engine/sidecar pause provenance (e.g. SidecarTransition ->
        // Operator) or record operator pause on an active local/sidecar engine without
        // fabricating a phantom stop latch for an idle device managed externally.
        if has_local || has_sidecar || self.adapter.is_device_stopped(device_id) {
            self.adapter.record_operator_pause(device_id);
        }
        if !has_local && !has_sidecar {
            return;
        }
        let _ = self.adapter.revoke_control(device_id).await;
        let _ = self.adapter.pause(device_id).await;
    }

    /// Propagates a host-side read-only / control-disabled toggle by revoking control.
    ///
    /// Never triggers unsolicited sidecar provisioning or spawning when no sidecar is active.
    pub async fn sync_device_control_disabled(&self, device_id: &str) {
        self.screenshot_cache.evict_device(device_id);
        if !self.adapter.has_local_device(device_id).await
            && !self.adapter.has_active_sidecar().await
        {
            return;
        }
        let _ = self.adapter.revoke_control(device_id).await;
    }

    /// Propagates host device-support disable or shutdown by emergency-stopping all devices.
    pub async fn sync_host_disabled_or_shutdown(&self) {
        self.screenshot_cache.evict_all();
        let _ = self.adapter.emergency_stop_all().await;
    }

    /// Propagates a host-side device resume by clearing pause/curtain state for `device_id`
    /// without starting an unsolicited sidecar when none is active.
    pub async fn sync_device_resumed(&self, device_id: &str) {
        let _ = self.adapter.resume_device_best_effort(device_id).await;
    }

    /// Clears only ephemeral transition pause state for an emulator/simulator after teardown
    /// (#6793), never overriding operator pause, human takeover, or emergency stop.
    pub async fn sync_clear_ephemeral_pause(&self, device_id: &str) {
        self.screenshot_cache.evict_device(device_id);
        let _ = self
            .adapter
            .clear_ephemeral_pause(device_id, &|| self.is_person_active(device_id))
            .await;
    }

    /// Propagates a host-side global emergency-stop resume across all managed phone devices.
    pub async fn sync_resume_all(&self) -> Value {
        match self.adapter.resume_all().await {
            Ok(resumed_devices) => json!({
                "resumed": true,
                "resumedDevices": resumed_devices,
            }),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "phone resume_all completed with partial failure"
                );
                json!({
                    "resumed": false,
                })
            }
        }
    }

    pub(super) async fn handle_open_url(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let raw_url = match args.get("url").or_else(|| args.get("href")) {
            Some(Value::String(s)) => s.clone(),
            _ => {
                return Err(invalid_arg("phone.openUrl requires a nonempty URL string."));
            }
        };
        let url_policy = self.adapter.url_policy();
        let validated =
            validate_open_url(&raw_url, &url_policy).map_err(|err| refusal(err.code()))?;
        let target_bundle_id = match args
            .get("targetBundleId")
            .or_else(|| args.get("target_bundle_id"))
        {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() || trimmed.len() > 256 {
                    return Err(invalid_arg(
                        "phone.openUrl targetBundleId must be 1..=256 characters.",
                    ));
                }
                Some(trimmed.to_owned())
            }
            Some(_) => {
                return Err(invalid_arg(
                    "phone.openUrl targetBundleId must be a string.",
                ));
            }
        };
        if let Some(bundle) = target_bundle_id.as_deref()
            && self.adapter.is_protected_app(bundle)
        {
            self.screenshot_cache.evict_device(&binding.device_id);
            return Err(refusal("hard_denied_app"));
        }
        let wait = self.parse_url_wait(args)?;
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::OpenUrl {
                    url: validated.normalized,
                    target_bundle_id,
                },
            )
            .await;
        if receipt.verdict == CommandVerdict::Confirmed
            || is_cache_evicting_refusal(receipt.error_code.as_deref())
        {
            self.screenshot_cache.evict_device(&binding.device_id);
        }
        let mut reply = map_receipt(receipt, true)?;
        if let Some((package, timeout_ms)) = wait
            && reply.effect != Effect::Unknown
        {
            let waited = self
                .wait_for_opened_app(ctx, binding, &package, timeout_ms)
                .await;
            if let Some(fields) = reply.value.as_object_mut() {
                fields.insert("waited".into(), waited);
            }
        }
        Ok(reply)
    }

    pub(super) async fn handle_clipboard(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let action = match args.get("action").and_then(Value::as_str) {
            Some("read") => ClipboardAction::Read,
            Some("write") => ClipboardAction::Write,
            _ => {
                return Err(invalid_arg(
                    "phone.clipboard requires action 'read' or 'write'.",
                ));
            }
        };
        let text = match (action, args.get("text")) {
            (ClipboardAction::Read, None | Some(Value::Null)) => None,
            (ClipboardAction::Read, Some(_)) => {
                return Err(invalid_arg("phone.clipboard read does not accept text."));
            }
            (ClipboardAction::Write, Some(Value::String(s))) => {
                if s.len() > goat2_phone::MAX_CLIPBOARD_BYTES || s.contains('\0') {
                    return Err(invalid_arg(
                        "phone.clipboard write text exceeds size limit or contains NUL.",
                    ));
                }
                if let Err(err) = crate::secrets::refuse_vault_fill_marker(s) {
                    return Err(PhoneError::new(
                        err.code,
                        crate::secrets::FILL_MARKER_ERROR_MESSAGE,
                        Effect::NotSent,
                    )
                    .with_next_step(err.guidance));
                }
                Some(s.clone())
            }
            (ClipboardAction::Write, _) => {
                return Err(invalid_arg("phone.clipboard write requires a text string."));
            }
        };
        let scope = match args.get("scope") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) => Some(match raw.trim() {
                "none" => ClipboardCapabilityScope::None,
                "read_only" => ClipboardCapabilityScope::ReadOnly,
                "write_only" => ClipboardCapabilityScope::WriteOnly,
                "read_write" => ClipboardCapabilityScope::ReadWrite,
                _ => {
                    return Err(invalid_arg(
                        "phone.clipboard scope must be 'none', 'read_only', 'write_only', or 'read_write'.",
                    ));
                }
            }),
            Some(_) => {
                return Err(invalid_arg("phone.clipboard scope must be a string."));
            }
        };
        self.require_collab(&binding.device_id)?;
        if matches!(action, ClipboardAction::Write) {
            self.require_mutation(&ctx.thread, &binding.device_id)
                .await?;
        }
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::Clipboard {
                    action,
                    text,
                    scope,
                },
            )
            .await;
        if receipt.verdict != CommandVerdict::Confirmed
            && is_cache_evicting_refusal(receipt.error_code.as_deref())
        {
            self.screenshot_cache.evict_device(&binding.device_id);
        }
        map_receipt(receipt, matches!(action, ClipboardAction::Write))
    }

    pub(super) async fn handle_swipe(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let raw_start_x = args
            .get("startX")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric startX."))?;
        let raw_start_y = args
            .get("startY")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric startY."))?;
        let raw_end_x = args
            .get("endX")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric endX."))?;
        let raw_end_y = args
            .get("endY")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric endY."))?;
        let (start_x, start_y) =
            self.diagnostics
                .resolve_point(&binding.device_id, args, raw_start_x, raw_start_y)?;
        let (end_x, end_y) =
            self.diagnostics
                .resolve_point(&binding.device_id, args, raw_end_x, raw_end_y)?;
        let (duration_ms, motion, edge) = swipe_style(args)?;
        let receipt = self
            .adapter
            .agent_swipe(
                Self::command_target(binding),
                SwipeRequest {
                    start_x,
                    start_y,
                    end_x,
                    end_y,
                    duration_ms,
                    motion,
                    edge,
                },
            )
            .await;
        map_receipt(receipt, true)
    }
}
