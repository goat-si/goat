//! G-11: Bounded atomic `phone_batch` execution on [`Goat2PhoneEngine`].
//!
//! Guarantees:
//! - Atomic pre-flight validation of all `1..=16` steps into a closed [`PhoneBatchStep`] enum
//!   BEFORE step 0 executes; secrets (`fill_secret`, `fill_login`), auth handoffs (`wait_auth`),
//!   control/stop operations, and nested `batch` steps are structurally excluded.
//! - Forced fail-closed `stop_on_failure = true`: any `"stopOnFailure": false` argument is refused.
//! - Per-step pre-execution re-checks: cell deadline, emergency stop/pause, privacy curtain,
//!   adapter/engine taint, live mutation policy, collab yield, live `control_epoch`, snapshot
//!   staleness (retired after any mutating step until an in-batch `observe` refreshes it), and
//!   foreground `app_switched` guard.
//! - `sleep` and `assert` steps send nothing. App names resolve before step 0, so an ambiguous one
//!   refuses the whole batch, and the app it resolved to is the one the batch expects in front.
//! - An optional `finalObserve` runs only after every step succeeded. Its own failure is reported
//!   beside the result and never hides input that landed.
//! - Immediate abort without swallowing refusals or continuing after `taint_abort`, returning
//!   structured per-step receipts.

use serde_json::{Map, Value, json};

#[path = "phone_engine_batch_steps.rs"]
mod steps;
use self::steps::{ParsedBatch, PhoneBatchStep, parse_batch_steps};
use super::apps::OpenTarget;
use super::*;

/// How often a sleeping step looks for a stop or a curtain.
const SLEEP_CHECK: std::time::Duration = std::time::Duration::from_millis(250);
/// Cell time a sleep leaves for the reply.
const SLEEP_MARGIN: std::time::Duration = std::time::Duration::from_millis(500);
/// Room for the batch's own fields around its receipts.
const BATCH_FIELDS_BYTES: usize = 1024;
/// Fewest bytes worth a closing observation.
const MIN_OBSERVE_BYTES: usize = 4096;

fn effect_wire(effect: Effect) -> &'static str {
    match effect {
        Effect::NotSent => "not_sent",
        Effect::Started => "started",
        Effect::Unknown => "unknown",
    }
}

fn refusal_receipt(step_index: usize, method: &'static str, err: &PhoneError) -> Value {
    let verdict = if err.effect() == Effect::Unknown {
        "unverifiable"
    } else {
        "refused"
    };
    let mut obj = Map::new();
    obj.insert("stepIndex".into(), json!(step_index));
    obj.insert("method".into(), json!(method));
    obj.insert("verdict".into(), json!(verdict));
    obj.insert("effect".into(), json!(effect_wire(err.effect())));
    obj.insert("code".into(), json!(err.code()));
    obj.insert("message".into(), json!(err.message()));
    if let Some(next_step) = err.next_step() {
        obj.insert("nextStep".into(), json!(next_step));
    }
    if let Some(detail) = err.detail() {
        obj.insert("detail".into(), json!(detail.as_str()));
    }
    Value::Object(obj)
}

/// How long before the cell's deadline a closing observation is given up.
const CLOSING_READ_MARGIN: std::time::Duration = std::time::Duration::from_millis(300);

fn closing_read_too_slow() -> PhoneError {
    PhoneError::new(
        "deadline_exceeded",
        "The closing observation did not finish before the cell's time ran out; every step ran.",
        Effect::NotSent,
    )
    .with_next_step("Call phone.observe() in a new cell.")
}

/// A batch refused before its first step because step `idx` may never run.
fn denied_before_start(idx: usize, total_steps: usize, err: &PhoneError) -> PhoneReply {
    PhoneReply {
        value: json!({
            "halted": true,
            "haltReason": err.code(),
            "haltedAtStep": idx,
            "completedSteps": 0,
            "totalSteps": total_steps,
            "finalVerdict": "refused",
            "refusal": {
                "code": err.code(),
                "message": err.message(),
                "nextStep": err.next_step(),
                "stepIndex": idx,
            },
            "steps": [refusal_receipt(idx, "open_app", err)],
        }),
        effect: Effect::NotSent,
        image: None,
    }
}

