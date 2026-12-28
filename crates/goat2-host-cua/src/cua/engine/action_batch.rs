//! Mixed action batches: up to 25 decided steps on one window, checked together, sent in order.
//!
//! Every step is prepared on a scratch copy of the bound window before anything is audited or sent.
//! A run of keys goes out as one run_steps call, which holds one key-window lease across it. Every
//! other step goes out as a call of its own, in order, under the same engine lock, and the next one
//! waits for its answer: run_steps keeps going after a step that seemed to do nothing.
//!
//! Nothing is sent twice. Only when the very first step comes back as a stale element with nothing
//! sent is the window read once, every element step found again and checked again, and the batch sent
//! once more. After any step may have reached the app, the first step that fails ends the batch.

#![allow(
    clippy::result_large_err,
    reason = "AppError is the crate-wide CUA error type"
)]

use super::*;

pub(super) mod plan;
mod report;

use self::plan::{PlannedStep, batch_tool, exclusion_of, step_args};
use self::report::{mark_step, not_run_step, run_steps_outcomes, stops_batch};
use super::stale_relocation::{is_unsent_stale_refusal, stale_target};
use crate::cua::desktop::element_recovery::ElementFingerprint;
use crate::screen::app_port::MAX_BATCH_STEPS;

type StepOutcome = Result<AppReply, AppError>;

/// The element a step names, as it was when the step was planned.
type BatchElement = (String, Option<ElementFingerprint>);

/// The least time a cell must have left for another driver call of a batch.
const MIN_SEND_MS: i64 = 1_500;

/// The window one batch acts on.
struct BatchTarget {
    key: (ThreadId, String),
    app: String,
    pid: u64,
    window_id: u64,
}

