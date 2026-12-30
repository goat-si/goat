//! Engine side of [crate::cua::desktop::silent_freeze]: watches background writes to a fully covered
//! window, tries one approved foreground recovery, and refuses input while the window is latched.

use std::time::Instant;

use base64::Engine as _;
use sha2::{Digest, Sha256};

use super::*;
use crate::cua::desktop::driver_replies::{driver_error, driver_value};
use crate::cua::desktop::element_recovery::carried_tokens;
use crate::cua::desktop::observe_read::DesktopRow;
use crate::cua::desktop::silent_freeze::{FreezeKey, FrozenWrite, windows_in_front};
use crate::cua::desktop::tree_effect::tree_change;
use crate::cua::desktop::window_stack::{FULLY_COVERED, target_occlusion_coverage};
use crate::cua::driver::EnvelopeReply;

/// Set to 0 to refuse without ever raising a window.
const ESCALATION_ENV: &str = "CUA_SILENT_FREEZE_ESCALATION";
/// The writes this watches. bring_to_front uncovers the window and move_cursor changes nothing.
const WATCHED: &[&str] = &[
    "click",
    "right_click",
    "drag",
    "scroll",
    "type_text",
    "press_key",
    "set_value",
];
/// Time one extra read may take, and what a call must have left for the reads to be made at all.
const READ_LIMIT: Duration = Duration::from_secs(2);
const MIN_REMAINING_MS: i64 = 4_000;
const REPAINT_WAIT: Duration = Duration::from_millis(200);

/// The rows of a read, when it shows the whole of window_id.
pub(super) fn whole_rows(state: &Value, window_id: u64) -> Option<Vec<DesktopRow>> {
    let mut state = state.as_object()?.clone();
    let _ = scrub_secure_elements_in_tree(&mut state);
    let whole = state.get("window_id").and_then(Value::as_u64) == Some(window_id)
        && state.get("degraded") != Some(&Value::Bool(true))
        && state.get("truncated") != Some(&Value::Bool(true))
        && state.get("elements_complete") != Some(&Value::Bool(false));
    let rows = parse_desktop_tree_state(&state, false, None, false).rows;
    (whole && !rows.is_empty()).then_some(rows)
}

fn frozen_error(effect: Effect) -> AppError {
    let detail = SafeRefusalCode::parse_or_unknown("target_100pct_occluded_unchanged_frame");
    AppError::new(
        "silent_freeze_occluded",
        "The target window is fully covered and stopped updating after repeated input.",
        effect,
    )
    .with_detail(detail)
    .with_next_step(
        "Uncover the window, or call app.bringToFront() if foreground control is approved, then observe it before any other input.",
    )
}

impl CuaAppEngine {
    pub(super) fn freeze_key(inner: &Inner, key: &(ThreadId, String)) -> Option<FreezeKey> {
        let bound = inner.bound.get(key)?;
        (bound.window_id > 0).then(|| FreezeKey {
            thread: key.0.clone(),
            pid: bound.pid,
            window_id: bound.window_id,
        })
    }

    /// One bounded extra read. Ok(None) when it could not be made or failed; Err when a person stopped
    /// computer use, with effect saying whether an input had already gone out.
    async fn freeze_read(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        tool: &str,
        args: Value,
        effect: Effect,
    ) -> Result<Option<EnvelopeReply>, AppError> {
        let Some(driver) = inner.driver.as_ref().filter(|d| !d.is_connection_lost()) else {
            return Ok(None);
        };
        let deadline = ctx.deadline.min(tokio::time::Instant::now() + READ_LIMIT);
        let reply = driver.call_envelope(tool, args, deadline).await;
        let stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
        if stopped {
            return Err(AppError::new(
                "stopped_by_person",
                "A person stopped computer use.",
                effect,
            ));
        }
        if is_driver_connection_lost(&reply.envelope) {
            self.handle_driver_drop_locked(inner).await;
            return Ok(None);
        }
        Ok(driver_error(&reply.envelope, Some(tool), None)
            .is_none()
            .then_some(reply))
    }

    /// Whether other windows hide the whole target; None when the window list does not say.
    pub(super) async fn fully_covered(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &FreezeKey,
    ) -> Result<Option<bool>, AppError> {
        let reply = self
            .freeze_read(inner, ctx, "list_windows", json!({}), Effect::NotSent)
            .await?;
        let overlay_pid = inner
            .driver
            .as_ref()
            .and_then(|d| d.helper())
            .map(|h| u64::from(h.pid));
        Ok(reply.and_then(|reply| {
            let (target, front) = windows_in_front(
                driver_value(&reply.envelope),
                key.pid,
                key.window_id,
                overlay_pid,
            )?;
            Some(target_occlusion_coverage(target, &front) >= FULLY_COVERED)
        }))
    }

