//! PRD Part 90 Wave 90-B wiring on [CuaAppEngine]:
//! - G-06 Live Window-Stack Safety (`check_desktop_target_safe`) with injectable `LiveWindowStackProbe`
//! - H-08 Cross-OS `<= 32` UTF-16 Echo-Paced Chunked Typing & PID Refcount Delayed AX Release

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::*;
use crate::cua::desktop::ax_refcount::{AxPidLeaseGuard, AxPidPoolStats};
use crate::cua::desktop::ax_text::is_secure_ax_role_or_subrole;
use crate::cua::desktop::chunked_typing::{
    MAX_TYPING_CHUNKS, MAX_UTF16_CHUNK_UNITS, needs_chunked_typing, split_utf16_chunks,
};
use crate::cua::desktop::window_stack::{
    DesktopTargetSafetyOutcome, LiveWindowStackProbe, WindowStackProbeResult, WindowStackTarget,
    check_desktop_target_safe, check_target_baseline_safe, resolve_screen_points_for_input,
};
use crate::cua::pid_ownership::inspect_live_pid;

/// Default inter-chunk pacing duration for multi-chunk `type_text` dispatch (0ms in tests when overridden).
const DEFAULT_INTER_CHUNK_PACE: Duration = Duration::from_millis(8);

impl CuaAppEngine {
    /// Replaces the live window-stack safety probe (used by deterministic integration tests).
    pub fn set_window_stack_probe(&self, probe: Arc<dyn LiveWindowStackProbe>) {
        *self
            .window_stack_probe
            .write()
            .unwrap_or_else(|e| e.into_inner()) = probe;
    }

    /// Returns current PID-refcounted AX lease pool statistics.
    pub fn ax_pid_pool_stats(&self) -> AxPidPoolStats {
        self.ax_pid_leases.stats()
    }

    /// Acquires a scoped PID-refcounted AX lease guard for `pid` (reusing warm entries during
    /// rapid consecutive CUA steps and delaying release cleanly once idle).
    pub(super) fn acquire_ax_pid_lease(&self, pid: u64) -> Option<AxPidLeaseGuard> {
        let pid32 = u32::try_from(pid).ok().filter(|&p| p > 1)?;
        let identity = inspect_live_pid(pid32);
        Some(self.ax_pid_leases.acquire(pid32, identity))
    }