impl Goat2PhoneEngine {
    /// Names every `open_app` step's app before the batch starts. `Err` refuses the whole batch;
    /// `Ok(Some(reply))` is the refusal of a protected app.
    async fn resolve_batch_apps(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        steps: &mut [PhoneBatchStep],
    ) -> Result<Option<PhoneReply>, PhoneError> {
        let total_steps = steps.len();
        for (idx, step) in steps.iter_mut().enumerate() {
            let PhoneBatchStep::OpenApp {
                args,
                bundle_id,
                resolved_from,
            } = step
            else {
                continue;
            };
            let target = self.resolve_open_target(ctx, binding, bundle_id).await?;
            if self.adapter.is_protected_app(&target.bundle_id) {
                let err = refusal("hard_denied_app");
                return Ok(Some(denied_before_start(idx, total_steps, &err)));
            }
            *args = json!({ "bundleId": target.bundle_id });
            *bundle_id = target.bundle_id;
            *resolved_from = target.resolved_from;
        }
        Ok(None)
    }

    /// Waits `ms`, ending early when the phone is stopped or curtained.
    async fn sleep_step(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        ms: u64,
    ) -> Result<PhoneReply, PhoneError> {
        let until = tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
        if until + SLEEP_MARGIN > ctx.deadline {
            return Err(refusal("deadline_exceeded"));
        }
        loop {
            let now = tokio::time::Instant::now();
            if now >= until {
                break;
            }
            tokio::time::sleep_until((now + SLEEP_CHECK).min(until)).await;
            if self.is_emergency_stopped() || self.is_device_stopped(&binding.device_id) {
                return Err(refusal("emergency_stopped"));
            }
            self.check_privacy_curtain(&binding.device_id)?;
        }
        Ok(PhoneReply {
            value: json!({ "sleptMs": ms }),
            effect: Effect::NotSent,
            image: None,
        })
    }

    /// One observation inside a batch, limited to the return bytes the receipts so far leave.
    async fn observe_in_batch(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
        bytes_left: usize,
    ) -> Result<PhoneReply, PhoneError> {
        let mut ctx = ctx.clone();
        ctx.limits.return_bytes = u32::try_from(bytes_left).unwrap_or(u32::MAX);
        let reply = self.handle_observe(&ctx, binding, args).await?;
        if !is_unchanged(&reply.value) {
            self.collab_observed(&binding.device_id);
            if let Some(ref hook) = ctx.cursor_batch_hook {
                hook.on_observe_reply(&reply.value, reply.image.as_ref());
            }
        }
        Ok(reply)
    }

    /// A batch press step goes to the adapter as a batch step, so a Home step never takes the
    /// single-action hung-app escape (#6367).
    async fn handle_batch_press(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let button = parse_nonempty_str(args, "button", "key")?;
        let receipt = self
            .adapter
            .act_batch_step(
                Self::command_target(binding),
                PhoneCommand::Button { button },
            )
            .await;
        map_receipt(receipt, true)
    }

