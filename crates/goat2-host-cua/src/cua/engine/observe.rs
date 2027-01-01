//! get_window_state / get_accessibility_tree / screenshot (desktop observe).

use super::*;
use crate::cua::desktop::frames::Rect;
use crate::cua::desktop::observe::ObserveOutcome;

mod admit;
mod capture;
mod privacy;
mod tree;

pub(super) use privacy::{PRIVATE_TITLE, privacy_refusal};

/// One read of a bound window that was admitted: what both sides of the driver call need.
struct WindowRead<'a> {
    ctx: &'a AppCallCtx,
    args: &'a Map<String, Value>,
    key: (ThreadId, String),
    app: String,
    pid: u64,
    window_id: u64,
    bundle_id: Option<String>,
    known_windows: Option<Vec<WindowEntry>>,
    known_title: Option<String>,
    mask_policy: DisplayMaskPolicy,
    generation: u64,
    call: ObserveCall,
    /// The picture at a run's end: its failure repairs, restarts and marks nothing.
    optional: bool,
}

impl WindowRead<'_> {
    /// The parts of the engine a driver read works on. None once the driver or the binding is gone.
    fn parts<'i>(
        &'i self,
        inner: &'i mut Inner,
    ) -> Option<(&'i CuaDriver, &'i mut BoundWindow, ObserveDeps<'i>)> {
        let Inner {
            driver,
            bound,
            observations,
            epoch,
            secure_fields,
            ..
        } = inner;
        let deps = ObserveDeps {
            observations: observations.entry(self.ctx.thread.clone()).or_default(),
            known_windows: self.known_windows.as_deref(),
            epoch,
            secure_fields,
        };
        Some((driver.as_ref()?, bound.get_mut(&self.key)?, deps))
    }
}

fn connection_lost(inner: &Inner) -> bool {
    inner
        .driver
        .as_ref()
        .is_some_and(CuaDriver::is_connection_lost)
}

