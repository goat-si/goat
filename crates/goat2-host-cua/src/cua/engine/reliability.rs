//! PRD Part 4 desktop CUA reliability & safety wiring on [CuaAppEngine]:
//! - `--compact` / `--read-only` MCP mode flags
//! - `libproc` `PidOwnership` host-process capture guard
//! - Stage Manager / `<1280pt` display layout guard (advisory default, opt-in strict refusal)
//! - Host-side `snapshot --since` delta store (post-privacy, scrubbed, scoped, purged on lifecycle events)
//! - Ephemeral final window screenshots (RAM-only, single-use, never cached for `cached_zoom`)
//! - Silent `AXValue` readback detection on `set_value`
//! - Bounded 1-shot stale-element recovery on pre-dispatch `NotSent` stale refusals
//! - Helper RPC coordination for `SCRecordingOutput` native recording, structured AX text read,
//!   and menubar AX shortcut cache refresh.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{Map, Value, json};

use super::*;
use crate::cua::desktop::ax_text::{
    apply_readback_verdict, evaluate_ax_value_readback, is_secure_ax_role_or_subrole,
};
use crate::cua::desktop::display_guard::{
    DisplayLayoutAssessment, DisplayLayoutProbe, probe_display_layout,
};
use crate::cua::desktop::driver_replies::{DispatchResult, driver_error, driver_value};
use crate::cua::desktop::element_recovery::{
    ElementFingerprint, RecoveryCandidate, fingerprint_from_row, is_recoverable_stale_refusal,
    recover_element,
};
use crate::cua::desktop::ephemeral_screenshot::EphemeralWindowFrame;
use crate::cua::desktop::frames::Rect;
use crate::cua::desktop::snapshot_delta::{SnapshotRowDigest, SnapshotScopeKey};
use crate::cua::desktop::tree_state::parse_desktop_tree_state;
use crate::cua::driver::McpSessionFlags;
use crate::cua::pid_ownership::is_host_owned_pid;

/// Pre-write snapshot captured before `set_value` dispatch for silent `AXValue` readback detection.
/// Kept strictly in memory for the duration of the single input call and never logged.
#[derive(Debug, Clone)]
pub(super) struct PreWriteAxSnapshot {
    pub(super) element_token: String,
    pub(super) element_id: Option<String>,
    pub(super) fingerprint: Option<ElementFingerprint>,
    pub(super) role: String,
    pub(super) subrole: Option<String>,
    pub(super) is_secure: bool,
    pub(super) before_value: Option<String>,
    pub(super) requested_value: String,
}

/// Outcome of a post-write `set_value` AXValue readback check.
pub(super) enum ReadbackCheckOutcome {
    /// Keep/use the updated `DispatchResult`.
    Continue(DispatchResult),
    /// Proven silent drop on unchanged window: downgrade to Tier 2 `NotSent` refusal.
    SilentDropRefusal(AppReply),
}

