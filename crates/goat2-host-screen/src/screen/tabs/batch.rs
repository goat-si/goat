//! Bounded atomic `1..=25` browser action batching (`tab_batch`).
//!
//! Guarantees:
//! - Atomic pre-flight validation of all `1..=25` steps into a closed 18-method allowlist
//!   BEFORE step 0 executes; secrets (`tab_fill_*`), arbitrary JS (`tab_evaluate`), uploads,
//!   destructive/lifecycle ops (`close_tab`, `tab_clear_storage`, `tab_route`, `tab_unroute`),
//!   clipboard paste chords, `observe({ screenshot: true | annotate: true })`, `stopOnFailure: false`,
//!   and nested `tab_batch` are structurally excluded.
//! - Sequential execution with stop-on-refusal and ZERO retry after any failure
//!   (`BatchEffect::NotSent`, `BatchEffect::Started`, or `BatchEffect::Unknown`).
//! - Accurate `BatchEffect` accounting:
//!   - Step 0 clean refusal -> `BatchEffect::NotSent` (`may_have_landed = false`).
//!   - Step `k > 0` clean refusal (or `scrolled_*` refusal) -> `BatchEffect::Started` (`may_have_landed = true`),
//!     returning a structured halted receipt without spuriously tripping `cell_halted_by`.
//!   - Any step ending in `BatchEffect::Unknown` (`unknown_outcome`, `possibleCommit`, `redaction_refused`,
//!     etc.) -> releases reserved site notes and returns an error frame with `possibleCommit: true`
//!     and a strictly PII-free `batchSummary`, tripping the 3-surface `cell_halted_by` interlock.

use super::*;
use crate::screen::child::tab_call::{TabClipboardChord, classify_tab_press_key_clipboard_chord};
use serde_json::Map;

pub(super) const BROWSER_BATCH_MIN_STEPS: usize = 1;
pub(super) const BROWSER_BATCH_MAX_STEPS: usize = 25;

/// Minimum per-step `return_bytes` cap passed to an in-batch step when budget allows.
const MIN_STEP_RETURN_BYTES: usize = 4_096;
/// Envelope overhead reserved per remaining step receipt when allocating in-batch budgets.
const RECEIPT_OVERHEAD_PER_STEP_BYTES: usize = 256;
/// Outer batch wrapper overhead reserved from `ctx.return_bytes`.
const BATCH_ENVELOPE_OVERHEAD_BYTES: usize = 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BatchEffect {
    NotSent,
    Started,
    Unknown,
}

impl BatchEffect {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::NotSent => "not_sent",
            Self::Started => "started",
            Self::Unknown => "unknown",
        }
    }

    pub(super) fn may_have_landed(self) -> bool {
        !matches!(self, Self::NotSent)
    }
}

struct ParsedBatchStep {
    method: TabMethod,
    wire_name: &'static str,
    args: Map<String, Value>,
    /// Every element-ref slot in this step, carrying its optional `observationId`.
    element_ref_obs_ids: Vec<Option<String>>,
}

/// Closed 18-method allowlist permitted inside `tab_batch`. `dom_settle` exists only here.
fn parse_allowed_step_method(raw: &str) -> Option<(TabMethod, &'static str)> {
    Some(match raw {
        "click" => (TabMethod::Click, "click"),
        "right_click" => (TabMethod::RightClick, "right_click"),
        "hover" => (TabMethod::Hover, "hover"),
        "type_text" => (TabMethod::TypeText, "type_text"),
        "press_key" => (TabMethod::PressKey, "press_key"),
        "scroll" => (TabMethod::Scroll, "scroll"),
        "set_value" => (TabMethod::SetValue, "set_value"),
        "drag" => (TabMethod::Drag, "drag"),
        "select_text" => (TabMethod::SelectText, "select_text"),
        "select" => (TabMethod::Select, "select"),
        "navigate_tab" => (TabMethod::Navigate, "navigate_tab"),
        "back_tab" => (TabMethod::Back, "back_tab"),
        "forward_tab" => (TabMethod::Forward, "forward_tab"),
        "reload_tab" => (TabMethod::Reload, "reload_tab"),
        "wait_for" => (TabMethod::WaitFor, "wait_for"),
        "dom_settle" => (TabMethod::DomSettle, "dom_settle"),
        "verify_state" => (TabMethod::VerifyState, "verify_state"),
        "observe" => (TabMethod::Observe, "observe"),
        _ => return None,
    })
}