    /// Runs G-06 fail-closed live window-stack safety verification (`checkDesktopTargetSafe`)
    /// before dispatching any desktop input or chunk. Never leaks peer or excluded window titles,
    /// bundle IDs, or foreign PIDs in errors or logs.
    #[allow(
        clippy::result_large_err,
        reason = "engine methods return AppError directly for consistency across CuaAppEngine"
    )]
    pub(super) fn check_live_window_stack_locked(
        &self,
        inner: &Inner,
        key: &(ThreadId, String),
        tool: &str,
        forwarded: &Value,
        window_point: Option<(f64, f64)>,
    ) -> Result<(), AppError> {
        let Some(bound) = inner.bound.get(key) else {
            return Ok(());
        };
        let Ok(pid32) = u32::try_from(bound.pid) else {
            return Err(not_sent(
                "window_stack_unverified",
                "Target process ID is out of range; nothing was sent.",
                "Bind the window again before acting.",
            ));
        };
        let target_pid_alive = {
            #[cfg(target_os = "macos")]
            {
                inspect_live_pid(pid32).is_some()
            }
            #[cfg(not(target_os = "macos"))]
            {
                true
            }
        };
        let target = WindowStackTarget {
            pid: pid32,
            window_id: bound.window_id,
            bundle_id: bound
                .bundle_id
                .clone()
                .or_else(|| Some(bound.app_id.clone())),
            private_mode_enabled: is_private_mode_enabled_from_env(),
            secure_input_active: self.is_secure_input_active(),
            // Keep fail-closed on unreadable browser titles until helper-side per-input
            // `checkDesktopTargetSafe` is wired in the dispatch path.
            helper_verifies_private_titles: false,
            overlay_pid: inner
                .driver
                .as_ref()
                .and_then(|d| d.helper())
                .map(|h| h.pid),
            target_pid_alive,
        };
        let probe = self
            .window_stack_probe
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let outcome = match probe.snapshot() {
            WindowStackProbeResult::Live(live_windows) => {
                let empty = Map::new();
                let fwd_map = forwarded.as_object().unwrap_or(&empty);
                let screenshot_pixels = bound
                    .latest_screenshot
                    .as_ref()
                    .filter(|s| s.pixel_width > 0.0 && s.pixel_height > 0.0)
                    .map(|s| (s.pixel_width, s.pixel_height));
                let (delivery_mode, points) = resolve_screen_points_for_input(
                    tool,
                    fwd_map,
                    window_point,
                    bound.window_bounds.or(bound.frames_basis),
                    screenshot_pixels,
                );
                check_desktop_target_safe(&target, delivery_mode, &live_windows, &points, &[])
            }
            WindowStackProbeResult::PlatformDriverOwned => check_target_baseline_safe(&target),
            WindowStackProbeResult::ProbeFailed => {
                return Err(not_sent(
                    "window_stack_unverified",
                    "Live window stack probe failed; desktop input was refused before dispatch.",
                    "Verify Desktop access and observe the window again before retrying.",
                ));
            }
            #[cfg(test)]
            WindowStackProbeResult::TestPassthrough => check_target_baseline_safe(&target),
        };
        match outcome {
            DesktopTargetSafetyOutcome::Safe => Ok(()),
            DesktopTargetSafetyOutcome::Unsafe(refusal) => {
                tracing::warn!(
                    target: "goat2_host::cua::window_stack",
                    code = refusal.code,
                    detail = refusal.detail,
                    occluder_excluded_or_private = refusal
                        .redacted_occluder
                        .as_ref()
                        .map(|o| o.is_excluded_or_private),
                    occluder_layer = refusal.redacted_occluder.as_ref().map(|o| o.layer),
                    "refused desktop input on live window-stack safety gate"
                );
                let token = SafeRefusalCode::parse_or_unknown(refusal.detail);
                Err(
                    AppError::new(refusal.code, refusal.message, Effect::NotSent)
                        .with_next_step(refusal.next_step)
                        .with_raw_code(token.clone())
                        .with_detail(token),
                )
            }
        }
    }

    /// Dispatches multi-chunk (`> 32` UTF-16 code units) `type_text` via H-08 surrogate-safe
    /// chunking with per-chunk live window-stack re-verification and echo pacing.
    ///
    /// Guarantees:
    /// - Refuses immediately (`Effect::NotSent`) if `secure_input` or target element is secure.
    /// - Splits strictly on `char` boundaries (`<= 32` UTF-16 units; never splits surrogate pairs).
    /// - Sends `replace: true` ONLY on chunk 0 (strips `replace` on chunks `1..`).
    /// - Re-verifies safety gate (`check_live_window_stack_locked` inside `send_input_raw`),
    ///   emergency stop, pause, and deadline BEFORE every chunk.
    /// - Retries chunk 0 ONLY on proven `NotSent` stale-element refusal; NEVER retries an uncertain
    ///   chunk or continues after any failure once chunk 0 has landed (`Effect::Unknown`,
    ///   `type_text_incomplete`).
    #[allow(
        clippy::too_many_arguments,
        clippy::type_complexity,
        reason = "mirrors send_input_with_stale_recovery_locked to keep engine/input.rs untouched under ratchet cap"
    )]
    pub(super) async fn dispatch_chunked_type_text_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        bound_pid: u64,
        bound_window_id: u64,
        forwarded: Map<String, Value>,
        app: &str,
        window_point: Option<(f64, f64)>,
        stale_fingerprint: Option<&crate::cua::desktop::element_recovery::ElementFingerprint>,
        normalized_args: &Map<String, Value>,
        args_map: &Map<String, Value>,
        forwarding_opts: &crate::cua::desktop::bound::InputForwardingOptions,
        foreground_granted: bool,
        active_foreground_lease: bool,
        driver_version: &str,
    ) -> Result<(InputDispatch, Option<&'static str>, Option<String>), AppError> {
        let Some(full_text) = forwarded
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return Err(not_sent(
                "invalid_argument",
                "type_text requires a string text argument.",
                "Pass a valid string to type_text.",
            ));
        };
        debug_assert!(needs_chunked_typing(&full_text, MAX_UTF16_CHUNK_UNITS));

        // Refuse secure fields / secure input before chunk 0.
        if self.is_secure_input_active() {
            return Err(secure_refusal());
        }
        if let Some(tok) = forwarded.get("element_token").and_then(Value::as_str)
            && let Some(bound) = inner.bound.get(key)
            && let Some(guard) = bound.elements_by_token.as_ref().and_then(|m| m.get(tok))
            && is_secure_ax_role_or_subrole(&guard.role, Some(guard.subrole.as_str()))
        {
            return Err(secure_refusal());
        }

        let chunks: Vec<String> = split_utf16_chunks(&full_text, MAX_UTF16_CHUNK_UNITS)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if chunks.len() > MAX_TYPING_CHUNKS {
            return Err(not_sent(
                "invalid_argument",
                "type_text payload exceeds the maximum bounded chunk count; nothing was sent.",
                "Split the text into smaller calls or use set_value for large text payloads.",
            ));
        }
        let chunks_total = chunks.len();
        let _ax_lease = self.acquire_ax_pid_lease(bound_pid);

        let mut base_fwd = forwarded;
        let mut recovered_tag: Option<&'static str> = None;
        let mut recovered_token: Option<String> = None;
        let mut last_envelope: Option<Value> = None;

        for (idx, chunk) in chunks.iter().enumerate() {
            if self.is_emergency_stopped() {
                if idx == 0 {
                    return Err(Self::emergency_stopped_error());
                }
                return Err(AppError::new(
                    "type_text_incomplete",
                    "Emergency stop halted chunked typing after earlier chunks were sent.",
                    Effect::Unknown,
                ));
            }
            if self.pause().is_paused() {
                if idx == 0 {
                    return Err(Self::screen_paused_error());
                }
                return Err(AppError::new(
                    "type_text_incomplete",
                    "Human input paused chunked typing after earlier chunks were sent.",
                    Effect::Unknown,
                ));
            }
            if tokio::time::Instant::now() >= ctx.deadline {
                if idx == 0 {
                    return Err(not_sent(
                        "timeout",
                        "Cell deadline expired before chunked typing started.",
                        "Retry in a new cell.",
                    ));
                }
                return Err(AppError::new(
                    "type_text_incomplete",
                    "Deadline expired during chunked typing after earlier chunks were sent.",
                    Effect::Unknown,
                ));
            }

            let mut chunk_fwd = base_fwd.clone();
            chunk_fwd.insert("text".into(), json!(chunk));
            if idx > 0 {
                // Never wipe earlier chunks on chunks 1..N!
                chunk_fwd.remove("replace");
            }

            let sent = self
                .send_input(
                    inner,
                    ctx,
                    key,
                    "type_text",
                    Value::Object(chunk_fwd),
                    app,
                    window_point,
                )
                .await;

            let dispatch = match sent {
                Ok(InputDispatch::PassThroughRefusal(refused)) if idx == 0 => {
                    // Only chunk 0 with proven Effect::NotSent may attempt bounded 1-shot stale recovery.
                    if let Some(fp) = stale_fingerprint
                        && let Some((new_token, tag)) = self
                            .try_recover_stale_element_locked(
                                inner,
                                ctx,
                                key,
                                bound_pid,
                                bound_window_id,
                                fp,
                                &refused,
                            )
                            .await?
                    {
                        let (mut retry_fwd, retry_pt) = self.reprepare_recovered_input_locked(
                            inner,
                            ctx,
                            key,
                            "type_text",
                            normalized_args,
                            args_map,
                            forwarding_opts,
                            &new_token,
                            foreground_granted,
                            active_foreground_lease,
                            driver_version,
                        )?;
                        base_fwd = retry_fwd.clone();
                        retry_fwd.insert("text".into(), json!(chunk));
                        recovered_tag = Some(tag);
                        recovered_token = Some(new_token);
                        self.send_input(
                            inner,
                            ctx,
                            key,
                            "type_text",
                            Value::Object(retry_fwd),
                            app,
                            retry_pt,
                        )
                        .await?
                    } else {
                        return Ok((InputDispatch::PassThroughRefusal(refused), None, None));
                    }
                }
                Ok(other) => other,
                Err(err) => {
                    if idx == 0 {
                        return Err(err);
                    }
                    // Earlier chunks already landed: never report NotSent!
                    return Err(AppError::new(
                        "type_text_incomplete",
                        "Chunked typing halted mid-stream after earlier chunks may have landed.",
                        Effect::Unknown,
                    )
                    .with_next_step(
                        "Observe the field before typing again; do not blindly resend.",
                    ));
                }
            };

            match dispatch {
                InputDispatch::Envelope(env) => {
                    last_envelope = Some(env);
                    if idx + 1 < chunks_total && !cfg!(test) {
                        // Bounded echo-pacing delay between chunks (skipped in unit tests to keep
                        // tests fast and deterministic).
                        let remaining = ctx
                            .deadline
                            .saturating_duration_since(tokio::time::Instant::now());
                        let pace = DEFAULT_INTER_CHUNK_PACE.min(remaining);
                        if !pace.is_zero() {
                            tokio::time::sleep(pace).await;
                        }
                    }
                }
                InputDispatch::PassThroughRefusal(refused) => {
                    if idx == 0 {
                        return Ok((
                            InputDispatch::PassThroughRefusal(refused),
                            recovered_tag,
                            recovered_token,
                        ));
                    }
                    return Err(AppError::new(
                        "type_text_incomplete",
                        "A later typing chunk was refused after earlier chunks were sent.",
                        Effect::Unknown,
                    )
                    .with_next_step(
                        "Observe the field before typing again; do not blindly resend.",
                    ));
                }
                InputDispatch::Ambiguous { envelope, error } => {
                    if idx == 0 {
                        return Ok((
                            InputDispatch::Ambiguous { envelope, error },
                            recovered_tag,
                            recovered_token,
                        ));
                    }
                    return Err(AppError::new(
                        "type_text_incomplete",
                        "A typing chunk returned an uncertain outcome; remaining chunks were halted.",
                        Effect::Unknown,
                    )
                    .with_next_step("Observe the field before typing again; do not blindly resend."));
                }
            }
        }

        let final_env = last_envelope.unwrap_or_else(|| {
            json!({
                "result": {
                    "structuredContent": {
                        "effect": "confirmed",
                        "chunks_sent": chunks_total,
                    }
                }
            })
        });
        Ok((
            InputDispatch::Envelope(final_env),
            recovered_tag,
            recovered_token,
        ))
    }
}

#[cfg(all(test, unix))]
#[path = "wave90b_tests.rs"]
mod tests;
