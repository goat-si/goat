//! app.selectOption: chooses one option of a macOS pop-up button, menu button or combo box through the
//! helper's Accessibility actions (AXDropdownSelector.swift). The driver never sees this call, so it passes
//! the same checks here that send_input_raw makes for driver input.

#![allow(
    clippy::result_large_err,
    reason = "AppError is the crate-wide CUA error type"
)]

use super::*;
use crate::cua::desktop::guards::{SendPolicy, chat_app_name, send_policy};

const TOOL: &str = "select_option";
/// Helper feature that offers the call.
const FEATURE: &str = "dropdownSelect";
const ROLES: &[&str] = &["AXPopUpButton", "AXMenuButton", "AXComboBox"];
const MAX_TITLE_UTF16: usize = 512;
/// The helper bounds each Accessibility request itself; this bounds the whole choice.
const RPC_LIMIT: Duration = Duration::from_secs(10);
/// What the helper may use before it activates an option, and the time left for it to finish and answer.
const HELPER_BUDGET: Duration = Duration::from_secs(6);
const ANSWER_TIME: Duration = Duration::from_secs(4);
const MIN_REMAINING: Duration = Duration::from_secs(5);

fn refused(code: &'static str, message: &'static str, next: &'static str) -> AppError {
    not_sent(code, message, next)
}

/// Why this session cannot choose an option by its title. A helper can run and still not offer it.
fn not_offered(on_macos: bool, has_helper: bool) -> AppError {
    let message = match (on_macos, has_helper) {
        (false, _) => "selectOption works only on macOS; nothing was sent.",
        (true, false) => {
            "This session runs without the computer use helper, which chooses options by title; nothing was sent."
        }
        (true, true) => {
            "The computer use helper does not offer selectOption in this session; nothing was sent."
        }
    };
    refused(
        "unsupported",
        message,
        "Use app.setValue(target, title) and observe to confirm. If that is refused too, click the control, observe its open menu and click the option by its number.",
    )
}

/// The helper's answer as the agent sees it.
fn option_reply(answer: &Value) -> Result<AppReply, AppError> {
    let status = answer.get("status").and_then(Value::as_str).unwrap_or("");
    let acted = answer.get("acted") != Some(&Value::Bool(false));
    let (category, effect) = match (status, acted) {
        ("already_selected", false) => ("confirmed", Effect::NotSent),
        ("selected", _) => ("confirmed", Effect::Started),
        ("unverifiable", _) => ("unverifiable", Effect::Unknown),
        ("prefix_collision_ambiguous", false) => {
            return Err(refused(
                "prefix_collision_ambiguous",
                "More than one option matches that title; nothing was chosen.",
                "Pass the option's whole title.",
            ));
        }
        ("option_not_found", false) => {
            return Err(refused(
                "option_not_found",
                "The control has no option with that title; nothing was chosen.",
                "Observe the control and pass a title it lists.",
            ));
        }
        ("menu_did_not_open", false) => {
            return Err(refused(
                "menu_did_not_open",
                "The control's menu did not open, also after one more try; nothing was chosen.",
                "Observe the window, then try app.setValue(target, title).",
            ));
        }
        ("timed_out", false) => {
            return Err(refused(
                "deadline",
                "The app answered too slowly; nothing was chosen.",
                "Observe the window, then try again.",
            ));
        }
        ("control_not_actionable", false) => {
            return Err(refused(
                "control_not_actionable",
                "The control cannot be used right now; nothing was chosen.",
                "Observe the window again before retrying.",
            ));
        }
        ("selection_unchanged", _) => {
            return Err(AppError::new(
                "selection_unchanged",
                "The option was activated but the control still shows its earlier value.",
                Effect::Unknown,
            )
            .with_next_step("Observe the control before any other input."));
        }
        _ => return Err(unknown_outcome()),
    };
    Ok(AppReply {
        value: json!({
            "category": category,
            "result": {
                "status": status,
                "recoveryAttempted": answer.get("recoveryAttempted") == Some(&Value::Bool(true)),
            },
            "warnings": [],
            "evidence": [format!("observed:dropdown_{status}")],
        }),
        effect,
        image: None,
    })
}