fn collect_element_ref_obs_ids(args: &Value) -> Vec<Option<String>> {
    let mut out = Vec::new();
    let mut push_ref = |val: Option<&Value>| {
        if let Some(obj) = val.and_then(Value::as_object) {
            let obs_id = obj
                .get("observationId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            out.push(obs_id);
        }
    };
    push_ref(args.get("ref"));
    push_ref(args.get("sourceRef"));
    push_ref(args.get("destinationRef"));
    if let Some(target) = args.get("target").and_then(Value::as_object) {
        push_ref(target.get("ref"));
        push_ref(target.get("elementRef"));
    }
    if let Some(cond) = args.get("condition").and_then(Value::as_object) {
        push_ref(cond.get("ref"));
        if let Some(target) = cond.get("target").and_then(Value::as_object) {
            push_ref(target.get("ref"));
            push_ref(target.get("elementRef"));
        }
    }
    out
}

fn preflight_step_request(
    method: TabMethod,
    args: &Value,
    ctx: &TabCallCtx<'_>,
    tab_ref: &ScreenTabRef,
    tabs: &Mutex<super::super::child::Bindings>,
) -> Result<ScreenTabRequest, Value> {
    let url = || {
        args.get("url")
            .and_then(Value::as_str)
            .and_then(ScreenRelayUrl::new)
    };
    let bad_url = || {
        invalid_arg(
            "A url of 1 to 8192 characters without control characters is needed; nothing was sent.",
            "Pass a full url, for example http://localhost:3000.",
        )
    };
    let mut annotate_marks = false;
    let mut observe_meta = None;
    let mut staged_roots = None;
    let mut staged_dirs = Vec::new();
    match method {
        TabMethod::Navigate
        | TabMethod::Back
        | TabMethod::Forward
        | TabMethod::Observe
        | TabMethod::Click
        | TabMethod::RightClick
        | TabMethod::Hover
        | TabMethod::TypeText
        | TabMethod::PressKey
        | TabMethod::Scroll
        | TabMethod::SetValue
        | TabMethod::Drag
        | TabMethod::SelectText
        | TabMethod::VerifyState
        | TabMethod::WaitFor => input_request(
            method,
            args,
            ctx,
            tab_ref,
            &url,
            &bad_url,
            false,
            &mut annotate_marks,
            &mut observe_meta,
        )
        .map_err(|(body, _)| body),
        TabMethod::Reload | TabMethod::Select | TabMethod::DomSettle => page_request(
            method,
            args,
            ctx,
            tab_ref,
            &bad_url,
            tabs,
            &mut staged_roots,
            &mut staged_dirs,
        )
        .map_err(|(body, _)| body),
        _ => Err(invalid_arg(
            "tab.batch step method is not allowed; nothing was sent.",
            "Use allowed browser interaction, navigation, wait, verify, or observe steps.",
        )),
    }
}

/// Lightweight structural preflight used by `tab_call.rs` BEFORE charging extra `CallBudget`
/// slots or calling `note_tab_open()`, so invalid batches never burn extra call slots.
pub(crate) fn preflight_batch_budget_info(
    turn_id: &str,
    frame: &Value,
    tabs: &Mutex<super::super::child::Bindings>,
) -> Option<(u32, bool)> {
    let args = first_arg(frame);
    let obj = args.as_object()?;
    let target = frame.get("targetRef")?;
    if args.get("targetRef") != Some(target) {
        return None;
    }
    {
        let table = tabs.lock().unwrap_or_else(|e| e.into_inner());
        if table.turn != turn_id {
            return None;
        }
        let stored = table.tabs.get(target.get("id")?.as_str()?)?;
        if stored.minted != *target {
            return None;
        }
    }
    if obj
        .keys()
        .any(|k| k != "targetRef" && k != "steps" && k != "stopOnFailure")
    {
        return None;
    }
    if let Some(stop_flag) = obj.get("stopOnFailure")
        && stop_flag != &Value::Bool(true)
    {
        return None;
    }
    let raw_steps = obj.get("steps").and_then(Value::as_array)?;
    if !(BROWSER_BATCH_MIN_STEPS..=BROWSER_BATCH_MAX_STEPS).contains(&raw_steps.len()) {
        return None;
    }
    let mut has_open = false;
    for raw in raw_steps {
        let step_obj = raw.as_object()?;
        if step_obj.keys().any(|k| k != "method" && k != "args") {
            return None;
        }
        let (method, _) = parse_allowed_step_method(step_obj.get("method")?.as_str()?)?;
        if matches!(method, TabMethod::Navigate | TabMethod::Reload) {
            has_open = true;
        }
        if let Some(step_args) = step_obj.get("args")
            && !step_args.is_null()
        {
            let map = step_args.as_object()?;
            if map.contains_key("targetRef") {
                return None;
            }
            if method == TabMethod::Observe
                && (map.get("screenshot") == Some(&Value::Bool(true))
                    || map.get("annotate") == Some(&Value::Bool(true)))
            {
                return None;
            }
            if method == TabMethod::PressKey
                && classify_tab_press_key_clipboard_chord(map) == Some(TabClipboardChord::Paste)
            {
                return None;
            }
        }
    }
    Some(((raw_steps.len() - 1) as u32, has_open))
}

fn parse_and_preflight_batch(
    ctx: &TabCallCtx<'_>,
    frame: &Value,
    tabs: &Mutex<super::super::child::Bindings>,
    policy: &crate::screen::browser_policy::BrowserPolicy,
) -> Result<(Value, Vec<ParsedBatchStep>), Value> {
    let args = first_arg(frame);
    let Some(obj) = args.as_object() else {
        return Err(invalid_arg(
            "tab.batch requires an object argument with steps; nothing was sent.",
            "Pass tab.batch(steps) with 1 to 25 steps.",
        ));
    };

    // Resolve bound tab targetRef from host table before validating steps.
    let target = frame.get("targetRef");
    let resolved = (|| -> Option<(Value, ScreenTabRef, Option<String>)> {
        let target = target?;
        if args.get("targetRef") != Some(target) {
            return None;
        }
        let table = tabs.lock().unwrap_or_else(|e| e.into_inner());
        if table.turn != ctx.turn_id {
            return None;
        }
        let stored = table.tabs.get(target.get("id")?.as_str()?)?;
        (stored.minted == *target).then(|| {
            (
                stored.minted.clone(),
                stored.tab.clone(),
                stored.last_url.clone(),
            )
        })
    })();
    let Some((minted, tab_ref, initial_tab_url)) = resolved else {
        return Err(refused(
            "stale_reference",
            "The tab target is no longer valid; nothing was sent.",
            "Open the tab again with screen.openTab({url}) in this turn.",
        ));
    };

    for key in obj.keys() {
        if key != "targetRef" && key != "steps" && key != "stopOnFailure" {
            return Err(invalid_arg(
                "Unknown option passed to tab.batch; nothing was sent.",
                "Pass only steps (and optionally stopOnFailure: true).",
            ));
        }
    }
    if let Some(stop_flag) = obj.get("stopOnFailure")
        && stop_flag != &Value::Bool(true)
    {
        return Err(invalid_arg(
            "tab.batch always stops on the first refusal; stopOnFailure: false is forbidden; nothing was sent.",
            "Omit stopOnFailure or set stopOnFailure: true.",
        ));
    }

    let Some(raw_steps) = obj.get("steps").and_then(Value::as_array) else {
        return Err(invalid_arg(
            "tab.batch requires a non-empty steps array of 1 to 25 steps; nothing was sent.",
            "Pass between 1 and 25 step objects.",
        ));
    };
    if !(BROWSER_BATCH_MIN_STEPS..=BROWSER_BATCH_MAX_STEPS).contains(&raw_steps.len()) {
        return Err(invalid_arg(
            "tab.batch accepts between 1 and 25 steps per batch; nothing was sent.",
            "Split larger sequences into batches of at most 25 steps.",
        ));
    }

    // Fenced blocked_host on current tab page applies to all non-Close requests (Close is excluded).
    if let Some(url) = initial_tab_url.as_deref().filter(|u| {
        goat2_contracts::blocked_browser_hosts::url_is_blocked(u, &policy.blocked_hosts)
    }) {
        return Err(blocked_host::blocked(url, &policy.blocked_hosts));
    }

    let mut steps = Vec::with_capacity(raw_steps.len());
    let mut seen_navigation = false;

    for raw in raw_steps {
        let Some(step_obj) = raw.as_object() else {
            return Err(invalid_arg(
                "Every tab.batch step must be an object { method, args? }; nothing was sent.",
                "Pass step objects with method and optional args.",
            ));
        };
        if step_obj.keys().any(|k| k != "method" && k != "args") {
            return Err(invalid_arg(
                "Each tab.batch step may only contain method and args fields; nothing was sent.",
                "Remove unexpected fields from the batch step.",
            ));
        }
        let Some(method_str) = step_obj.get("method").and_then(Value::as_str) else {
            return Err(invalid_arg(
                "Each tab.batch step requires a string method; nothing was sent.",
                "Pass a valid browser step method name.",
            ));
        };
        let Some((method, wire_name)) = parse_allowed_step_method(method_str) else {
            return Err(invalid_arg(
                "tab.batch step method is not allowed (secrets, evaluate, upload, close, storage, routes, and nested batches are forbidden); nothing was sent.",
                "Use only allowed browser interaction, navigation, wait, verify, or observe steps.",
            ));
        };
        let step_args_map: Map<String, Value> = match step_obj.get("args") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return Err(invalid_arg(
                    "tab.batch step args must be an object; nothing was sent.",
                    "Pass an object for step.args.",
                ));
            }
        };
        if step_args_map.contains_key("targetRef") {
            return Err(invalid_arg(
                "tab.batch steps must not specify a nested targetRef; nothing was sent.",
                "Remove targetRef from individual batch step args.",
            ));
        }
        if method == TabMethod::Observe
            && (step_args_map.get("screenshot") == Some(&Value::Bool(true))
                || step_args_map.get("annotate") == Some(&Value::Bool(true)))
        {
            return Err(invalid_arg(
                "In-batch observe does not support screenshot or annotate; nothing was sent.",
                "Call tab.screenshot() or tab.annotatedScreenshot() outside tab.batch().",
            ));
        }
        if method == TabMethod::PressKey
            && classify_tab_press_key_clipboard_chord(&step_args_map)
                == Some(TabClipboardChord::Paste)
        {
            return Err(
                json!({"error": crate::screen::child::tab_call::clipboard_paste_blocked_error()}),
            );
        }

        let step_args_val = Value::Object(step_args_map.clone());
        // Every screenshot point is checked before the first step runs; each is converted when sent.
        map_call_points(&step_args_val, tabs, &minted, &tab_ref)?;
        let req = preflight_step_request(method, &step_args_val, ctx, &tab_ref, tabs)?;

        // Check every navigate target URL upfront; check initial-page Tier A / auth_wall only
        // up to the first navigation step (so `[navigate_tab(safe), observe]` from Tier A works).
        if method == TabMethod::Navigate
            && let Some(refusal) = blocked_host::refusal(&policy.blocked_hosts, &req, None)
                .or_else(|| agent_url::refusal(&req, None, &policy.blocked_hosts))
        {
            return Err(refusal);
        }
        if !seen_navigation
            && let Some(refusal) =
                agent_url::refusal(&req, initial_tab_url.as_deref(), &policy.blocked_hosts)
                    .or_else(|| auth_wall::refusal(method, initial_tab_url.as_deref()))
        {
            return Err(refusal);
        }
        if matches!(
            method,
            TabMethod::Navigate | TabMethod::Back | TabMethod::Forward
        ) {
            seen_navigation = true;
        }

        let element_ref_obs_ids = collect_element_ref_obs_ids(&step_args_val);
        steps.push(ParsedBatchStep {
            method,
            wire_name,
            args: step_args_map,
            element_ref_obs_ids,
        });
    }

    Ok((minted, steps))
}