impl CuaAppEngine {
    /// Runs a preflighted group on one window as a batch, one outcome per call in order, or None to
    /// leave the group to one-by-one calls. None is only answered while nothing was audited or sent.
    pub(super) async fn call_action_batch_inner(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<StepOutcome>> {
        if calls.len() < 2 || calls.len() > MAX_BATCH_STEPS {
            return None;
        }
        let first_ctx = &calls[0].0;
        let first_binding = first_ctx.binding.filter(|b| b.pid > 0 && b.window_id > 0)?;
        let first_key = Self::bound_key(first_ctx)?;
        if !calls.iter().all(|(ctx, method, _)| {
            ctx.thread == first_ctx.thread
                && ctx.run_id == first_ctx.run_id
                && ctx.cell_id == first_ctx.cell_id
                && ctx.binding == Some(first_binding)
                && Self::bound_key(ctx).as_ref() == Some(&first_key)
                && batch_tool(*method).is_some()
        }) {
            return None;
        }
        let pre_pid = u32::try_from(first_binding.pid).ok();
        if self.batch_held_back(first_ctx)
            || self.is_plan_mode(&first_ctx.thread).await
            || self.live_control_state.is_thread_pid_or_app_controlled(
                &first_ctx.thread,
                pre_pid,
                None,
            )
        {
            return None;
        }
        let earliest_deadline = calls
            .iter()
            .map(|(ctx, _, _)| ctx.deadline)
            .min()
            .unwrap_or(first_ctx.deadline);
        let Ok(mut inner_guard) =
            tokio::time::timeout_at(earliest_deadline, self.inner.lock()).await
        else {
            return None;
        };
        let inner = &mut *inner_guard;
        self.retire_moved_windows(inner);

        // Post-lock re-checks matching call_inner: fall back to sequential call whenever any safety
        // gate, revocation, or restart condition needs full sequential handling.
        if self.desk.plan_mode(&first_ctx.thread).await
            || self.batch_held_back(first_ctx)
            || inner.unconfirmed_stop_fence
        {
            return None;
        }
        #[cfg(target_os = "linux")]
        if self.linux_display_refusal().is_some() {
            return None;
        }
        self.drain_revocations(inner);

        let target = {
            let Ok(bound) = Self::bound_window(inner, first_ctx) else {
                return None;
            };
            if bound.is_windowless() {
                return None;
            }
            let app = bound
                .bundle_id
                .as_deref()
                .filter(|s| is_valid_batch_scope_identity(s))?
                .to_owned();
            BatchTarget {
                key: first_key,
                app,
                pid: bound.pid,
                window_id: bound.window_id,
            }
        };
        if self.live_control_state.is_thread_pid_or_app_controlled(
            &first_ctx.thread,
            u32::try_from(target.pid).ok(),
            Some(&target.app),
        ) {
            return None;
        }

        // An anchored target becomes the one element it means before anything reads the arguments.
        let mut resolved: Vec<(AppCallCtx, AppMethod, Value)> = Vec::with_capacity(calls.len());
        for (ctx, method, args) in calls {
            let anchored = self.resolve_anchored_target(inner, ctx, args).ok()?;
            let args = anchored.unwrap_or_else(|| args.clone());
            resolved.push((ctx.clone(), *method, args));
        }
        let calls = resolved.as_slice();

        // Planned twice: before the approval and the driver start, so a group that must go one by one
        // costs neither, and after them, on what they left of the window's reads.
        self.plan_batch(inner, &target, calls)?;
        if self.approved(inner, first_ctx, &target.app).await.is_err() {
            return None;
        }
        if self
            .driver_for_thread(
                inner,
                Some(&target.app),
                Some(&first_ctx.thread),
                earliest_deadline,
            )
            .await
            .is_err()
        {
            return None;
        }
        // Input to a fully covered window goes one at a time: input_guarded watches each for a reaction.
        if let Some(window) = Self::freeze_key(inner, &target.key)
            && !matches!(
                self.fully_covered(inner, first_ctx, &window).await,
                Ok(None | Some(false))
            )
        {
            return None;
        }
        let planned = self.plan_batch(inner, &target, calls)?;

        // Fail-closed pre-attempt desk.audit for every step before mutating state or sending anything
        // (matching AppEngine::call for effecting methods). From here on the batch never answers None.
        if let Some(refused) = self.audit_batch_attempts(calls).await {
            return Some(refused);
        }

        let action_started = std::time::Instant::now();
        let in_flight = InFlightGuard::enter(
            &self.in_flight_calls,
            &self.in_flight_threads,
            first_ctx.thread.clone(),
            self.activity_handle(),
        );
        let cursor_guard = self.track_batch_cursor(inner, first_ctx, &target);
        self.activity_handle().touch_session(&first_ctx.thread);
        if let Ok(pid32) = u32::try_from(target.pid) {
            self.promote_live_target(&first_ctx.thread, pid32, target.window_id);
        }
        for (ctx, _, _) in calls {
            inner.preflighted_browser_groups.remove(&(
                ctx.thread.clone(),
                ctx.cell_id.clone(),
                ctx.call_id,
            ));
        }
        inner.clipboard_intent = None;
        inner.clipboard_copy_before = None;

        let mut outcomes = self.send_batch(inner, &target, calls, &planned).await;
        self.resend_after_stale_first_step(inner, &target, calls, &planned, &mut outcomes)
            .await;
        self.finish_batch_windows(inner, calls, &planned, &mut outcomes)
            .await;

        let resolve_ms = inner.last_driver_resolve_ms.take();
        drop(cursor_guard);
        drop(in_flight);
        drop(inner_guard);
        self.audit_batch_outcomes(
            calls,
            &target,
            &mut outcomes,
            action_started.elapsed(),
            resolve_ms,
        )
        .await;
        Some(outcomes)
    }

    /// Whether a switch, stop, pause, lock or an open permission question holds batches back.
    fn batch_held_back(&self, ctx: &AppCallCtx) -> bool {
        let run = (ctx.thread.clone(), ctx.run_id.clone());
        let holds_run = |runs: &std::sync::Mutex<HashSet<(ThreadId, RunId)>>| {
            runs.lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
        };
        !self.is_enabled()
            || self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_session_locked()
            || self.is_stop_fenced()
            || holds_run(&self.declined)
            || holds_run(&self.prompted)
            || self
                .grants_missing
                .load(std::sync::atomic::Ordering::SeqCst)
            || self
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Checks every step on a scratch window, in order, so each is judged after the ones before it.
    /// None when any step has to go one by one.
    fn plan_batch(
        &self,
        inner: &Inner,
        target: &BatchTarget,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<PlannedStep>> {
        let bound = inner.bound.get(&target.key)?;
        let first_ctx = &calls.first()?.0;
        let index = inner
            .observations
            .get(&first_ctx.thread)
            .map(|seen| &seen.index);
        let resolve = |el: &Map<String, Value>, b: &BoundWindow| plan::resolve_ref(index, el, b);
        // Every input retires the proof that a browser window's focus is not in a page, so each one
        // there is judged on its own.
        if crate::cua::desktop::browser_surface::is_browser(bound) {
            return None;
        }
        let lease = inner.foreground_window_leases.contains(&(
            first_ctx.thread.clone(),
            first_ctx.run_id.clone(),
            target.window_id,
        ));
        // Under a lease a single call may go on in the foreground, which a batch step never does.
        if lease
            && calls.iter().any(|(_, method, raw)| {
                let plain_key = *method == AppMethod::PressKey && raw.get("elementRef").is_none();
                !plain_key && !crate::screen::app_port::is_step_batch(raw)
            })
        {
            return None;
        }
        let driver_version = inner
            .driver
            .as_ref()
            .map_or(crate::cua::pin::DRIVER_VERSION, CuaDriver::version);
        let mut scratch = bound.clone();
        scratch.apply_input_guard_policy(Some(self.strict_input_guards()));
        let mut planned = Vec::with_capacity(calls.len());
        for (_, method, raw) in calls {
            let args = step_args(raw);
            // On its own, the call is refused with the reason.
            inner
                .foreign
                .check(&first_ctx.thread, bound, "run_steps", &args)
                .ok()?;
            let token = args
                .get("elementRef")
                .and_then(Value::as_object)
                .and_then(|el| resolve(el, &scratch));
            let element = token
                .as_ref()
                .and_then(|token| scratch.elements_by_token.as_ref()?.get(token));
            if exclusion_of(*method, &args, element, lease).is_some() {
                return None;
            }
            let step =
                plan::prepare_step(*method, raw, &mut scratch, index, None, driver_version).ok()?;
            planned.push(step);
        }
        Some(planned)
    }

    async fn audit_batch_attempts(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<StepOutcome>> {
        for (ctx, method, _) in calls {
            let attempt = crate::cua::audit_log::Record::new(ctx, *method, None, false, None);
            let desk = self.desk.clone();
            let written = tokio::task::spawn_blocking(move || desk.audit(&attempt))
                .await
                .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
            self.publish_activity();
            if let Err(err) = written {
                tracing::error!(
                    target: "goat2_host::cua",
                    audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                    io_kind = ?err.kind(),
                    "computer audit attempt write failed in action batch"
                );
                let refusal = || {
                    Err(not_sent(
                        "computer_audit_unavailable",
                        "Computer use audit is unavailable.",
                        "Check the host data directory and try again.",
                    ))
                };
                return Some(calls.iter().map(|_| refusal()).collect());
            }
        }
        None
    }

    fn track_batch_cursor(
        &self,
        inner: &Inner,
        ctx: &AppCallCtx,
        target: &BatchTarget,
    ) -> Option<crate::cursor::HostCallGuard> {
        let bound = inner.bound.get(&target.key);
        let cursor_target = Self::app_cursor_target(ctx, bound)?;
        if self.is_emergency_stopped() || self.pause().is_paused() || self.is_stop_fenced() {
            return None;
        }
        if let Some(bound) = bound.filter(|b| b.window_id > 0) {
            self.bind_overlay_target(ctx, bound.window_id, bound.pid, &target.app, Some(bound));
        }
        let phases = self.cursor_phases()?;
        self.remember_cursor_target(&cursor_target);
        Some(phases.track(
            &cursor_target,
            CallKey::Text(format!("{}\u{0}{}", ctx.cell_id, ctx.call_id)),
        ))
    }

    /// Sends a plan in order and stops at the first step that fails. Steps it did not reach are
    /// not_run, which is only said of a step no driver call ever carried.
    async fn send_batch(
        &self,
        inner: &mut Inner,
        target: &BatchTarget,
        calls: &[(AppCallCtx, AppMethod, Value)],
        planned: &[PlannedStep],
    ) -> Vec<StepOutcome> {
        let mut outcomes: Vec<StepOutcome> = Vec::with_capacity(calls.len());
        // Planned again when a read between two steps gave the window's elements new tokens.
        let mut again: Option<Vec<PlannedStep>> = None;
        while outcomes.len() < calls.len() {
            let start = outcomes.len();
            let steps = match &again {
                Some(rest) => &rest[rest.len() - (calls.len() - start)..],
                None => &planned[start..],
            };
            if let Err(error) = self.may_send_more(inner, target, &calls[start].0).await {
                outcomes.push(Err(error));
                break;
            }
            // After a read between two steps, one that did not show for certain where a step's element
            // is now ends the batch there.
            let replanned = again.is_some();
            let rides: Vec<plan::Ride> = steps
                .iter()
                .take_while(|step| !replanned || Self::is_known_element(inner, target, step))
                .map(PlannedStep::ride)
                .collect();
            if rides.is_empty() {
                outcomes.push(Err(stale_target()));
                break;
            }
            let end = start
                + if Self::batches_keep_to_an_app(inner.driver.as_ref()).await {
                    plan::next_call_len(&rides)
                } else {
                    1
                };
            self.commit_steps(inner, target, &calls[start..end]);
            let snapshot = Self::window_snapshot(inner, target);
            if end - start == 1 {
                let named: Vec<BatchElement> = steps
                    .iter()
                    .filter_map(|step| step.element.clone())
                    .collect();
                let read_back = (end < calls.len()).then_some(named.as_slice());
                let outcome = self
                    .send_step_alone(inner, target, &calls[start].0, &steps[0], start, read_back)
                    .await;
                outcomes.push(outcome);
            } else {
                let sent = self
                    .send_run_steps(inner, target, &calls[start].0, &steps[..end - start], start)
                    .await;
                outcomes.extend(sent);
            }
            if outcomes[start..].iter().any(stops_batch) {
                break;
            }
            if end < calls.len() && Self::window_snapshot(inner, target) != snapshot {
                let Some(rest) = self.plan_batch(inner, target, &calls[end..]) else {
                    outcomes.push(Err(not_sent(
                        "stale_reference",
                        "The window changed while this batch ran, and the remaining steps no longer fit it.",
                        "Observe the window, then send the remaining steps in a new cell.",
                    )));
                    break;
                };
                again = Some(rest);
            }
        }
        while outcomes.len() < calls.len() {
            outcomes.push(Err(not_run_step()));
        }
        outcomes
    }

    /// Whether the window's current read holds the element a step names.
    fn is_known_element(inner: &Inner, target: &BatchTarget, step: &PlannedStep) -> bool {
        step.element.as_ref().is_none_or(|(token, _)| {
            inner
                .bound
                .get(&target.key)
                .and_then(|bound| bound.elements_by_token.as_ref())
                .is_some_and(|known| known.contains_key(token))
        })
    }

    fn window_snapshot(inner: &Inner, target: &BatchTarget) -> Option<String> {
        inner.bound.get(&target.key)?.snapshot_id.clone()
    }

    /// Asks again, right before each driver call, what a call of its own is asked on its way in: a
    /// batch can hold the engine for many calls, and a person may have taken over meanwhile.
    async fn may_send_more(
        &self,
        inner: &mut Inner,
        target: &BatchTarget,
        ctx: &AppCallCtx,
    ) -> Result<(), AppError> {
        self.drain_revocations(inner);
        if self.desk.plan_mode(&ctx.thread).await {
            return Err(not_sent(
                "plan_mode_read_only",
                "Computer use is refused while this thread is in Plan mode (read-only).",
                "Switch out of Plan mode before using desktop apps.",
            ));
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.is_session_locked() {
            return Err(Self::screen_locked_error());
        }
        #[cfg(target_os = "linux")]
        if let Some(error) = self.linux_input_refusal() {
            return Err(error);
        }
        if self.pause().is_paused() {
            return Err(Self::screen_paused_error());
        }
        if !self.is_enabled() {
            return Err(Self::disabled_error());
        }
        if self.batch_held_back(ctx) || inner.unconfirmed_stop_fence {
            return Err(not_sent(
                "unavailable",
                "Computer use was held back while this batch ran, so this step was not sent.",
                "Observe the window, then send the remaining steps in a new cell.",
            ));
        }
        if self.live_control_state.is_thread_pid_or_app_controlled(
            &ctx.thread,
            u32::try_from(target.pid).ok(),
            Some(&target.app),
        ) {
            return Err(not_sent(
                "user_in_control",
                "The person is currently controlling this app from live view.",
                "Wait until the person gives back control, then observe and continue.",
            ));
        }
        if deadline_ms(ctx.deadline) - now_ms() < MIN_SEND_MS {
            return Err(not_sent(
                "timeout",
                "Too little of the cell's time was left to send this step.",
                "Observe the window, then send the remaining steps in a new cell.",
            ));
        }
        self.approved(inner, ctx, &target.app).await
    }

    /// Notes on the live window and the cell's tracker what the steps about to go out do.
    fn commit_steps(
        &self,
        inner: &mut Inner,
        target: &BatchTarget,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) {
        let Some((ctx, _, _)) = calls.first() else {
            return;
        };
        let strict = self.strict_input_guards();
        let tracker_key = (ctx.thread.clone(), ctx.cell_id.clone());
        if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
            inner.cell_trackers.clear();
        }
        let Inner {
            bound,
            observations,
            cell_trackers,
            driver,
            ..
        } = inner;
        let Some(bound) = bound.get_mut(&target.key) else {
            return;
        };
        bound.apply_input_guard_policy(Some(strict));
        let version = driver
            .as_ref()
            .map_or(crate::cua::pin::DRIVER_VERSION, CuaDriver::version);
        let index = observations.get(&ctx.thread).map(|seen| &seen.index);
        let tracker = cell_trackers.entry(tracker_key).or_default();
        for (_, method, raw) in calls {
            let _ = plan::prepare_step(*method, raw, bound, index, Some(&mut *tracker), version);
        }
    }

    /// Whether the driver's run_steps takes an app_scope, GOAT's addition to it. A driver that lists run_steps without
    /// one would refuse the call, so its steps go out one by one.
    async fn batches_keep_to_an_app(driver: Option<&CuaDriver>) -> bool {
        match driver {
            Some(driver) => {
                driver.tool_param_support("run_steps", "app_scope").await
                    != crate::cua::driver::ToolParamSupport::Unsupported
            }
            None => true,
        }
    }

    async fn send_run_steps(
        &self,
        inner: &mut Inner,
        target: &BatchTarget,
        ctx: &AppCallCtx,
        steps: &[PlannedStep],
        start: usize,
    ) -> Vec<StepOutcome> {
        // The gate judges run_steps as one call; the window stack is judged at each step's own place.
        for (at, step) in steps.iter().enumerate() {
            let args = Value::Object(step.step_args.clone());
            if let Err(error) = self.check_live_window_stack_locked(
                inner,
                &target.key,
                step.tool,
                &args,
                step.window_point,
            ) {
                let mut out: Vec<StepOutcome> = steps.iter().map(|_| Err(not_run_step())).collect();
                out[at] = Err(error);
                return out;
            }
        }
        // Steps carry flat pid and window_id and no typed target: the driver fills in a missing pid
        // from the batch and then refuses the pair (invalid_action_target).
        let payload = json!({
            "pid": target.pid,
            "window_id": target.window_id,
            "app_scope": {"apps": [target.app], "delivery": "background"},
            "verify": "checkpoint",
            "steps": steps
                .iter()
                .map(|step| json!({"tool": step.tool, "args": step.step_args}))
                .collect::<Vec<_>>(),
        });
        let sent = self
            .send_input_raw(
                inner,
                ctx,
                &target.key,
                "run_steps",
                payload.clone(),
                &target.app,
                None,
            )
            .await;
        let tools: Vec<&'static str> = steps.iter().map(|step| step.tool).collect();
        let result = run_steps_outcomes(sent, &payload, &tools, start);
        if result.iter().any(|outcome| {
            outcome.as_ref().is_ok_and(|reply| {
                CuaAppEngine::result_names_sheet(&reply.value)
                    || CuaAppEngine::refusal_clears_foreground(&reply.value)
            })
        }) {
            self.invalidate_foreground_lease(inner, ctx);
        }
        result
    }

    async fn send_step_alone(
        &self,
        inner: &mut Inner,
        target: &BatchTarget,
        ctx: &AppCallCtx,
        step: &PlannedStep,
        index: usize,
        read_back: Option<&[BatchElement]>,
    ) -> StepOutcome {
        let started = std::time::Instant::now();
        let args = Value::Object(step.call_args.clone());
        // What the field held, for a value the driver may not have read back.
        let written = inner.bound.get(&target.key).and_then(|bound| {
            Self::capture_pre_write_ax_snapshot(
                bound,
                step.tool,
                step.element.as_ref().map(|(token, _)| token.as_str()),
                step.call_args.get("value").and_then(Value::as_str),
            )
        });
        let mut outcome = if step.tool == "select_text" {
            self.send_select_text(inner, ctx, &target.key, args, &target.app)
                .await
        } else {
            let dispatch = self
                .send_input(
                    inner,
                    ctx,
                    &target.key,
                    step.tool,
                    args,
                    &target.app,
                    step.window_point,
                )
                .await;
            match dispatch {
                Ok(InputDispatch::Envelope(envelope)) => {
                    self.read_step_answer(
                        inner,
                        ctx,
                        target,
                        step,
                        &envelope,
                        written.zip(read_back),
                    )
                    .await
                }
                Ok(InputDispatch::PassThroughRefusal(refused)) => Ok(refused),
                Ok(InputDispatch::Ambiguous { error, .. }) => Err(app_error(&error)),
                Err(error) => Err(error),
            }
        };
        if let Ok(reply) = outcome.as_mut() {
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            mark_step(reply, index, Some(ms));
        }
        if outcome.as_ref().is_ok_and(|reply| {
            CuaAppEngine::result_names_sheet(&reply.value)
                || CuaAppEngine::refusal_clears_foreground(&reply.value)
        }) {
            self.invalidate_foreground_lease(inner, ctx);
        }
        outcome
    }

    /// Reads a single call's answer the way a call outside a batch does. A value the driver did not
    /// prove is read back before the next step, which may depend on it.
    async fn read_step_answer(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        target: &BatchTarget,
        step: &PlannedStep,
        envelope: &Value,
        written: Option<(reliability::PreWriteAxSnapshot, &[BatchElement])>,
    ) -> StepOutcome {
        if step.clears_clicked_cell
            && driver_value(envelope).is_some_and(focus_landed)
            && let Some(bound) = inner.bound.get_mut(&target.key)
        {
            bound.last_clicked_table_cell = None;
        }
        let mut result = without_unproven_close(step.tool, driver_result(step.tool, envelope));
        if let Some((written, named)) = written.filter(|_| {
            matches!(
                result.category,
                DispatchCategory::Unverifiable
                    | DispatchCategory::Partial
                    | DispatchCategory::SuspectedNoop
            )
        }) && let Some(read) = self
            .read_back_batch_value_locked(inner, ctx, &target.key, &written, named)
            .await?
        {
            let (updated, dropped) =
                crate::cua::desktop::ax_text::apply_readback_verdict(result, read.verdict);
            if let Some(dropped) = dropped {
                return Ok(dropped);
            }
            result = updated;
            if read.not_taken {
                result.category = DispatchCategory::SuspectedNoop;
                result
                    .evidence
                    .push("observed:ax_value_unchanged".to_owned());
            }
        }
        Ok(input_reply_from_result(
            step.tool,
            envelope,
            result,
            step.window_point,
        ))
    }

    /// The one second chance a batch has: its first step was refused as stale and nothing went out.
    async fn resend_after_stale_first_step(
        &self,
        inner: &mut Inner,
        target: &BatchTarget,
        calls: &[(AppCallCtx, AppMethod, Value)],
        planned: &[PlannedStep],
        outcomes: &mut Vec<StepOutcome>,
    ) {
        let nothing_sent = outcomes.iter().all(|outcome| {
            let effect = match outcome {
                Ok(reply) => reply.effect,
                Err(error) => error.effect(),
            };
            effect == Effect::NotSent
        });
        let first_is_stale = matches!(
            outcomes.first(),
            Some(Ok(reply)) if is_unsent_stale_refusal(reply)
        );
        if !nothing_sent || !first_is_stale {
            return;
        }
        let mut elements = Vec::with_capacity(planned.len());
        for step in planned {
            match &step.element {
                None => elements.push(None),
                Some((token, Some(fingerprint))) => {
                    elements.push(Some((token.clone(), fingerprint.clone())));
                }
                // An element nothing is known about cannot be found again.
                Some((_, None)) => return,
            }
        }
        let relocated = self
            .relocate_batch_elements_locked(inner, &calls[0].0, &target.key, &elements)
            .await;
        let tags = match relocated {
            Ok(Some(tags)) => tags,
            Ok(None) => return,
            Err(error) => {
                outcomes[0] = Err(error);
                return;
            }
        };
        let Some(again) = self.plan_batch(inner, target, calls) else {
            return;
        };
        *outcomes = self.send_batch(inner, target, calls, &again).await;
        for (outcome, tag) in outcomes.iter_mut().zip(tags) {
            if let (Ok(reply), Some(tag)) = (outcome, tag)
                && let Some(evidence) = reply
                    .value
                    .get_mut("evidence")
                    .and_then(Value::as_array_mut)
            {
                evidence.push(json!(tag));
            }
        }
    }

    /// Reports the windows a mixed batch opened, as the last call of a one-by-one group does.
    async fn finish_batch_windows(
        &self,
        inner: &mut Inner,
        calls: &[(AppCallCtx, AppMethod, Value)],
        planned: &[PlannedStep],
        outcomes: &mut [StepOutcome],
    ) {
        if planned
            .iter()
            .all(|step| step.method == AppMethod::PressKey)
            || self.is_emergency_stopped()
            || self.pause().is_paused()
        {
            return;
        }
        let Some((ctx, _, _)) = calls.last() else {
            return;
        };
        let Some(last) = outcomes.iter_mut().rev().find_map(|outcome| match outcome {
            Ok(reply) if reply.effect.may_have_landed() => Some(reply),
            _ => None,
        }) else {
            return;
        };
        let tracker_key = (ctx.thread.clone(), ctx.cell_id.clone());
        let Some(tracker) = inner.cell_trackers.remove(&tracker_key) else {
            return;
        };
        let Some(driver) = inner.driver.as_ref().filter(|d| !d.is_connection_lost()) else {
            return;
        };
        let via = DriverEvidenceVia {
            engine: self,
            driver,
        };
        let Ok(windows) =
            finish_cell_tracker(&via, Some(&tracker), false, Some(deadline_ms(ctx.deadline))).await
        else {
            return;
        };
        let Some(body) = last.value.as_object_mut() else {
            return;
        };
        if let Some(opened) = windows.windows_opened {
            body.insert("windowsOpened".into(), Value::Array(opened));
        }
        if let Some(truncated) = windows.windows_opened_truncated {
            body.insert("windowsOpenedTruncated".into(), json!(truncated));
        }
        if let Some(unverified) = windows.windows_opened_unverified {
            body.insert("windowsOpenedUnverified".into(), json!(unverified));
        }
    }

    async fn audit_batch_outcomes(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
        target: &BatchTarget,
        outcomes: &mut [StepOutcome],
        elapsed: Duration,
        resolve_ms: Option<u64>,
    ) {
        let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        let batch_ms = elapsed_ms.saturating_sub(resolve_ms.unwrap_or(0));
        for ((ctx, method, _), result) in calls.iter().zip(outcomes.iter_mut()) {
            let effect = match &*result {
                Ok(reply) => reply.effect,
                Err(error) => error.effect(),
            };
            let is_ok_unknown = matches!(&*result, Ok(reply) if reply.effect == Effect::Unknown);
            let step_ms = match &*result {
                Ok(reply) => reply
                    .value
                    .pointer("/result/stepDurationMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(batch_ms),
                Err(error) if error.code() == "not_run" => 0,
                Err(_) => batch_ms,
            };
            let mut terminal = crate::cua::audit_log::Record::new(
                ctx,
                *method,
                Some(effect),
                result.is_ok(),
                Some(step_ms),
            );
            if let Some(ms) = resolve_ms {
                terminal.set_resolve_ms(Some(ms));
            }
            if !is_ok_unknown {
                terminal.set_window(Some(target.window_id));
                terminal.set_bundle(Some(&target.app));
            }
            match &*result {
                Ok(reply) => {
                    let category = reply.value.get("category").and_then(Value::as_str);
                    let refusal = reply.value.get("refusal");
                    let field = |key: &str| refusal.and_then(|r| r.get(key));
                    if category == Some("refused")
                        && field("recoverable") == Some(&Value::Bool(true))
                    {
                        terminal.mark_refused_recoverable(
                            field("code")
                                .and_then(Value::as_str)
                                .unwrap_or("driver_refused"),
                            field("refusalCode").and_then(Value::as_str),
                        );
                    } else {
                        if category == Some("confirmed") && reply.effect == Effect::Started {
                            terminal.mark_completed();
                        }
                        terminal.classify(None);
                    }
                }
                Err(error) => terminal.classify(Some(error)),
            }
            let desk = self.desk.clone();
            let written = tokio::task::spawn_blocking(move || desk.audit(&terminal))
                .await
                .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
            self.publish_activity();
            if let Err(err) = written {
                tracing::error!(
                    target: "goat2_host::cua",
                    audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                    io_kind = ?err.kind(),
                    "computer audit outcome write failed in action batch"
                );
                if effect.may_have_landed() {
                    *result = Err(AppError::new(
                        "computer_audit_outcome_unknown",
                        "The action may have completed but its audit record failed.",
                        Effect::Unknown,
                    ));
                }
            }
        }
    }

    /// Waits for the window to come to rest after a batch that asked for it. Sends no input.
    pub(super) async fn settle_batch_window(&self, ctx: &AppCallCtx) -> Option<Value> {
        let Ok(mut inner_guard) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await
        else {
            return None;
        };
        let inner = &mut *inner_guard;
        if self.batch_held_back(ctx) || inner.unconfirmed_stop_fence {
            return None;
        }
        self.drain_revocations(inner);
        let key = Self::bound_key(ctx)?;
        Self::bound_window(inner, ctx).ok()?;
        let asked = Map::from_iter([("waitForSettle".to_owned(), json!(true))]);
        let request = SettleRequest::from_args("run_steps", &asked)?;
        // The wait puts its outcome on the reply it is given.
        let mut waited = AppReply {
            value: json!({}),
            effect: Effect::NotSent,
            image: None,
        };
        match self
            .settle_after_input(inner, ctx, &key, request, &mut waited)
            .await
        {
            Ok(()) => waited.value.get_mut("settle").map(Value::take),
            Err(error) => Some(json!({
                "settled": false,
                "outcome": "pending",
                "reason": error.code(),
                "observed_quiet_ms": 0,
                "samples": 0,
            })),
        }
    }
}