fn unknown_outcome() -> AppError {
    AppError::new(
        "unknown_outcome",
        "The computer use helper did not say whether the option was chosen.",
        Effect::Unknown,
    )
    .with_next_step("Observe the control before any other input.")
}

/// A helper error it raises before it touches the control. Anything else may have come too late.
fn helper_refusal(error: &str) -> AppError {
    if error.contains("secure_input_active") {
        return secure_refusal();
    }
    if [
        "control_not_found",
        "bad_request",
        "app_not_approved",
        "app_excluded",
    ]
    .iter()
    .any(|code| error.contains(code))
    {
        return refused(
            "stale_reference",
            "The control is not where the last read showed it; nothing was chosen.",
            "Observe the window again and use the new reference.",
        );
    }
    unknown_outcome()
}

impl CuaAppEngine {
    pub(super) async fn select_option(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let (app, pid, window_id) = {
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
        if self.mcp_flags().read_only {
            return Err(refused(
                "read_only_mode",
                "This session only reads; nothing was sent.",
                "Start a session that may send input.",
            ));
        }
        self.refuse_window_yield(Some(window_id))?;
        self.approved(inner, ctx, &app).await?;
        self.activity_handle().touch_session(&ctx.thread);
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        let running = inner.driver.as_ref().and_then(CuaDriver::helper);
        let helper = running
            .filter(|h| h.features.iter().any(|f| f == FEATURE))
            .map(|h| h.bundle_id.clone())
            .ok_or_else(|| not_offered(cfg!(target_os = "macos"), running.is_some()))?;
        let strict_guards = self.strict_input_guards();
        if let Some(bound) = inner.bound.get_mut(&key) {
            bound.apply_input_guard_policy(Some(strict_guards));
        }
        let mut params = Self::option_params(inner, ctx, &key, args)?;
        let need = need_for(
            TOOL,
            &json!({"pid": pid, "window_id": window_id}),
            Some(&app),
        );
        let now = now_ms();
        self.gate(inner, ctx, &need, now).await?;
        self.refuse_window_yield(Some(window_id))?;
        self.refuse_silent_freeze(inner, ctx, &key, TOOL).await?;
        self.check_live_window_stack_locked(inner, &key, TOOL, &params, None)?;
        if self.is_secure_input_active() {
            return Err(secure_refusal());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.pause().is_paused() {
            return Err(Self::screen_paused_error());
        }
        let left = ctx
            .deadline
            .saturating_duration_since(tokio::time::Instant::now());
        if left < MIN_REMAINING {
            return Err(refused(
                "deadline",
                "Too little time is left in this cell to choose an option; nothing was sent.",
                "Call selectOption in a new cell.",
            ));
        }
        let wait = left.min(RPC_LIMIT);
        params["budgetMs"] = json!((wait - ANSWER_TIME).min(HELPER_BUDGET).as_millis() as u64);
        inner.leases.record_use(&ctx.thread, &need, now);
        if let Ok(pid32) = u32::try_from(pid) {
            self.promote_live_target(&ctx.thread, pid32, window_id);
        }
        inner
            .foreign
            .note_input(pid, foreign_input::InputSource::Thread(ctx.thread.clone()));
        for bound in inner.bound.values_mut().filter(|b| b.pid == pid) {
            bound.browser_surface.clear();
            bound.frames_outdated = true;
        }
        if let Some(bound) = inner.bound.get_mut(&key) {
            bound
                .points_stale
                .get_or_insert(crate::cua::desktop::target_points::PointsStale::Input);
            bound.needs_settle_before_capture = true;
            bound.input_driven_at = None;
        }
        let owner = ctx.thread.as_str().to_owned();
        let call = format!("{}:{}", ctx.cell_id, ctx.call_id);
        self.pause().agent_input_started(
            &owner,
            &call,
            now,
            &crate::cua::input_log::input_kinds(TOOL, &params),
        );
        self.window_yield.note_open(&call, Some(window_id));
        let span = CallSpan {
            pause: self.pause.clone(),
            owner,
            call,
            window_yield: self.window_yield.clone(),
        };
        let answer = crate::cua::helper::HelperServiceManager::global()
            .call_active_service_rpc(&helper, "selectDropdownOption", params, wait)
            .await;
        drop(span);
        if self.is_emergency_stopped() {
            return Err(AppError::new(
                "stopped_by_person",
                "A person stopped computer use.",
                Effect::Unknown,
            ));
        }
        match answer {
            Ok(answer) => option_reply(&answer),
            Err(error) => {
                Self::log_ax_watchdog(&helper).await;
                Err(helper_refusal(&error))
            }
        }
    }

    /// Logs the helper's counts of slow and stuck Accessibility requests after a failed choice.
    async fn log_ax_watchdog(helper: &str) {
        let stats = crate::cua::helper::HelperServiceManager::global()
            .call_active_service_rpc(helper, "axWatchdogStats", json!({}), Duration::from_secs(1))
            .await;
        if let Ok(stats) = stats {
            let count = |name: &str| stats.get(name).and_then(Value::as_u64);
            tracing::warn!(
                target: "goat2_host::cua",
                timed_out_calls = count("timedOutCalls"),
                in_flight_abandoned = count("inFlightAbandoned"),
                saturated_pid_count = count("saturatedPidCount"),
                "select_option failed in the helper"
            );
        }
    }

    /// The helper's parameters for the control the agent named, from the window's latest read.
    pub(super) fn option_params(
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        args: &Value,
    ) -> Result<Value, AppError> {
        let empty = Map::new();
        let args = args.as_object().unwrap_or(&empty);
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty() && t.encode_utf16().count() <= MAX_TITLE_UTF16);
        let matching = match args.get("match") {
            None => Some("exact"),
            Some(value) => value.as_str().filter(|m| matches!(*m, "exact" | "prefix")),
        };
        let (Some(title), Some(matching)) = (title, matching) else {
            return Err(refused(
                "invalid_argument",
                "selectOption needs an option title and match \"exact\" or \"prefix\"; nothing was sent.",
                "Pass the title the control lists.",
            ));
        };
        let observations = inner.observations.entry(ctx.thread.clone()).or_default();
        let bound = inner
            .bound
            .get(key)
            .ok_or_else(super::errors_redaction::not_bound)?;
        let resolve = |el: &Map<String, Value>, b: &BoundWindow| {
            let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            let element = crate::cua::desktop::observations::ElementRef {
                id: text("id"),
                target_id: text("targetId"),
                observation_id: text("observationId"),
                surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
            };
            if element.target_id != b.target_id || element.surface_generation != b.epoch {
                return None;
            }
            observations
                .index
                .resolve_element(&element)
                .map(str::to_owned)
        };
        inner.foreign.check(&ctx.thread, bound, TOOL, args)?;
        crate::cua::desktop::browser_surface::guard(bound, TOOL, args, &resolve)?;
        let stale = || {
            refused(
                "stale_reference",
                "The control is not in the window's latest read; nothing was sent.",
                "Observe the window and use the new reference.",
            )
        };
        let token = args
            .get("elementRef")
            .and_then(Value::as_object)
            .and_then(|el| resolve(el, bound))
            .ok_or_else(stale)?;
        let element = bound
            .elements_by_token
            .as_ref()
            .and_then(|m| m.get(&token))
            .ok_or_else(stale)?;
        if is_secure_role_or_subrole(&element.role, &element.subrole) {
            return Err(secure_refusal());
        }
        let role = ROLES
            .iter()
            .find(|role| role.eq_ignore_ascii_case(&element.role))
            .ok_or_else(|| {
                refused(
                    "invalid_target",
                    "That element is not a pop-up button, menu button or combo box; nothing was sent.",
                    "Name a control with one of those roles.",
                )
            })?;
        let sends = |method: &str, args: Value| {
            let args = args.as_object().cloned().unwrap_or_default();
            send_policy(method, &args, Some(&token), Some(element), false) != SendPolicy::Allow
        };
        if bound.strict_input_guards_enabled()
            && chat_app_name(&bound.app_id, bound.bundle_id.as_deref()).is_some()
            && (matching == "prefix"
                || sends("click", json!({}))
                || sends("invoke_menu", json!({"path": [title]})))
        {
            return Err(refused(
                "permission_denied",
                "This option could send a message in a chat app; nothing was chosen.",
                "Pass the exact title of an option that sends nothing. If the person asked you to send, click the send button with { send: true }.",
            ));
        }
        // The helper finds the control by its place, so a place from before another input is no proof.
        if bound.frames_outdated {
            return Err(stale());
        }
        let shown = bound
            .rows
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|row| row.driver_token == token)
            .and_then(|row| row.text.as_deref())
            .unwrap_or("");
        if [&element.identifier, &element.non_value_label]
            .iter()
            .all(|text| text.trim().is_empty())
            && shown.trim().is_empty()
        {
            return Err(refused(
                "invalid_target",
                "That control has no identifier, label or value to tell it from another; nothing was sent.",
                "Use app.setValue(target, title) or click it instead.",
            ));
        }
        let frame = bound
            .frames
            .as_ref()
            .and_then(|f| f.get(&token))
            .map(|placed| placed.frame)
            .ok_or_else(stale)?;
        let approved: Vec<String> = bound.bundle_id.iter().cloned().collect();
        Ok(json!({
            "pid": bound.pid,
            "windowId": bound.window_id,
            "apps": approved,
            "role": role,
            "title": title,
            "match": matching,
            "identifier": element.identifier,
            "label": element.non_value_label,
            "value": shown,
            "frame": {"x": frame.x, "y": frame.y, "w": frame.w, "h": frame.h},
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_answers_that_touched_nothing_say_nothing_was_sent() {
        let reply =
            |status: &str, acted: bool| option_reply(&json!({"status": status, "acted": acted}));
        assert_eq!(reply("selected", true).unwrap().effect, Effect::Started);
        assert_eq!(
            reply("already_selected", false).unwrap().effect,
            Effect::NotSent
        );
        assert_eq!(reply("unverifiable", true).unwrap().effect, Effect::Unknown);
        for code in [
            "prefix_collision_ambiguous",
            "option_not_found",
            "menu_did_not_open",
            "control_not_actionable",
        ] {
            let error = reply(code, false).unwrap_err();
            assert_eq!((error.code(), error.effect()), (code, Effect::NotSent));
            assert_eq!(reply(code, true).unwrap_err().effect(), Effect::Unknown);
        }
        assert_eq!(
            reply("selection_unchanged", true).unwrap_err().effect(),
            Effect::Unknown
        );
        assert_eq!(
            option_reply(&json!({})).unwrap_err().effect(),
            Effect::Unknown
        );
    }

    #[test]
    fn a_session_that_cannot_choose_options_says_which_part_is_missing() {
        for (on_macos, has_helper, reason) in [
            (false, false, "only on macOS"),
            (true, false, "without the computer use helper"),
            // The helper runs, so the agent must not hear that it is missing.
            (true, true, "does not offer selectOption in this session"),
        ] {
            let error = not_offered(on_macos, has_helper);
            assert_eq!(
                (error.code(), error.effect()),
                ("unsupported", Effect::NotSent)
            );
            assert!(format!("{error:?}").contains(reason), "{error:?}");
        }
    }

    #[test]
    fn a_helper_that_ran_out_of_time_may_have_chosen() {
        assert_eq!(
            helper_refusal("request timed out").effect(),
            Effect::Unknown
        );
        // As the helper client words it: method, code, message.
        assert_eq!(
            helper_refusal("selectDropdownOption failed: control_not_found: No match.").code(),
            "stale_reference"
        );
        assert_eq!(
            helper_refusal("control_not_found: gone").effect(),
            Effect::NotSent
        );
    }
}