fn classify_step_error_effect(
    step_method: TabMethod,
    err_obj: &Value,
    step_may_have_landed: bool,
) -> BatchEffect {
    let code = err_obj
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("unknown_outcome");
    let is_scrolled_refusal = matches!(code, "not_in_viewport" | "occluded")
        && err_obj
            .get("detail")
            .and_then(|d| d.get("scrolled"))
            .and_then(Value::as_bool)
            == Some(true)
        && err_obj
            .get("detail")
            .and_then(|d| d.get("clickSent"))
            .and_then(Value::as_bool)
            == Some(false);
    if is_scrolled_refusal {
        return BatchEffect::Started;
    }
    let possible_commit = err_obj
        .get("safety")
        .and_then(|s| s.get("possibleCommit"))
        .and_then(Value::as_bool)
        == Some(true);
    let effect_started = err_obj
        .get("effectStarted")
        .and_then(Value::as_bool)
        .unwrap_or(step_may_have_landed);
    if possible_commit
        || matches!(
            code,
            "unknown_outcome" | "redaction_refused" | "redaction_history_lost"
        )
        || (code == "reply_too_large" && (step_may_have_landed || step_method.effecting()))
    {
        return BatchEffect::Unknown;
    }
    if step_may_have_landed || effect_started {
        BatchEffect::Started
    } else {
        BatchEffect::NotSent
    }
}