/// The title the window had when it was read.
fn observed_title(outcome: &ObserveOutcome) -> Option<String> {
    let value = &outcome.value;
    outcome.window_title.clone().or_else(|| {
        value
            .get("window")
            .and_then(|w| w.get("title"))
            .or_else(|| value.get("title"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
}

impl CuaAppEngine {
    pub(super) async fn observe(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
        capture: bool,
    ) -> Result<AppReply, AppError> {
        self.observe_as(inner, ctx, args, capture, final_frame::Admission::Ask)
            .await
    }

    pub(super) async fn observe_as(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
        capture: bool,
        admission: final_frame::Admission,
    ) -> Result<AppReply, AppError> {
        // Text-only mode: refuse pixel captures and explicit OCR (via either snake_case or
        // camelCase alias, even if the other alias is null/false) before any window lookup,
        // driver launch, or overlay change.
        let screen_capture_enabled = self.screen_capture_enabled();
        let requested_ocr = args.as_object().is_some_and(|m| {
            matches!(m.get("include_ocr"), Some(Value::Bool(true)))
                || matches!(m.get("includeOcr"), Some(Value::Bool(true)))
        });
        if !screen_capture_enabled && (capture || requested_ocr) {
            return Err(Self::screen_capture_disabled_error());
        }
        if let Some(map) = args.as_object() {
            crate::cua::desktop::observe::delta::delta_only(capture, map)
                .map_err(|e| app_error(&e.error))?;
        }
        let (app, target_pid, target_window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound
                    .bundle_id
                    .clone()
                    .unwrap_or_else(|| bound.app_id.clone()),
                bound.pid,
                bound.window_id,
            )
        };
        if let Some(err) = self.check_host_pid_exclusion(target_pid) {
            return Err(err);
        }
        // The picture at a run's end uses the driver and admission its last input had. It is optional, so its
        // failure repairs, restarts and marks nothing: the next call finds the driver as it was.
        let optional = admission == final_frame::Admission::LastInput;
        if admission == final_frame::Admission::Ask {
            self.approved(inner, ctx, &app).await?;
            self.activity_handle().touch_session(&ctx.thread);
            // Promote the admitted target window before driver dispatch (matching `input`) so live
            // preview cards immediately follow window switches even while the driver call is pending
            // or if it later returns an error.
            if target_window_id > 0
                && let Ok(pid32) = u32::try_from(target_pid)
            {
                self.promote_live_target(&ctx.thread, pid32, target_window_id);
            }
            self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
                .await?;
        }
        let generation = inner.generation;
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        if capture && args_map.get("cached_zoom") == Some(&Value::Bool(true)) {
            return self.cached_zoom(inner, ctx, args_map, generation).await;
        }
        let shot = shot_ingest::window_shot(capture, args_map).map_err(|e| *e)?;
        let known_windows: Option<Vec<WindowEntry>> = inner
            .cell_trackers
            .get(&(ctx.thread.clone(), ctx.cell_id.clone()))
            .and_then(|t| t.hints(target_pid))
            .map(<[WindowEntry]>::to_vec)
            .or_else(|| {
                Self::bound_key(ctx)
                    .and_then(|k| inner.bound.get(&k))
                    .and_then(|b| b.bound_windows.clone())
            })
            .or_else(|| {
                inner
                    .bound_windows_cache
                    .get(&(ctx.thread.clone(), target_pid))
                    .map(|(_, w)| w.clone())
            });
        // What the host already knows the bound window is called (its listing, or the title a
        // previous read saw), so a tree read of a window known to be private is refused before
        // the driver is asked for it.
        let known_title = known_windows
            .as_deref()
            .and_then(|windows| windows.iter().find(|w| w.window_id == target_window_id))
            .map(|w| w.title.clone())
            .filter(|title| !title.is_empty())
            .or_else(|| {
                u32::try_from(target_pid)
                    .ok()
                    .and_then(|pid32| self.live_target_title(&ctx.thread, pid32, target_window_id))
            });
        let Inner {
            driver,
            bound,
            observations,
            secure_fields,
            ..
        } = &mut *inner;
        let Some(live_driver) = driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        // A refusal before the read must end an ordinary verdict too.
        if known_title
            .as_deref()
            .is_some_and(|title| crate::cua::private_mode::is_private_browsing_title(title, None))
        {
            live_driver.mark_private(target_pid, target_window_id);
        }
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let bound = bound
            .get_mut(&key)
            .ok_or_else(super::errors_redaction::not_bound)?;
        let (overlay_pid, overlay_window_id) = (bound.pid, bound.window_id);
        let bound_bundle_id = bound.bundle_id.clone();
        if bound.connection_generation != generation {
            bound.connection_generation = generation;
        }
        let mask_policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env())
            .with_allowed_pids(u32::try_from(overlay_pid).ok());
        // Admission before the driver is asked: an excluded app or secure input refuses both a
        // screenshot and a tree read, and a tree read of a window known to be private refuses too.
        // The refusal also retires what earlier admitted reads of the window kept.
        let admission_title = if capture {
            None
        } else {
            known_title.as_deref()
        };
        let os_secure_now = self.is_secure_input_active();
        let pre_partial_secure_allowed = capture
            && os_secure_now
            && !mask_policy.should_mask_window(overlay_pid, bound_bundle_id.as_deref())
            && self
                .effective_secure_input_owner_pid()
                .is_some_and(|owner_pid| u64::from(owner_pid) == overlay_pid)
            && {
                let pre_basis = bound
                    .latest_screenshot
                    .as_ref()
                    .map(|s| s.basis)
                    .or(bound.window_bounds)
                    .or(bound.frames_basis);
                let (pre_rects, pre_focused, pre_basis_unknown) =
                    collect_bound_window_secure_state(Some(&*bound), secure_fields, pre_basis);
                pre_focused && !pre_rects.is_empty() && !pre_basis_unknown
            };
        if let Some((reason, error)) = privacy_refusal(evaluate_capture_privacy(
            &mask_policy,
            overlay_pid,
            bound_bundle_id.as_deref(),
            admission_title,
            os_secure_now && !pre_partial_secure_allowed,
        )) {
            self.refuse_bound_window(
                &ctx.thread,
                bound,
                observations.entry(ctx.thread.clone()).or_default(),
                &mask_policy,
                admission_title,
                reason,
            );
            inner.forget_window_reads(&ctx.thread, overlay_pid, overlay_window_id);
            return Err(error);
        }
        // Spans the driver call of a screenshot and of a tree read alike: secure input that turns
        // on while the driver works refuses the result once it is back.
        let watch = self.start_secure_watch();
        let call = ObserveCall {
            capture,
            call_id: ctx.call_id,
            cell_id: ctx.cell_id.clone(),
            deadline_ms: deadline_ms(ctx.deadline),
            tree_bytes: ctx.limits.tree_bytes as usize,
            return_bytes: ctx.limits.return_bytes as usize,
            // The pinned Linux driver rejects an explicit screenshot format.
            jpeg: !cfg!(target_os = "linux"),
            model_fit: false,
            notifications_ok: self.refuse_window_yield(Some(overlay_window_id)).is_ok(),
            person_inputs: self.window_yield.person_inputs(),
        };
        let read = WindowRead {
            ctx,
            args: args_map,
            key,
            app,
            pid: overlay_pid,
            window_id: overlay_window_id,
            bundle_id: bound_bundle_id,
            known_windows,
            known_title,
            mask_policy,
            generation,
            call,
            optional,
        };
        if capture {
            let (outcome, pending) = self.capture_window(inner, &read, watch).await?;
            self.admit_capture(outcome, pending, &read, &shot).await
        } else {
            let outcome = self.read_tree(inner, &read).await?;
            self.admit_tree(inner, &read, outcome, watch).await
        }
    }

    /// Notes which window was read, under which title and where it is. Answers its id and the frame
    /// its points are measured in.
    fn note_read_window(
        &self,
        inner: &mut Inner,
        read: &WindowRead<'_>,
        title: Option<&str>,
    ) -> (u64, Option<Rect>) {
        let active_window_id = inner
            .bound
            .get(&read.key)
            .map_or(read.window_id, |b| b.window_id);
        if active_window_id != read.window_id
            && let Some(b) = inner.bound.get(&read.key)
        {
            let (app_id, bundle_id, is_explicit) =
                (b.app_id.clone(), b.bundle_id.clone(), b.explicit_window_id);
            inner.bindings.insert(
                (read.ctx.thread.clone(), read.pid, active_window_id),
                (app_id.clone(), bundle_id.clone()),
            );
            if !is_explicit {
                inner.implicit_window_bindings.insert((
                    read.ctx.thread.clone(),
                    read.pid,
                    active_window_id,
                ));
            }
            if active_window_id > 0
                && let Ok(pid32) = u32::try_from(read.pid)
            {
                self.record_live_target(crate::cua::live_frames::LiveTargetInfo {
                    thread_id: read.ctx.thread.clone(),
                    pid: pid32,
                    window_id: active_window_id,
                    app_id,
                    bundle_id,
                    app_name: None,
                    window_title: title.map(str::to_owned),
                    updated_at_ms: now_ms(),
                });
                if read.window_id > 0 {
                    self.remove_live_target(&read.ctx.thread, pid32, read.window_id);
                }
            }
        }
        if let Ok(pid32) = u32::try_from(read.pid) {
            if let Some(title) = title {
                self.update_live_target_title(&read.ctx.thread, pid32, active_window_id, title);
            }
            if let Some(rect) = inner.bound.get(&read.key).and_then(|b| {
                b.window_bounds
                    .or(b.frames_basis)
                    .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
            }) {
                self.live_target_bounds
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert((read.ctx.thread.clone(), pid32, active_window_id), rect);
            }
        }
        let basis = inner.bound.get(&read.key).and_then(|b| {
            b.latest_screenshot
                .as_ref()
                .map(|s| s.basis)
                .or(b.window_bounds)
                .or(b.frames_basis)
        });
        (active_window_id, basis)
    }

    /// Shows our cursor on the window as thinking, unless the overlay hub draws it.
    fn show_thinking_overlay(&self, driver: &CuaDriver, read: &WindowRead<'_>) {
        if self
            .overlay_hub_wired
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        self.show_overlay_for_with_point(
            driver,
            Some(&read.ctx.thread),
            Some(read.ctx.run_id.as_str()),
            read.window_id,
            read.pid,
            &read.app,
            "thinking",
            None,
            None,
            None,
        );
    }

    /// The read named another window: the binding goes, and with it its place in live view.
    fn drop_evicted_window(&self, inner: &mut Inner, read: &WindowRead<'_>) {
        let thread = &read.ctx.thread;
        if let Some(removed) = inner.drop_bound_target(thread, &read.key.1, "invalidated")
            && let Ok(pid32) = u32::try_from(removed.pid)
        {
            self.remove_live_target(thread, pid32, removed.window_id);
        }
    }

    /// Takes the overlay off a dropped window, under every name it may have been bound by.
    fn unbind_evicted_overlay(&self, read: &WindowRead<'_>, target_id: &str) {
        let thread = &read.ctx.thread;
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut hide_cmd = bridge.unbind_target(thread, target_id);
        let win_key = format!("window:{}", read.window_id);
        if win_key != target_id {
            let next = bridge.unbind_target(thread, &win_key);
            hide_cmd = hide_cmd.or(next);
        }
        if read.key.1 != target_id && read.key.1 != win_key {
            let next = bridge.unbind_target(thread, &read.key.1);
            hide_cmd = hide_cmd.or(next);
        }
        if let Some(cmd) = hide_cmd {
            self.send_active_overlay(cmd);
        }
    }
}