    /// The hash of the window's current picture, which itself is dropped here.
    async fn frame_hash(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &FreezeKey,
        effect: Effect,
    ) -> Result<Option<[u8; 32]>, AppError> {
        let args = json!({
            "pid": key.pid,
            "window_id": key.window_id,
            "include_accessibility_tree": false,
            "include_screenshot": true,
            "display_only": true,
        });
        let reply = self
            .freeze_read(inner, ctx, "get_window_state", args, effect)
            .await?;
        Ok(reply.and_then(|reply| {
            let picture = base64::engine::general_purpose::STANDARD
                .decode(&reply.images.first()?.data_base64)
                .ok()?;
            Some(Sha256::digest(&picture).into())
        }))
    }

    /// A whole read of the window's tree, or None when it is partial or failed.
    async fn freeze_tree(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &FreezeKey,
    ) -> Result<Option<TreeBaseline>, AppError> {
        let args = crate::cua::desktop::bound::build_desktop_read_args(
            key.pid,
            key.window_id,
            false,
            false,
            false,
            crate::cua::desktop::observe_read::READ_BOUNDS[0],
            None,
            None,
        );
        let reply = self
            .freeze_read(inner, ctx, "get_window_state", args, Effect::Unknown)
            .await?;
        let generation = inner.generation.to_string();
        Ok(reply.and_then(|reply| {
            Some(TreeBaseline {
                rows: whole_rows(driver_value(&reply.envelope)?, key.window_id)?,
                window_id: key.window_id,
                connection_generation: generation,
            })
        }))
    }

    /// A read of the window the agent did not ask for retired the tokens behind its references.
    /// Points each one at the same row of that read, where there is only one it can be.
    pub(super) fn carry_read_tokens(inner: &mut Inner, ctx: &AppCallCtx, now: &[DesktopRow]) {
        let Some(bound) = Self::bound_key(ctx).and_then(|key| inner.bound.get_mut(&key)) else {
            return;
        };
        // A cut or filtered read cannot show that a row was the only one of its kind.
        let whole = bound.rows.as_deref().filter(|_| bound.full_rows.is_some());
        let carried = carried_tokens(whole.unwrap_or(&[]), now);
        bound.carry_tokens(&carried);
        if let Some(seen) = inner.observations.get_mut(&ctx.thread) {
            seen.index.carry_tokens(&bound.target_id, &carried);
        }
    }