/// A page that cannot answer the settle check almost always shows a JavaScript dialog. The general advice for
/// `unavailable` (open the desktop app) would send the agent the wrong way.
fn explain_settle_refusal(step_body: &mut Value) {
    if let Some(error) = step_body.get_mut("error").and_then(Value::as_object_mut)
        && error.get("code").and_then(Value::as_str) == Some("unavailable")
    {
        error.insert(
            "message".into(),
            json!("The page did not answer the settle check."),
        );
        error.insert(
            "nextStep".into(),
            json!("Call tab.observe(): when it shows a dialog, answer it with tab.dialog(\"accept\") or tab.dialog(\"dismiss\"), then go on."),
        );
    }
}

fn refusal_step_receipt(
    step_index: usize,
    wire_name: &'static str,
    effect: BatchEffect,
    err_obj: &Value,
) -> Value {
    let code = err_obj
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("refused");
    let message = err_obj
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("Step refused.");
    let verdict = if effect == BatchEffect::Unknown {
        "unverifiable"
    } else {
        "refused"
    };
    let mut receipt = Map::new();
    receipt.insert("stepIndex".into(), json!(step_index));
    receipt.insert("method".into(), json!(wire_name));
    receipt.insert("verdict".into(), json!(verdict));
    receipt.insert("effect".into(), json!(effect.as_str()));
    receipt.insert("code".into(), json!(code));
    receipt.insert("message".into(), json!(message));
    if let Some(next_step) = err_obj.get("nextStep").and_then(Value::as_str) {
        receipt.insert("nextStep".into(), json!(next_step));
    }
    receipt.insert("effectStarted".into(), json!(effect.may_have_landed()));
    receipt.insert("nothingSent".into(), json!(!effect.may_have_landed()));
    Value::Object(receipt)
}