impl CuaAppEngine {
    /// Current `--compact` / `--read-only` MCP session flags enforced on newly started drivers.
    pub fn mcp_flags(&self) -> McpSessionFlags {
        McpSessionFlags::from_bits(self.mcp_flags.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Updates `--compact` / `--read-only` MCP session flags for subsequent driver starts.
    pub fn set_mcp_flags(&self, flags: McpSessionFlags) {
        self.mcp_flags
            .store(flags.to_bits(), std::sync::atomic::Ordering::Release);
    }

    /// Builder-style helper for configuring `--compact` / `--read-only` MCP session flags.
    pub fn with_mcp_flags(self, flags: McpSessionFlags) -> Self {
        self.set_mcp_flags(flags);
        self
    }

    /// Replaces the display layout probe (used by tests to simulate Stage Manager or `<1280pt`).
    pub fn set_display_probe(&self, probe: Arc<dyn DisplayLayoutProbe>) {
        *self
            .display_probe
            .write()
            .unwrap_or_else(|e| e.into_inner()) = probe;
    }

    /// Evaluates macOS Stage Manager and `<1280pt` logical display width for `target_bounds`.
    pub fn evaluate_display_layout(&self, target_bounds: Option<Rect>) -> DisplayLayoutAssessment {
        let probe = self
            .display_probe
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        probe_display_layout(&*probe, target_bounds)
    }

    /// Refuses observing/capturing GOAT's own host or helper descendant processes via Darwin
    /// `libproc` ancestry checks (strictly public APIs).
    pub(super) fn check_host_pid_exclusion(&self, pid: u64) -> Option<AppError> {
        let pid32 = u32::try_from(pid).ok()?;
        if is_host_owned_pid(pid32) {
            return Some(not_sent(
                "app_excluded",
                "GOAT's own process tree is excluded from desktop capture and automation.",
                "Bind and target an approved external application window instead.",
            ));
        }
        None
    }

    /// Runs the Stage Manager / `<1280pt` guard against the observed window's display.
    /// Advisory by default (appends `warnings` + `displayLayout` metadata); fails closed when
    /// `strictDisplayGuard: true` is opted in.
    #[allow(
        clippy::result_large_err,
        reason = "engine methods return AppError directly for consistency across CuaAppEngine"
    )]
    pub(super) fn apply_display_layout_guard(
        &self,
        args: &Map<String, Value>,
        window_bounds: Option<Rect>,
        value: &mut Value,
    ) -> Result<(), AppError> {
        let assessment = self.evaluate_display_layout(window_bounds);
        if assessment.is_ok() {
            return Ok(());
        }
        let strict = args.get("strictDisplayGuard") == Some(&Value::Bool(true));
        if strict && let Some(err) = assessment.strict_refusal() {
            return Err(app_error(&err));
        }
        if let Some(map) = value.as_object_mut() {
            map.insert("displayLayout".into(), assessment.to_json());
            let entry = map
                .entry("warnings".to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(arr) = entry.as_array_mut() {
                for warning in &assessment.warnings {
                    let v = Value::String(warning.clone());
                    if !arr.contains(&v) {
                        arr.push(v);
                    }
                }
            }
        }
        Ok(())
    }

    /// Records a scrubbed full-window baseline in `inner.snapshot_deltas` (post-privacy admission &
    /// post-`scrub_secure_elements_in_tree`) and computes a `snapshotDelta` payload whenever the
    /// caller requested `since` / `sinceSnapshotId`.
    pub(super) fn apply_snapshot_delta_after_observe(
        inner: &mut Inner,
        thread: &ThreadId,
        bound_key: &(ThreadId, String),
        args: &Map<String, Value>,
        value: &mut Value,
    ) {
        let Some(bound) = inner.bound.get(bound_key) else {
            return;
        };
        let pid = bound.pid;
        let window_id = bound.window_id;
        let snapshot_id = bound
            .snapshot_id
            .clone()
            .or_else(|| {
                value
                    .get("snapshotId")
                    .or_else(|| value.get("snapshot_id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let is_partial = bound.full_rows.is_none()
            || bound.last_read_cut
            || args.get("query").is_some_and(|v| !v.is_null())
            || args.get("interactiveOnly") == Some(&Value::Bool(true))
            || args.contains_key("within")
            || args.contains_key("after");
        let rows = bound.rows.as_deref().unwrap_or(&[]);
        let elements_by_token = bound.elements_by_token.as_ref();
        let digests = SnapshotRowDigest::build_list(
            rows,
            |tok| {
                elements_by_token
                    .and_then(|m| m.get(tok))
                    .map(|g| g.subrole.as_str())
            },
            |row, subrole| is_secure_role_or_subrole(&row.role, subrole.unwrap_or("")),
        );
        let now = now_ms();
        let requested_since = args
            .get("since")
            .or_else(|| args.get("sinceSnapshotId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(since_id) = requested_since {
            let since_key = SnapshotScopeKey {
                thread_id: thread.as_str().to_owned(),
                pid,
                window_id,
                snapshot_id: since_id,
            };
            let delta_value = match inner.snapshot_deltas.diff_since(
                &since_key,
                &snapshot_id,
                &digests,
                is_partial,
                now,
            ) {
                Ok(delta) => delta.to_json(),
                Err(not_found) => not_found.to_json(),
            };
            if let Some(map) = value.as_object_mut() {
                map.insert("snapshotDelta".into(), delta_value);
            }
        }
        // Only record full, non-partial reads so filtered/query reads never overwrite a full baseline.
        if !is_partial && !snapshot_id.is_empty() {
            let key = SnapshotScopeKey {
                thread_id: thread.as_str().to_owned(),
                pid,
                window_id,
                snapshot_id,
            };
            let _ = inner
                .snapshot_deltas
                .record_full_baseline(key, digests, now);
        }
    }

    /// Captures a single-use, in-memory-only ephemeral final window screenshot through the full
    /// `observe(..., capture=true)` privacy + pixel-redaction pipeline, never populating
    /// `observations.index`, `bound.screenshots`, `bound.latest_screenshot`, or `cached_zoom`.
    pub async fn capture_ephemeral_final_screenshot(
        &self,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let mut ephemeral_args = args.as_object().cloned().unwrap_or_default();
        ephemeral_args.insert("ephemeral".into(), json!(true));
        ephemeral_args.remove("cached_zoom");
        let mut inner = self.inner.lock().await;
        self.observe(&mut inner, ctx, &Value::Object(ephemeral_args), true)
            .await
    }

    /// Stores a privacy-approved ephemeral frame in RAM (single-use + short TTL).
    pub(super) fn store_ephemeral_frame_locked(
        inner: &mut Inner,
        thread: &ThreadId,
        pid: u64,
        window_id: u64,
        image: &AppImage,
    ) {
        inner.ephemeral_frames.put(
            EphemeralWindowFrame {
                thread_id: thread.clone(),
                pid,
                window_id,
                captured_at_ms: now_ms(),
                image: image.clone(),
            },
            Instant::now(),
        );
    }

    /// Single-use consume of the latest ephemeral final screenshot for `(thread, window_id)`.
    pub async fn take_ephemeral_screenshot(
        &self,
        thread: &ThreadId,
        window_id: u64,
    ) -> Option<EphemeralWindowFrame> {
        let mut inner = self.inner.lock().await;
        inner
            .ephemeral_frames
            .take(thread, window_id, Instant::now())
    }

    /// Captures pre-write AX field state before `set_value` so silent `AXValue` drops can be
    /// proven cleanly after dispatch without leaking field values into logs or evidence.
    pub(super) fn capture_pre_write_ax_snapshot(
        bound: &BoundWindow,
        tool: &str,
        element_token: Option<&str>,
        written_value: Option<&str>,
    ) -> Option<PreWriteAxSnapshot> {
        if tool != "set_value" {
            return None;
        }
        let token = element_token?;
        let requested_value = written_value?.to_owned();
        let row = bound
            .rows
            .as_ref()
            .and_then(|rows| rows.iter().find(|r| r.driver_token == token));
        let guard = bound.elements_by_token.as_ref().and_then(|m| m.get(token));
        let role = guard
            .map(|g| g.role.clone())
            .or_else(|| row.map(|r| r.role.clone()))
            .unwrap_or_default();
        let subrole = guard.map(|g| g.subrole.clone()).filter(|s| !s.is_empty());
        let is_secure = is_secure_ax_role_or_subrole(&role, subrole.as_deref());
        let before_value = if is_secure {
            None
        } else {
            row.and_then(|r| r.text.clone())
        };
        let fingerprint = Self::capture_element_fingerprint(bound, Some(token));
        Some(PreWriteAxSnapshot {
            element_token: token.to_owned(),
            element_id: row.and_then(|r| r.id.clone()),
            fingerprint,
            role,
            subrole,
            is_secure,
            before_value,
            requested_value,
        })
    }

    /// Verifies via bounded `get_window_state` readback whether a `set_value` call actually took
    /// effect. Downgrades to Tier 2 `Refused` (`ax_value_not_applied`, `Effect::NotSent`) ONLY
    /// when non-secure, `before != requested`, `after == before`, and the entire window tree is
    /// proven unchanged on a non-degraded, untruncated readback.
    #[allow(
        clippy::too_many_arguments,
        reason = "internal locked helper forwarding pre-captured input context from engine/input.rs"
    )]
    pub(super) async fn verify_set_value_readback_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        bound_pid: u64,
        bound_window_id: u64,
        baseline: Option<&TreeBaseline>,
        pre: &PreWriteAxSnapshot,
        result: DispatchResult,
    ) -> Result<ReadbackCheckOutcome, AppError> {
        if pre.is_secure
            || !matches!(
                result.category,
                DispatchCategory::Confirmed
                    | DispatchCategory::Partial
                    | DispatchCategory::SuspectedNoop
                    | DispatchCategory::Unverifiable
            )
        {
            return Ok(ReadbackCheckOutcome::Continue(result));
        }
        // Idempotent write (before == requested) needs no extra readback round-trip.
        if pre.before_value.as_deref() == Some(pre.requested_value.as_str()) {
            let (updated, _) = apply_readback_verdict(
                result,
                crate::cua::desktop::ax_text::AxValueReadbackVerdict::IdempotentAlreadyEqual,
            );
            return Ok(ReadbackCheckOutcome::Continue(updated));
        }
        if deadline_ms(ctx.deadline) - now_ms() < 1200
            || self.is_emergency_stopped()
            || self.pause().is_paused()
        {
            return Ok(ReadbackCheckOutcome::Continue(result));
        }
        let Some(driver) = inner.driver.as_ref() else {
            return Ok(ReadbackCheckOutcome::Continue(result));
        };
        if driver.is_connection_lost() {
            return Ok(ReadbackCheckOutcome::Continue(result));
        }
        let read_args = crate::cua::desktop::bound::build_desktop_read_args(
            bound_pid,
            bound_window_id,
            false,
            false,
            false,
            crate::cua::desktop::observe_read::READ_BOUNDS[0],
            None,
            None,
        );
        let env = driver
            .call_envelope("get_window_state", read_args, ctx.deadline)
            .await;
        if driver_envelope_wedge_kind(&env.envelope) == DriverWedgeKind::Immediate {
            inner.timeout_suspect = true;
        }
        if self.dispatch_embedded_daemon_signals(inner, &env.envelope) {
            return Err(AppError::new(
                "stopped_by_person",
                "A person stopped computer use.",
                Effect::Unknown,
            ));
        }
        Self::record_driver_call_outcome(inner, &env.envelope);
        if is_driver_connection_lost(&env.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
            return Ok(ReadbackCheckOutcome::Continue(result));
        }
        if let Some(err) = driver_error(&env.envelope, Some("get_window_state"), None) {
            if err.code == "stopped_by_person" {
                return Err(AppError::new(
                    "stopped_by_person",
                    "A person stopped computer use.",
                    Effect::Unknown,
                ));
            }
            if err.code == "screen_locked" {
                return Err(AppError::new(
                    "screen_locked",
                    "The screen is locked.",
                    Effect::Unknown,
                ));
            }
            return Ok(ReadbackCheckOutcome::Continue(result));
        }
        let Some(state) = driver_value(&env.envelope).and_then(Value::as_object) else {
            return Ok(ReadbackCheckOutcome::Continue(result));
        };
        let valid_full_read = state.get("window_id").and_then(Value::as_u64)
            == Some(bound_window_id)
            && state.get("degraded") != Some(&Value::Bool(true))
            && state.get("truncated") != Some(&Value::Bool(true))
            && state.get("elements_complete") != Some(&Value::Bool(false));
        let parsed = parse_desktop_tree_state(state, false, None, false);
        let mut live_row = parsed.rows.iter().find(|r| {
            r.driver_token == pre.element_token
                || (pre.element_id.is_some()
                    && r.id == pre.element_id
                    && r.role.eq_ignore_ascii_case(&pre.role))
        });
        // When `cua-driver` rotates snapshot-scoped tokens on unidentified controls, fall back to
        // deterministic fingerprint recovery to locate the exact target row for readback.
        if live_row.is_none()
            && let Some(fp) = pre.fingerprint.as_ref()
        {
            let entries: Vec<Map<String, Value>> = state
                .get("elements")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(|v| v.as_object().cloned()).collect())
                .unwrap_or_default();
            let guard_map = crate::cua::desktop::guards::inspect_tree_elements(
                &entries,
                &parsed.rows,
                None,
                None,
            );
            let frames = crate::cua::desktop::frames::element_frames(&entries);
            let candidates: Vec<RecoveryCandidate> = parsed
                .rows
                .iter()
                .filter(|r| !r.driver_token.is_empty())
                .map(|row| {
                    let subrole = guard_map
                        .get(&row.driver_token)
                        .map(|g| g.subrole.clone())
                        .filter(|s| !s.is_empty());
                    let frame = frames.get(&row.driver_token).map(|p| p.frame);
                    RecoveryCandidate {
                        driver_token: row.driver_token.clone(),
                        fingerprint: fingerprint_from_row(row, &parsed.rows, frame, subrole),
                    }
                })
                .collect();
            if let Some(matched) = recover_element(fp, &candidates, true) {
                live_row = parsed
                    .rows
                    .iter()
                    .find(|r| r.driver_token == matched.driver_token);
            }
        }
        let live_token = live_row
            .map(|r| r.driver_token.as_str())
            .unwrap_or(pre.element_token.as_str());
        // Check live element secure status too (fail closed if control turned secure).
        let live_subrole = state
            .get("elements")
            .and_then(Value::as_array)
            .and_then(|els| {
                els.iter().find(|el| {
                    el.get("element_token").and_then(Value::as_str) == Some(live_token)
                        || (pre.element_id.is_some()
                            && el.get("identifier").and_then(Value::as_str)
                                == pre.element_id.as_deref())
                })
            })
            .and_then(|el| el.get("subrole").and_then(Value::as_str));
        let live_role = live_row.map(|r| r.role.as_str()).unwrap_or(&pre.role);
        let after_val = live_row.and_then(|r| r.text.as_deref());
        let full_window_unchanged = valid_full_read
            && !parsed.rows.is_empty()
            && baseline.is_some_and(|b| {
                inner.generation.to_string() == b.connection_generation
                    && crate::cua::desktop::tree_effect::tree_change(&b.rows, &parsed.rows)
                        .is_none()
            });
        let verdict = evaluate_ax_value_readback(
            pre.before_value.as_deref(),
            &pre.requested_value,
            after_val,
            live_role,
            live_subrole.or(pre.subrole.as_deref()),
            full_window_unchanged,
        );
        let (updated, maybe_refusal) = apply_readback_verdict(result, verdict);
        match maybe_refusal {
            Some(reply) => Ok(ReadbackCheckOutcome::SilentDropRefusal(reply)),
            None => Ok(ReadbackCheckOutcome::Continue(updated)),
        }
    }

    /// Captures a pre-dispatch element fingerprint for bounded 1-shot stale-element recovery.
    pub(super) fn capture_element_fingerprint(
        bound: &BoundWindow,
        element_token: Option<&str>,
    ) -> Option<ElementFingerprint> {
        let token = element_token?;
        let rows = bound.rows.as_ref()?;
        let row = rows.iter().find(|r| r.driver_token == token)?;
        let subrole = bound
            .elements_by_token
            .as_ref()
            .and_then(|m| m.get(token))
            .map(|g| g.subrole.clone())
            .filter(|s| !s.is_empty());
        let frame = bound
            .frames
            .as_ref()
            .and_then(|f| f.get(token).map(|p| p.frame));
        Some(fingerprint_from_row(row, rows, frame, subrole))
    }

    /// Attempts ONE deterministic stale-element recovery after a pre-dispatch `NotSent` stale
    /// refusal (`!effect_started && !possible_commit`), refreshing `bound`'s tree/elements from a
    /// full read of the same `(pid, window_id)` so the caller can re-run full input guards on the
    /// recovered element token.
    #[allow(
        clippy::too_many_arguments,
        reason = "internal locked helper forwarding bound window identity and refusal reply"
    )]
    pub(super) async fn try_recover_stale_element_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        bound_pid: u64,
        bound_window_id: u64,
        fingerprint: &ElementFingerprint,
        refused_reply: &AppReply,
    ) -> Result<Option<(String, &'static str)>, AppError> {
        if refused_reply.effect != Effect::NotSent
            || is_secure_ax_role_or_subrole(&fingerprint.role, fingerprint.subrole.as_deref())
            || self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_secure_input_active()
            || deadline_ms(ctx.deadline) - now_ms() < 1500
        {
            return Ok(None);
        }
        let refusal = refused_reply.value.get("refusal");
        let code = refusal
            .and_then(|r| r.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let raw_code = refusal
            .and_then(|r| r.get("refusalCode"))
            .and_then(Value::as_str);
        let effect_started = refusal
            .and_then(|r| r.get("effectStarted"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let possible_commit = refusal
            .and_then(|r| r.get("possibleCommit"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !is_recoverable_stale_refusal(code, raw_code, effect_started, possible_commit) {
            return Ok(None);
        }
        let Some(driver) = inner.driver.as_ref() else {
            return Ok(None);
        };
        if driver.is_connection_lost() {
            return Ok(None);
        }
        let read_args = crate::cua::desktop::bound::build_desktop_read_args(
            bound_pid,
            bound_window_id,
            false,
            false,
            false,
            crate::cua::desktop::observe_read::READ_BOUNDS[0],
            None,
            None,
        );
        let read_args_for_surface = read_args.clone();
        let env = driver
            .call_envelope("get_window_state", read_args, ctx.deadline)
            .await;
        if self.dispatch_embedded_daemon_signals(inner, &env.envelope) {
            return Err(AppError::new(
                "stopped_by_person",
                "A person stopped computer use.",
                Effect::Unknown,
            ));
        }
        Self::record_driver_call_outcome(inner, &env.envelope);
        if driver_error(&env.envelope, Some("get_window_state"), None).is_some() {
            return Ok(None);
        }
        let Some(mut state) = driver_value(&env.envelope)
            .and_then(Value::as_object)
            .cloned()
        else {
            return Ok(None);
        };
        if state.get("window_id").and_then(Value::as_u64) != Some(bound_window_id)
            || state.get("degraded") == Some(&Value::Bool(true))
        {
            return Ok(None);
        }
        let _ = scrub_secure_elements_in_tree(&mut state);
        let parsed = parse_desktop_tree_state(&state, false, None, false);
        let entries: Vec<Map<String, Value>> = state
            .get("elements")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(|v| v.as_object().cloned()).collect())
            .unwrap_or_default();
        let guard_map =
            crate::cua::desktop::guards::inspect_tree_elements(&entries, &parsed.rows, None, None);
        let frames = crate::cua::desktop::frames::element_frames(&entries);
        let candidates: Vec<RecoveryCandidate> = parsed
            .rows
            .iter()
            .filter(|r| !r.driver_token.is_empty())
            .map(|row| {
                let subrole = guard_map
                    .get(&row.driver_token)
                    .map(|g| g.subrole.clone())
                    .filter(|s| !s.is_empty());
                let frame = frames.get(&row.driver_token).map(|p| p.frame);
                RecoveryCandidate {
                    driver_token: row.driver_token.clone(),
                    fingerprint: fingerprint_from_row(row, &parsed.rows, frame, subrole),
                }
            })
            .collect();
        let Some(recovered) = recover_element(fingerprint, &candidates, true) else {
            return Ok(None);
        };
        if let Some(bound) = inner.bound.get_mut(key) {
            crate::cua::desktop::browser_surface::record(
                bound,
                &read_args_for_surface,
                driver_value(&env.envelope),
            );
            bound.rows = Some(parsed.rows);
            bound.elements_by_token = Some(guard_map);
            bound.frames = Some(frames);
            bound.frames_outdated = false;
            bound.read_partial = false;
            // This read replaced the snapshot the revision belongs to.
            bound.ax_revision = None;
            if let Some(sid) = state
                .get("snapshot_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
            {
                bound.snapshot_id = Some(sid);
            }
        }
        Ok(Some((
            recovered.driver_token,
            recovered.tier.evidence_tag(),
        )))
    }

    /// Re-runs full desktop input guard admission (`browser_surface::guard`, `prepare_desktop_input`,
    /// `menubar_refusal`, `is_secure_role_or_subrole`, and `clipboard_intent` / `paste_still_owned`)
    /// against the recovered element token before issuing the single retry.
    #[allow(
        clippy::too_many_arguments,
        clippy::result_large_err,
        clippy::type_complexity,
        reason = "internal locked helper re-running full input guard pipeline on recovered element token"
    )]
    pub(super) fn reprepare_recovered_input_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        tool: &str,
        normalized_args: &Map<String, Value>,
        args_map: &Map<String, Value>,
        forwarding_opts: &crate::cua::desktop::bound::InputForwardingOptions,
        recovered_token: &str,
        foreground_granted: bool,
        active_foreground_lease: bool,
        driver_version: &str,
    ) -> Result<(Map<String, Value>, Option<(f64, f64)>), AppError> {
        let tracker_key = (ctx.thread.clone(), ctx.cell_id.clone());
        let Inner {
            bound,
            cell_trackers,
            clipboard_intent,
            clipboard_copy_before,
            ..
        } = inner;
        let bound = bound
            .get_mut(key)
            .ok_or_else(super::errors_redaction::not_bound)?;
        // Fail closed if the recovered element is a secure text field.
        if let Some(guard) = bound
            .elements_by_token
            .as_ref()
            .and_then(|m| m.get(recovered_token))
            && is_secure_ax_role_or_subrole(&guard.role, Some(guard.subrole.as_str()))
        {
            return Err(secure_refusal());
        }
        let tracker = cell_trackers.entry(tracker_key).or_default();
        // Re-observe live pasteboard counter so cell paste ownership is fresh before retry.
        tracker.clipboard.observe(self.pasteboard.change_count());
        let tok_owned = recovered_token.to_owned();
        let resolve = |_el: &Map<String, Value>, _b: &BoundWindow| Some(tok_owned.clone());
        crate::cua::desktop::browser_surface::guard(bound, tool, args_map, &resolve)?;
        let prepared = prepare_desktop_input(
            tool,
            normalized_args,
            bound,
            &resolve,
            Some(tracker),
            driver_versions_for_input(driver_version),
        )
        .map_err(|e| app_error(&e))?;
        *clipboard_copy_before = None;
        *clipboard_intent = if prepared.admission.pastes_cell_clipboard {
            let Some(owned) = tracker.clipboard.owned() else {
                return Err(app_error(
                    &crate::cua::desktop::guards::clipboard_paste_refusal(),
                ));
            };
            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Paste { owned })
        } else if prepared.admission.copies_clipboard {
            tracker.clipboard.revoke();
            Some(crate::cua::desktop::clipboard_owner::ClipboardIntent::Copy)
        } else {
            None
        };
        let mut forwarded = if cfg!(target_os = "macos") {
            without_window_watch(tool, &prepared.forwarded, args_map)
        } else {
            prepared.forwarded.clone()
        };
        apply_input_forwarding(tool, forwarding_opts, &mut forwarded);
        apply_foreground_delivery(
            tool,
            &mut forwarded,
            args_map,
            foreground_granted,
            active_foreground_lease,
        );
        let bound_ref: &BoundWindow = bound;
        let token_of = |el: &Map<String, Value>| resolve(el, bound_ref);
        let state = pointer_state_for(bound_ref, cfg!(target_os = "macos"), &token_of);
        let ptr = apply_desktop_pointer_args(tool, args_map, &mut forwarded, &state)
            .map_err(|e| app_error(&e))?;
        Ok((forwarded, ptr.window_point))
    }

    /// Sends an input and performs at most ONE deterministic recovery on a pre-dispatch `NotSent`
    /// `PassThroughRefusal`:
    /// - Under an active `bringToFront()` foreground lease (`active_foreground_lease` +
    ///   `foreground_granted`, never with `send: true`), escalates a pre-dispatch
    ///   `background_unavailable` refusal ONCE to `delivery_mode: "foreground"` for methods that
    ///   accept `delivery_mode` on this OS.
    /// - On a pre-dispatch stale-element refusal, performs at most ONE deterministic stale-element
    ///   recovery, re-running full input guards on the recovered element before dispatching the
    ///   single retry (and allowing at most one foreground escalation if that retry hits
    ///   `background_unavailable`).
    #[allow(
        clippy::too_many_arguments,
        clippy::type_complexity,
        reason = "internal locked helper keeping engine/input.rs under the 1000-line ratchet cap"
    )]
    pub(super) async fn send_input_with_stale_recovery_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        bound_pid: u64,
        bound_window_id: u64,
        tool: &'static str,
        forwarded: Map<String, Value>,
        app: &str,
        window_point: Option<(f64, f64)>,
        stale_fingerprint: Option<&ElementFingerprint>,
        normalized_args: &Map<String, Value>,
        args_map: &Map<String, Value>,
        forwarding_opts: &crate::cua::desktop::bound::InputForwardingOptions,
        foreground_granted: bool,
        active_foreground_lease: bool,
        driver_version: &str,
    ) -> Result<(InputDispatch, Option<&'static str>, Option<String>), AppError> {
        let initial_clipboard_intent = inner.clipboard_intent;
        let first = self
            .send_input(
                inner,
                ctx,
                key,
                tool,
                Value::Object(forwarded.clone()),
                app,
                window_point,
            )
            .await?;
        let InputDispatch::PassThroughRefusal(refused) = first else {
            return Ok((first, None, None));
        };
        if !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && should_escalate_background_unavailable_to_foreground(
                tool,
                &forwarded,
                args_map,
                foreground_granted,
                active_foreground_lease,
                &refused,
            )
        {
            if let Some(tracker) = inner
                .cell_trackers
                .get_mut(&(ctx.thread.clone(), ctx.cell_id.clone()))
            {
                tracker.clipboard.observe(self.pasteboard.change_count());
            }
            inner.clipboard_copy_before = None;
            inner.clipboard_intent = initial_clipboard_intent;
            let mut fg_forwarded = forwarded;
            fg_forwarded.insert("delivery_mode".into(), json!("foreground"));
            let escalated = self
                .send_input(
                    inner,
                    ctx,
                    key,
                    tool,
                    Value::Object(fg_forwarded),
                    app,
                    window_point,
                )
                .await?;
            return Ok((escalated, None, None));
        }
        let Some(fp) = stale_fingerprint else {
            return Ok((InputDispatch::PassThroughRefusal(refused), None, None));
        };
        let Some((new_token, tag)) = self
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
        else {
            return Ok((InputDispatch::PassThroughRefusal(refused), None, None));
        };
        let (retry_fwd, retry_pt) = self.reprepare_recovered_input_locked(
            inner,
            ctx,
            key,
            tool,
            normalized_args,
            args_map,
            forwarding_opts,
            &new_token,
            foreground_granted,
            active_foreground_lease,
            driver_version,
        )?;
        let recovered_clipboard_intent = inner.clipboard_intent;
        let second = self
            .send_input(
                inner,
                ctx,
                key,
                tool,
                Value::Object(retry_fwd.clone()),
                app,
                retry_pt,
            )
            .await?;
        if let InputDispatch::PassThroughRefusal(refused_after_stale) = second {
            if !self.is_emergency_stopped()
                && !self.pause().is_paused()
                && should_escalate_background_unavailable_to_foreground(
                    tool,
                    &retry_fwd,
                    args_map,
                    foreground_granted,
                    active_foreground_lease,
                    &refused_after_stale,
                )
            {
                if let Some(tracker) = inner
                    .cell_trackers
                    .get_mut(&(ctx.thread.clone(), ctx.cell_id.clone()))
                {
                    tracker.clipboard.observe(self.pasteboard.change_count());
                }
                inner.clipboard_copy_before = None;
                inner.clipboard_intent = recovered_clipboard_intent;
                let mut fg_retry = retry_fwd;
                fg_retry.insert("delivery_mode".into(), json!("foreground"));
                let escalated = self
                    .send_input(
                        inner,
                        ctx,
                        key,
                        tool,
                        Value::Object(fg_retry),
                        app,
                        retry_pt,
                    )
                    .await?;
                return Ok((escalated, Some(tag), Some(new_token)));
            }
            return Ok((
                InputDispatch::PassThroughRefusal(refused_after_stale),
                Some(tag),
                Some(new_token),
            ));
        }
        Ok((second, Some(tag), Some(new_token)))
    }
}