    pub(super) async fn handle_batch(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        let ParsedBatch {
            mut steps,
            mut expected_fg,
            final_observe,
        } = parse_batch_steps(args)?;
        if let Some(denied) = self.resolve_batch_apps(ctx, binding, &mut steps).await? {
            return Ok(denied);
        }
        let total_steps = steps.len();
        let bytes_left = |receipts: &[Value]| {
            let used: usize = receipts.iter().map(|r| r.to_string().len() + 1).sum();
            (ctx.limits.return_bytes as usize).saturating_sub(used + BATCH_FIELDS_BYTES)
        };
        let mut receipts: Vec<Value> = Vec::with_capacity(total_steps);
        let mut any_started = false;
        let mut snapshot_retired = false;
        let mut active_in_batch_snapshot: Option<String> = None;
        let mut last_image: Option<super::super::AppImage> = None;
        // After `open_app` the cached foreground app is still the one before it. Comparing it says
        // nothing until a step observes; the adapter checks the live app before any input.
        let mut opened_unobserved = false;

        for (idx, step) in steps.iter().enumerate() {
            let method = step.method_name();
            let is_mutating = step.is_mutating();

            // 1. Pre-step guard checks (fail-closed BEFORE executing step `idx`).
            if let Err(guard_err) = self
                .preflight_batch_step(
                    ctx,
                    binding,
                    step,
                    expected_fg.as_deref().filter(|_| !opened_unobserved),
                    snapshot_retired,
                    active_in_batch_snapshot.as_deref(),
                )
                .await
            {
                receipts.push(refusal_receipt(idx, method, &guard_err));
                if let Some(old) = last_image.take() {
                    forget_picture(&mut receipts, &old.image_ref);
                }
                let overall_effect = if guard_err.effect() == Effect::Unknown {
                    Effect::Unknown
                } else if any_started {
                    Effect::Started
                } else {
                    Effect::NotSent
                };
                let halt_reason = if overall_effect == Effect::Unknown {
                    "taint_abort"
                } else {
                    guard_err.code()
                };
                return Ok(PhoneReply {
                    value: json!({
                        "halted": true,
                        "haltReason": halt_reason,
                        "haltedAtStep": idx,
                        "completedSteps": idx,
                        "totalSteps": total_steps,
                        "finalVerdict": if overall_effect == Effect::Unknown { "unverifiable" } else { "refused" },
                        "refusal": {
                            "code": guard_err.code(),
                            "message": guard_err.message(),
                            "nextStep": guard_err.next_step(),
                            "stepIndex": idx,
                        },
                        "steps": receipts,
                    }),
                    effect: overall_effect,
                    image: None,
                });
            }

            // 2. Dispatch step `idx` (cursor step hook runs strictly after preflight succeeds).
            let _step_cursor_guard = ctx
                .cursor_batch_hook
                .as_ref()
                .and_then(|hook| hook.on_step_start(idx, method, step.args_value()));
            let step_result = match step {
                PhoneBatchStep::Tap { args, .. } => {
                    self.with_input_budget(ctx, &binding.device_id, self.handle_tap(binding, args))
                        .await
                }
                PhoneBatchStep::Type { args } => {
                    self.with_input_budget(ctx, &binding.device_id, self.handle_type(binding, args))
                        .await
                }
                PhoneBatchStep::Swipe { args } => {
                    self.with_input_budget(
                        ctx,
                        &binding.device_id,
                        self.handle_swipe(binding, args),
                    )
                    .await
                }
                PhoneBatchStep::Press { args } => {
                    self.with_input_budget(
                        ctx,
                        &binding.device_id,
                        self.handle_batch_press(binding, args),
                    )
                    .await
                }
                PhoneBatchStep::PressKey { args } => {
                    self.with_input_budget(
                        ctx,
                        &binding.device_id,
                        self.handle_press_key(binding, args),
                    )
                    .await
                }
                PhoneBatchStep::OpenApp {
                    bundle_id,
                    resolved_from,
                    ..
                } => {
                    let target = OpenTarget {
                        bundle_id: bundle_id.clone(),
                        resolved_from: resolved_from.clone(),
                    };
                    self.with_input_budget(ctx, &binding.device_id, self.open_app(binding, target))
                        .await
                }
                PhoneBatchStep::WaitFor { args } => {
                    self.handle_wait_text(ctx, binding, args, true).await
                }
                PhoneBatchStep::WaitGone { args } => {
                    self.handle_wait_text(ctx, binding, args, false).await
                }
                PhoneBatchStep::WaitStable { args } => {
                    self.handle_wait_stable(ctx, binding, args).await
                }
                PhoneBatchStep::Observe { args } => {
                    self.observe_in_batch(ctx, binding, args, bytes_left(&receipts))
                        .await
                }
                PhoneBatchStep::Assert { assertion, .. } => {
                    self.handle_assert(ctx, binding, assertion).await
                }
                PhoneBatchStep::Sleep { ms, .. } => self.sleep_step(ctx, binding, *ms).await,
            };

            // 3. Process outcome: never swallow refusals, immediately abort on taint/refusal/app switch.
            match step_result {
                Ok(mut reply) => {
                    if reply.effect == Effect::Unknown {
                        let unknown_err = unknown_phone_error("batch_step_unknown");
                        receipts.push(refusal_receipt(idx, method, &unknown_err));
                        return Ok(PhoneReply {
                            value: json!({
                                "halted": true,
                                "haltReason": "taint_abort",
                                "haltedAtStep": idx,
                                "completedSteps": idx,
                                "totalSteps": total_steps,
                                "finalVerdict": "unverifiable",
                                "refusal": {
                                    "code": unknown_err.code(),
                                    "message": unknown_err.message(),
                                    "nextStep": unknown_err.next_step(),
                                    "stepIndex": idx,
                                },
                                "steps": receipts,
                            }),
                            effect: Effect::Unknown,
                            image: None,
                        });
                    }
                    if reply.effect.may_have_landed() {
                        any_started = true;
                    }
                    let observed_fg = reply
                        .value
                        .get("foregroundBundle")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let verdict = reply
                        .value
                        .get("verdict")
                        .and_then(Value::as_str)
                        .unwrap_or("confirmed");
                    let mut step_receipt = Map::new();
                    step_receipt.insert("stepIndex".into(), json!(idx));
                    step_receipt.insert("method".into(), json!(method));
                    step_receipt.insert("verdict".into(), json!(verdict));
                    step_receipt.insert("effect".into(), json!(effect_wire(reply.effect)));
                    step_receipt.insert("value".into(), reply.value.clone());
                    receipts.push(Value::Object(step_receipt));

                    if let Some(img) = reply.image.take() {
                        if let Some(old) = last_image.replace(img) {
                            forget_picture(&mut receipts, &old.image_ref);
                        }
                    }

                    // Update snapshot/foreground tracking.
                    match step {
                        PhoneBatchStep::OpenApp { bundle_id, .. } => {
                            expected_fg = Some(bundle_id.clone());
                            opened_unobserved = true;
                            snapshot_retired = true;
                            active_in_batch_snapshot = None;
                        }
                        PhoneBatchStep::WaitFor { .. } | PhoneBatchStep::WaitGone { .. } => {
                            opened_unobserved = false;
                        }
                        // The held snapshot stays as it was, retired or not.
                        PhoneBatchStep::Observe { .. } if is_unchanged(&reply.value) => {}
                        PhoneBatchStep::Observe { .. } => {
                            opened_unobserved = false;
                            snapshot_retired = false;
                            active_in_batch_snapshot = reply
                                .value
                                .get("snapshotId")
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            if let Some(ref fg) = observed_fg {
                                if let Some(ref exp) = expected_fg
                                    && !fg.eq_ignore_ascii_case(exp)
                                {
                                    let switch_err = app_switched_error();
                                    let mut payload = json!({
                                        "halted": true,
                                        "haltReason": "app_switched",
                                        "haltedAtStep": idx,
                                        "completedSteps": idx + 1,
                                        "totalSteps": total_steps,
                                        "finalVerdict": "refused",
                                        "refusal": {
                                            "code": switch_err.code(),
                                            "message": switch_err.message(),
                                            "nextStep": switch_err.next_step(),
                                            "stepIndex": idx,
                                        },
                                        "steps": receipts,
                                    });
                                    if let Some(ref img) = last_image
                                        && let Some(obj) = payload.as_object_mut()
                                    {
                                        obj.insert("imageRef".into(), json!(img.image_ref));
                                    }
                                    return Ok(PhoneReply {
                                        value: payload,
                                        effect: if any_started {
                                            Effect::Started
                                        } else {
                                            Effect::NotSent
                                        },
                                        image: last_image,
                                    });
                                } else if expected_fg.is_none() {
                                    expected_fg = Some(fg.clone());
                                }
                            }
                        }
                        _ if is_mutating => {
                            snapshot_retired = true;
                            active_in_batch_snapshot = None;
                        }
                        _ => {}
                    }
                }
                Err(err) => {
                    let is_unknown = err.effect() == Effect::Unknown;
                    if err.effect().may_have_landed() {
                        any_started = true;
                    }
                    receipts.push(refusal_receipt(idx, method, &err));
                    if let Some(old) = last_image.take() {
                        forget_picture(&mut receipts, &old.image_ref);
                    }
                    let overall_effect = if is_unknown {
                        Effect::Unknown
                    } else if any_started {
                        Effect::Started
                    } else {
                        Effect::NotSent
                    };
                    let halt_reason = if is_unknown {
                        "taint_abort"
                    } else {
                        err.code()
                    };
                    return Ok(PhoneReply {
                        value: json!({
                            "halted": true,
                            "haltReason": halt_reason,
                            "haltedAtStep": idx,
                            "completedSteps": idx,
                            "totalSteps": total_steps,
                            "finalVerdict": if is_unknown { "unverifiable" } else { "refused" },
                            "refusal": {
                                "code": err.code(),
                                "message": err.message(),
                                "nextStep": err.next_step(),
                                "stepIndex": idx,
                            },
                            "steps": receipts,
                        }),
                        effect: overall_effect,
                        image: None,
                    });
                }
            }
        }

        let mut payload = json!({
            "halted": false,
            "completedSteps": total_steps,
            "totalSteps": total_steps,
            "finalVerdict": "confirmed",
            "steps": receipts,
        });
        if let Some(options) = final_observe {
            let left = bytes_left(payload["steps"].as_array().map_or(&[], Vec::as_slice));
            let (key, value) = if left < MIN_OBSERVE_BYTES {
                ("finalObserve", json!({ "skipped": "return_budget" }))
            } else {
                // Given up in time for the cell to still hear about the steps that ran.
                let last_moment = ctx
                    .deadline
                    .checked_sub(CLOSING_READ_MARGIN)
                    .unwrap_or(ctx.deadline);
                let read = self.observe_in_batch(ctx, binding, &options, left);
                let closing = tokio::time::timeout_at(last_moment, read)
                    .await
                    .unwrap_or_else(|_| Err(closing_read_too_slow()));
                match closing {
                    Ok(mut reply) => {
                        if let Some(image) = reply.image.take()
                            && let Some(old) = last_image.replace(image)
                            && let Some(steps) = payload["steps"].as_array_mut()
                        {
                            forget_picture(steps, &old.image_ref);
                        }
                        if let Some(obj) = reply.value.as_object_mut() {
                            obj.remove("targetRef");
                        }
                        ("finalObservation", reply.value)
                    }
                    Err(err) => (
                        "finalObserve",
                        json!({
                            "code": err.code(),
                            "message": err.message(),
                            "nextStep": err.next_step(),
                        }),
                    ),
                }
            };
            payload[key] = value;
        }
        if let Some(ref img) = last_image
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("imageRef".into(), json!(img.image_ref));
        }
        Ok(PhoneReply {
            value: payload,
            effect: if any_started {
                Effect::Started
            } else {
                Effect::NotSent
            },
            image: last_image,
        })
    }

    async fn preflight_batch_step(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        step: &PhoneBatchStep,
        expected_fg: Option<&str>,
        snapshot_retired: bool,
        active_in_batch_snapshot: Option<&str>,
    ) -> Result<(), PhoneError> {
        if tokio::time::Instant::now() >= ctx.deadline {
            return Err(refusal("deadline_exceeded"));
        }
        if step.is_mutating() {
            self.require_input_budget(ctx, &binding.device_id)?;
        }
        if self.is_emergency_stopped() || self.is_device_stopped(&binding.device_id) {
            return Err(PhoneError::new(
                "emergency_stopped",
                "Phone emergency stop or pause is active; remaining batch steps were aborted.",
                Effect::NotSent,
            )
            .with_next_step("Resume phone control before sending another batch."));
        }
        self.check_privacy_curtain(&binding.device_id)?;

        // Check live taint before every step: never continue on a tainted device.
        let tainted = self
            .adapter
            .is_tainted(&binding.device_id)
            .await
            .unwrap_or(true);
        if tainted {
            let token = SafeRefusalCode::parse_or_unknown("tainted_session");
            return Err(PhoneError::new(
                "tainted_session",
                "Phone session is tainted; remaining batch steps were aborted before sending.",
                Effect::NotSent,
            )
            .with_next_step("Call phone.observe() in a new cell to clear taint before retrying.")
            .with_raw_code(token.clone())
            .with_detail(token));
        }

        // Foreground app-switch guard (unless the step explicitly opens a new app).
        if !matches!(step, PhoneBatchStep::OpenApp { .. })
            && let Some(expected) = expected_fg
            && let Some(actual) = self.adapter.last_foreground_bundle(&binding.device_id)
            && !actual.eq_ignore_ascii_case(expected)
        {
            return Err(app_switched_error());
        }

        // Snapshot staleness guard: after any mutating step inside the batch, @eN refs from an
        // earlier observation are retired until an in-batch `observe` refreshes the snapshot.
        if step.uses_element_ref() {
            if snapshot_retired {
                let token = SafeRefusalCode::parse_or_unknown("stale_snapshot");
                return Err(PhoneError::new(
                    "stale_snapshot",
                    "Earlier mutating step retired the prior observation snapshot; observe again before targeting @eN refs.",
                    Effect::NotSent,
                )
                .with_next_step("Insert an observe step or use coordinates after a mutating batch step.")
                .with_raw_code(token.clone())
                .with_detail(token));
            }
            if let (Some(active), Some(step_snap)) =
                (active_in_batch_snapshot, step.step_snapshot_id())
                && step_snap != active
            {
                let token = SafeRefusalCode::parse_or_unknown("stale_snapshot");
                return Err(PhoneError::new(
                    "stale_snapshot",
                    "Step snapshotId does not match the latest in-batch observation.",
                    Effect::NotSent,
                )
                .with_next_step("Target elements from the latest observation snapshot.")
                .with_raw_code(token.clone())
                .with_detail(token));
            }
        }

        if step.is_mutating() {
            self.require_mutation(&ctx.thread, &binding.device_id)
                .await?;
            self.require_collab(&binding.device_id)?;
            if let Some(expected_epoch) = binding.control_epoch
                && let Some(lock) = self.adapter.lock_state(&binding.device_id).await
                && (!lock.allow_control || lock.paused || lock.control_epoch != expected_epoch)
            {
                let token = SafeRefusalCode::parse_or_unknown("control_epoch_mismatch");
                return Err(PhoneError::new(
                    "control_locked",
                    "Phone control lease changed or expired mid-batch; remaining steps were aborted.",
                    Effect::NotSent,
                )
                .with_next_step("Call phone.claimControl() before retrying.")
                .with_raw_code(token.clone())
                .with_detail(token));
            }
            self.require_input_budget(ctx, &binding.device_id)?;
        }
        Ok(())
    }
}

/// A batch carries its last picture only. A step whose picture gave way says so, and no longer names
/// a ref that nothing resolves.
fn forget_picture(receipts: &mut [Value], image_ref: &str) {
    for receipt in receipts {
        let Some(value) = receipt.get_mut("value").and_then(Value::as_object_mut) else {
            continue;
        };
        if value.get("imageRef").and_then(Value::as_str) == Some(image_ref) {
            value.remove("imageRef");
            value.insert(
                "imageOmitted".into(),
                json!("a batch attaches only its last picture; observe outside the batch to keep each one"),
            );
        }
    }
}

fn app_switched_error() -> PhoneError {
    let token = SafeRefusalCode::parse_or_unknown("app_switched");
    PhoneError::new(
        "app_switched",
        "Phone foreground application switched unexpectedly mid-batch; remaining steps were aborted.",
        Effect::NotSent,
    )
    .with_next_step("Observe the current foreground app before continuing.")
    .with_raw_code(token.clone())
    .with_detail(token)
}

#[cfg(test)]
#[path = "phone_batch_tests.rs"]
mod tests;