#[path = "batch_compact.rs"]
mod batch_compact;
use batch_compact::{BatchSiteNotesGuard, build_pii_free_batch_summary, finalize_batch_result};

/// Executes a bounded `1..=25` browser action batch on a single bound tab.
pub(super) async fn execute_batch(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    frame: &Value,
    tabs: &Mutex<super::super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
    delivery: &mut CallDelivery<'_>,
) -> (Value, bool) {
    let policy = ctx.browser_policy.browser_policy();
    if !policy.allows_agents() {
        return (browser_disabled(policy), false);
    }
    let Some(port) = port else {
        return (unavailable(), false);
    };
    if !port.enabled() {
        return (
            refused(
                "browser_unavailable",
                "Desktop tab automation is switched off on this host; nothing was sent.",
                "Tab automation is switched off on this host (GOAT2_SCREEN_RELAY=0); report the blocker and hand rendering to a GOAT browser worker.",
            ),
            false,
        );
    }

    let (minted_ref, steps) = match parse_and_preflight_batch(ctx, frame, tabs, &policy) {
        Ok(parsed) => parsed,
        Err(refusal_body) => return (refusal_body, false),
    };

    let total_steps = steps.len();
    let mut receipts: Vec<Value> = Vec::with_capacity(total_steps);
    let mut reserved_origins = BatchSiteNotesGuard::new(ctx);
    let mut any_started = false;
    let mut snapshot_retired = false;
    let mut active_in_batch_obs_id: Option<String> = None;
    let mut used_receipt_bytes = BATCH_ENVELOPE_OVERHEAD_BYTES;

    for (idx, step) in steps.iter().enumerate() {
        // 1. Per-step pre-execution guards (fail-closed BEFORE dispatching step `idx`).
        let preflight_err: Option<Value> = if Instant::now() >= ctx.deadline {
            Some(refused(
                "not_sent",
                "The batch step was not sent: the cell's deadline passed before sending; remaining steps were aborted.",
                "Run remaining steps in a fresh cell.",
            ))
        } else {
            let live_policy = ctx.browser_policy.browser_policy();
            if !live_policy.allows_agents() {
                Some(browser_disabled(live_policy))
            } else if !step.element_ref_obs_ids.is_empty() {
                if snapshot_retired {
                    Some(refused(
                        "stale_snapshot",
                        "Earlier mutating step retired the prior observation snapshot; observe again before targeting element refs.",
                        "Use a CSS selector, coordinates, or run a fresh observe() outside or before targeting refs.",
                    ))
                } else if let Some(active_id) = active_in_batch_obs_id.as_deref()
                    && step
                        .element_ref_obs_ids
                        .iter()
                        .any(|obs_id| obs_id.as_deref() != Some(active_id))
                {
                    Some(refused(
                        "stale_snapshot",
                        "Element ref observationId does not match the latest in-batch observation.",
                        "Target elements from the latest observation or use a CSS selector/coordinates.",
                    ))
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(err_body) = preflight_err {
            let err_obj = err_body.get("error").unwrap_or(&err_body);
            let overall_effect = if any_started {
                BatchEffect::Started
            } else {
                BatchEffect::NotSent
            };
            receipts.push(refusal_step_receipt(
                idx,
                step.wire_name,
                BatchEffect::NotSent,
                err_obj,
            ));
            let code = err_obj
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("refused");
            let payload = json!({
                "halted": true,
                "haltReason": code,
                "haltedAtStep": idx,
                "completedSteps": idx,
                "totalSteps": total_steps,
                "effect": overall_effect.as_str(),
                "effectStarted": overall_effect.may_have_landed(),
                "nothingSent": !overall_effect.may_have_landed(),
                "finalVerdict": "refused",
                "refusal": {
                    "code": code,
                    "message": err_obj.get("message").and_then(Value::as_str).unwrap_or("Step refused."),
                    "nextStep": err_obj.get("nextStep").and_then(Value::as_str),
                    "stepIndex": idx,
                    "effect": BatchEffect::NotSent.as_str(),
                },
                "steps": receipts,
            });
            return finalize_batch_result(
                ctx,
                payload,
                overall_effect,
                &mut reserved_origins,
                delivery,
            );
        }

        // 2. Allocate bounded per-step return budget so in-batch observes stay within ctx.return_bytes.
        let remaining_steps_after = total_steps.saturating_sub(idx + 1);
        let reserve_for_rest = remaining_steps_after * RECEIPT_OVERHEAD_PER_STEP_BYTES;
        let step_budget = ctx
            .return_bytes
            .saturating_sub(used_receipt_bytes)
            .saturating_sub(reserve_for_rest)
            .max(MIN_STEP_RETURN_BYTES.min(ctx.return_bytes));
        let step_ctx = TabCallCtx {
            thread: ctx.thread,
            run_id: ctx.run_id,
            turn_id: ctx.turn_id,
            cell_id: ctx.cell_id,
            call_id: ctx.call_id,
            deadline: ctx.deadline,
            return_bytes: step_budget,
            image_bytes: ctx.image_bytes,
            cursor_phases: ctx.cursor_phases,
            secret_requests: ctx.secret_requests,
            binding_hints: ctx.binding_hints,
            upload_roots: ctx.upload_roots,
            site_notes: ctx.site_notes,
            browser_policy: ctx.browser_policy,
        };

        let mut step_args = step.args.clone();
        step_args.insert("targetRef".into(), minted_ref.clone());
        let step_frame = json!({
            "callId": ctx.call_id,
            "method": step.wire_name,
            "targetRef": minted_ref,
            "args": [Value::Object(step_args)],
        });
        let mut step_delivery = CallDelivery {
            clipboard_paste: TabClipboardPaste::NotPaste,
            delivered_site_note_origins: Vec::new(),
        };

        // 3. Execute step `idx` directly through `call_single_step` (zero recursion, zero retry).
        let (mut step_body, step_landed) = call_single_step(
            Some(port),
            &step_ctx,
            step.method,
            &step_frame,
            tabs,
            images,
            &mut step_delivery,
        )
        .await;
        if step.method == TabMethod::DomSettle {
            explain_settle_refusal(&mut step_body);
        }
        for origin in step_delivery.delivered_site_note_origins {
            reserved_origins.push(idx, origin);
        }

        // 4. Process step outcome with strict stop-on-refusal and accurate Effect accounting.
        if let Some(err_obj) = step_body.get("error") {
            let step_effect = classify_step_error_effect(step.method, err_obj, step_landed);
            let overall_effect = if step_effect == BatchEffect::Unknown {
                BatchEffect::Unknown
            } else if step_effect == BatchEffect::Started || any_started {
                BatchEffect::Started
            } else {
                BatchEffect::NotSent
            };
            receipts.push(refusal_step_receipt(
                idx,
                step.wire_name,
                step_effect,
                err_obj,
            ));

            let code = err_obj
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("unknown_outcome");
            let message = err_obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Browser batch step failed.");
            let next_step = err_obj
                .get("nextStep")
                .and_then(Value::as_str)
                .unwrap_or("Observe the tab before retrying; never resend blindly.");

            if overall_effect == BatchEffect::Unknown {
                // Unknown effect: release all reserved site notes and return an error frame with
                // `possibleCommit: true` + PII-free `batchSummary` so `tab_call.rs` trips `cell_halted_by`.
                reserved_origins.release_all();
                let summary = build_pii_free_batch_summary(idx, total_steps, &receipts);
                let mut err_val = json!({
                    "code": code,
                    "message": message,
                    "nextStep": next_step,
                    "effectStarted": true,
                    "nothingSent": false,
                    "safety": {"possibleCommit": true},
                    "batchSummary": summary,
                });
                if json_byte_len(&err_val) > ctx.return_bytes {
                    if let Some(sum) = err_val
                        .get_mut("batchSummary")
                        .and_then(Value::as_object_mut)
                    {
                        sum.remove("steps");
                    }
                    if json_byte_len(&err_val) > ctx.return_bytes
                        && let Some(obj) = err_val.as_object_mut()
                    {
                        obj.remove("batchSummary");
                    }
                }
                return (json!({"error": err_val}), true);
            }

            let payload = json!({
                "halted": true,
                "haltReason": code,
                "haltedAtStep": idx,
                "completedSteps": idx,
                "totalSteps": total_steps,
                "effect": overall_effect.as_str(),
                "effectStarted": overall_effect.may_have_landed(),
                "nothingSent": !overall_effect.may_have_landed(),
                "finalVerdict": "refused",
                "refusal": {
                    "code": code,
                    "message": message,
                    "nextStep": next_step,
                    "stepIndex": idx,
                    "effect": step_effect.as_str(),
                },
                "steps": receipts,
            });
            return finalize_batch_result(
                ctx,
                payload,
                overall_effect,
                &mut reserved_origins,
                delivery,
            );
        }

        // Step succeeded
        if step_landed {
            any_started = true;
        }
        let step_result = step_body.get("result");
        let step_val = step_result
            .and_then(|r| r.get("v"))
            .cloned()
            .unwrap_or(Value::Null);
        let default_verdict = if step.method.effecting() {
            "unverifiable"
        } else {
            "confirmed"
        };
        let verdict = step_result
            .and_then(|r| r.get("c"))
            .and_then(Value::as_str)
            .unwrap_or(default_verdict);

        let receipt = json!({
            "stepIndex": idx,
            "method": step.wire_name,
            "verdict": verdict,
            "effect": if step_landed { "started" } else { "not_sent" },
            "value": step_val,
        });
        used_receipt_bytes = used_receipt_bytes.saturating_add(json_byte_len(&receipt));
        receipts.push(receipt);

        if step.method == TabMethod::Observe {
            snapshot_retired = false;
            active_in_batch_obs_id = receipts
                .last()
                .and_then(|r| r.get("value"))
                .and_then(|v| v.get("observationId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        } else if step.method.effecting() {
            snapshot_retired = true;
            active_in_batch_obs_id = None;
        }
    }

    let overall_effect = if any_started {
        BatchEffect::Started
    } else {
        BatchEffect::NotSent
    };
    let final_verdict = if receipts
        .iter()
        .any(|r| r.get("verdict").and_then(Value::as_str) == Some("suspected_noop"))
    {
        "suspected_noop"
    } else if receipts
        .iter()
        .any(|r| r.get("verdict").and_then(Value::as_str) == Some("unverifiable"))
    {
        "unverifiable"
    } else {
        "confirmed"
    };
    let payload = json!({
        "halted": false,
        "completedSteps": total_steps,
        "totalSteps": total_steps,
        "effect": overall_effect.as_str(),
        "effectStarted": any_started,
        "nothingSent": !any_started,
        "finalVerdict": final_verdict,
        "steps": receipts,
    });
    finalize_batch_result(
        ctx,
        payload,
        overall_effect,
        &mut reserved_origins,
        delivery,
    )
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