/// Returns `true` when a pre-dispatch `PassThroughRefusal` for `background_unavailable` may be
/// retried ONCE with `delivery_mode: "foreground"` under an active `bringToFront()` foreground
/// lease.
///
/// Strictly requires:
/// - Active window foreground lease AND current foreground authorization (`foreground_granted`).
/// - Caller did NOT set `send: true`.
/// - `tool` accepts `delivery_mode` on this OS (`supports_foreground_delivery_mode(tool)`).
/// - The initial request was NOT already sent with `delivery_mode: "foreground"`.
/// - The refusal is strictly pre-dispatch (`Effect::NotSent`, `nothingSent == true`,
///   `effectStarted == false`, `possibleCommit != true`) with raw/refusal code
///   `background_unavailable`.
pub(crate) fn should_escalate_background_unavailable_to_foreground(
    tool: &str,
    forwarded: &Map<String, Value>,
    args_map: &Map<String, Value>,
    foreground_granted: bool,
    active_foreground_lease: bool,
    refused: &AppReply,
) -> bool {
    if !active_foreground_lease
        || !foreground_granted
        || args_map.get("send") == Some(&Value::Bool(true))
        || !supports_foreground_delivery_mode(tool)
        || forwarded.get("delivery_mode").and_then(Value::as_str) == Some("foreground")
        || refused.effect != Effect::NotSent
    {
        return false;
    }
    let Some(refusal) = refused.value.get("refusal") else {
        return false;
    };
    if refusal.get("nothingSent") != Some(&Value::Bool(true))
        || refusal.get("effectStarted") != Some(&Value::Bool(false))
        || refusal.get("possibleCommit") == Some(&Value::Bool(true))
    {
        return false;
    }
    let refusal_code = refusal.get("refusalCode").and_then(Value::as_str);
    let code = refusal.get("code").and_then(Value::as_str);
    refusal_code == Some("background_unavailable") || code == Some("background_unavailable")
}