    /// Whether the extra reads may be made for this write: a background write to an admitted window
    /// while nothing holds computer use back and no privacy rule forbids a picture.
    fn may_watch(&self, inner: &Inner, ctx: &AppCallCtx, tool: &str, args: &Value) -> bool {
        let Some(bound) = Self::bound_key(ctx).and_then(|key| inner.bound.get(&key)) else {
            return false;
        };
        let foreground = args.as_object().is_some_and(requests_foreground_delivery)
            || inner.foreground_window_leases.contains(&(
                ctx.thread.clone(),
                ctx.run_id.clone(),
                bound.window_id,
            ));
        let app = app_key(bound.bundle_id.as_deref().unwrap_or(&bound.app_id));
        let policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env())
            .with_allowed_pids(u32::try_from(bound.pid).ok());
        WATCHED.contains(&tool)
            && !foreground
            && !self.mcp_flags().read_only
            && self.is_enabled()
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && self.refuse_window_yield(Some(bound.window_id)).is_ok()
            && inner
                .admitted
                .iter()
                .any(|admitted| app_key(admitted) == app)
            && deadline_ms(ctx.deadline) - now_ms() >= MIN_REMAINING_MS
            && evaluate_capture_privacy(
                &policy,
                bound.pid,
                bound.bundle_id.as_deref(),
                None,
                self.is_secure_input_active(),
            ) == CapturePrivacyVerdict::Allowed
    }

    /// Refuses input to a latched window before anything is sent. A window that is visible again is let
    /// through; one whose place in the stack cannot be read stays refused.
    pub(super) async fn refuse_silent_freeze(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        tool: &str,
    ) -> Result<(), AppError> {
        if tool == "bring_to_front" || tool == "move_cursor" {
            return Ok(());
        }
        let Some(freeze) = Self::freeze_key(inner, key) else {
            return Ok(());
        };
        if !inner.silent_freeze.is_latched(&freeze, Instant::now()) {
            return Ok(());
        }
        if self.fully_covered(inner, ctx, &freeze).await? == Some(false) {
            inner.silent_freeze.uncovered(&freeze);
            return Ok(());
        }
        Err(frozen_error(Effect::NotSent))
    }

    /// input(), and for a background write to a fully covered window, a check that the window reacted.
    pub(super) async fn input_guarded(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        tool: &'static str,
        args: &Value,
        batch_info: Option<(u64, u64)>,
    ) -> Result<AppReply, AppError> {
        let freeze = Self::bound_key(ctx).and_then(|key| Self::freeze_key(inner, &key));
        let Some(freeze) = freeze.filter(|_| self.may_watch(inner, ctx, tool, args)) else {
            return on_heap(|| self.input(inner, ctx, tool, args, batch_info)).await;
        };
        let covered = self.fully_covered(inner, ctx, &freeze).await?;
        if covered == Some(false) {
            inner.silent_freeze.uncovered(&freeze);
        }
        if covered != Some(true) || inner.silent_freeze.is_latched(&freeze, Instant::now()) {
            return on_heap(|| self.input(inner, ctx, tool, args, batch_info)).await;
        }
        let before = self
            .frame_hash(inner, ctx, &freeze, Effect::NotSent)
            .await?;
        let generation = inner.generation.to_string();
        let tree = inner.silent_freeze.tree(&freeze).cloned().or_else(|| {
            let bound = Self::bound_key(ctx).and_then(|key| inner.bound.get(&key))?;
            Some(TreeBaseline {
                rows: bound.full_rows.clone()?,
                window_id: freeze.window_id,
                connection_generation: generation,
            })
        });
        let mut reply = on_heap(|| self.input(inner, ctx, tool, args, batch_info)).await?;
        let Some(before) = before.filter(|_| reply.effect.may_have_landed()) else {
            return Ok(reply);
        };
        if self
            .window_reacted(inner, ctx, &freeze, before, tree)
            .await?
            != Some(false)
        {
            return Ok(reply);
        }
        let FrozenWrite::Latched { may_recover } =
            inner.silent_freeze.frozen_write(&freeze, Instant::now())
        else {
            return Ok(reply);
        };
        tracing::warn!(target: "goat2_host::cua", may_recover, "silent_freeze_occluded");
        if may_recover && self.recover_frozen(inner, ctx, &freeze, before).await? {
            // Raising a window repaints it, so this does not show that the write itself landed.
            reply.effect = Effect::Unknown;
            if let Some(map) = reply.value.as_object_mut() {
                map.insert("foregroundEscalationAttempted".into(), json!(true));
                map.insert("category".into(), json!("unverifiable"));
                map.insert(
                    "warnings".into(),
                    json!(["The covered window was raised after it stopped reacting. Observe it before any other input."]),
                );
            }
            return Ok(reply);
        }
        Err(frozen_error(Effect::Unknown))
    }

    /// Some(true) when pixels or tree changed since the write, Some(false) when neither did, None when
    /// that cannot be shown. The tree matters because a covered window may react without repainting.
    async fn window_reacted(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &FreezeKey,
        before: [u8; 32],
        tree: Option<TreeBaseline>,
    ) -> Result<Option<bool>, AppError> {
        let mut after = self.frame_hash(inner, ctx, key, Effect::Unknown).await?;
        if after == Some(before) {
            // Some apps repaint a little after the driver answered.
            tokio::time::sleep(REPAINT_WAIT).await;
            after = self.frame_hash(inner, ctx, key, Effect::Unknown).await?;
        }
        let Some(after) = after else {
            return Ok(None);
        };
        if after != before {
            inner.silent_freeze.changed(key);
            return Ok(Some(true));
        }
        let Some(now) = self.freeze_tree(inner, ctx, key).await? else {
            return Ok(None);
        };
        Self::carry_read_tokens(inner, ctx, &now.rows);
        let comparable = tree.filter(|t| t.connection_generation == now.connection_generation);
        let changed = comparable.map(|t| tree_change(&t.rows, &now.rows).is_some());
        if changed == Some(true) {
            inner.silent_freeze.changed(key);
        }
        inner.silent_freeze.set_tree(key, now, Instant::now());
        Ok(changed)
    }

    /// Raises the window once through the ordinary bring_to_front input, whose own checks decide whether
    /// foreground control is approved. True when the picture then changed.
    async fn recover_frozen(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &FreezeKey,
        before: [u8; 32],
    ) -> Result<bool, AppError> {
        // A step of app.batch never brings its window to the front.
        if inner.batch_step.is_some()
            || std::env::var(ESCALATION_ENV).is_ok_and(|v| v.trim() == "0")
        {
            return Ok(false);
        }
        // bring_to_front ends every lease of the run. This recovery is one step: it keeps no lease on
        // this window, which had none (may_watch checks that), and takes none from the others.
        self.drain_revocations(inner);
        let of_run =
            |lease: &(ThreadId, RunId, u64)| lease.0 == ctx.thread && lease.1 == ctx.run_id;
        let others: Vec<_> = inner
            .foreground_window_leases
            .iter()
            .filter(|lease| of_run(lease))
            .cloned()
            .collect();
        inner.quiet_raise = true;
        let raised = self
            .input(inner, ctx, "bring_to_front", &json!({}), None)
            .await;
        inner.quiet_raise = false;
        inner
            .foreground_window_leases
            .retain(|lease| !of_run(lease));
        inner.foreground_window_leases.extend(others);
        match raised {
            Ok(reply) if reply.effect.may_have_landed() => {}
            Err(error) if error.effect().may_have_landed() => {
                inner.silent_freeze.recovery_sent(key, Instant::now());
                return Err(error);
            }
            Ok(_) | Err(_) => return Ok(false),
        }
        inner.silent_freeze.recovery_sent(key, Instant::now());
        let after = self.frame_hash(inner, ctx, key, Effect::Unknown).await?;
        let thawed = after.is_some_and(|after| after != before);
        if thawed {
            // The recovery stays spent until a later write visibly changes something.
            inner.silent_freeze.uncovered(key);
        }
        Ok(thawed)
    }
}
