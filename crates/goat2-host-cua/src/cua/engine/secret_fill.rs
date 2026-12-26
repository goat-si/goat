//! Host-only native desktop app secret and login fill (`AppMethod::FillSecret`,
//! `AppMethod::FillLogin`) wired to `SecretRequests` (`use_app_secret` / `use_app_login`) and
//! `cua-driver`'s host-only `type_secret` RPC (`GC-3`).
//!
//! Security invariants:
//! - Secret plaintext never enters `AppError`, tracing logs, audit records, or cell replies.
//! - Zero `AXValue` readback after typing.
//! - Web areas inside browsers are refused fail-closed via `browser_surface::guard` before
//!   resolving any `SecretRef` (web sign-ins must use `screen.tab()`).
//! - Excluded apps (`manifest::is_excluded_application`) are refused before resolving any ref.
//! - `SecretRef` is refunded strictly when the driver confirms nothing was sent before the first
//!   keystroke (`dispatched == false` or unsupported/unknown tool on older drivers); any post-first
//!   keystroke failure, timeout, or connection loss spends the ref (`Partial` / `Uncertain`).

use super::*;
use crate::cua::desktop::shot_delivery::capture_point;
use goat2_contracts::SecretRequestFailureReason as SecretReason;
use goat2_host_screen::secrets::{LoginDelivery, SecretRef, SecretRequestError, UseError};

const PRE_TYPE_REFUSAL_CODES: &[&str] = &[
    "type_secret_host_only",
    "hard_denied_app",
    "computer_denylist_refused",
    "secure_input_active",
    "type_secret_refused",
    "stale_element_token",
    "window_gone",
    "window_not_key",
    "user_interacting",
    "background_unavailable",
    "app_excluded",
    "permission_denied",
    "session_ended",
    "unknown_tool",
    "method_not_found",
    "unsupported",
    "invalid_params",
];

#[derive(Debug, Clone)]
enum ResolvedSecretTarget {
    Focused,
    ElementToken(String),
    Point { x: f64, y: f64 },
}

enum StepOutcome {
    Confirmed,
    RefusedNotSent(AppError),
    Uncertain(AppError),
}

struct TypeSecretOptions<'a> {
    pid: u64,
    window_id: u64,
    host_authority: &'a str,
    session: &'a str,
    delivery_mode: Option<&'a str>,
    delay_ms: Option<u64>,
    type_budget_ms: Option<u64>,
}

fn extract_secret_ref(args: &Map<String, Value>) -> Result<SecretRef, Box<AppError>> {
    let raw = args
        .get("secretRef")
        .or_else(|| args.get("secret_ref"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Box::new(not_sent(
                "invalid_argument",
                "A valid secretRef is required.",
                "Ask the user for the credential with handoff.create, then pass its secretRef.",
            ))
        })?;
    let secret_ref = SecretRef::new(raw);
    if !secret_ref.is_well_formed() {
        return Err(Box::new(not_sent(
            "invalid_secret_ref",
            "That secretRef is not valid.",
            "Pass the exact secretRef returned by handoff.create.",
        )));
    }
    Ok(secret_ref)
}

fn secret_error_to_app_error(err: &SecretRequestError) -> AppError {
    match err.reason {
        SecretReason::InvalidRef => not_sent(
            "invalid_secret_ref",
            "That secretRef is not valid.",
            "Pass the exact secretRef returned by handoff.create.",
        ),
        SecretReason::RefUnavailable => not_sent(
            "secret_ref_unavailable",
            "That secretRef was already used or does not exist.",
            "Ask the user again with handoff.create.",
        ),
        SecretReason::RefExpired => not_sent(
            "secret_ref_expired",
            "That secretRef expired.",
            "Ask the user again with handoff.create.",
        ),
        SecretReason::OriginBound => not_sent(
            "secret_origin_bound",
            "That secretRef is bound to a website sign-in page and cannot fill a native app.",
            "Use screen.tab() fillSecret/fillLogin on that website, or request an app credential.",
        ),
        SecretReason::OriginMismatch => not_sent(
            "secret_origin_mismatch",
            "That secretRef is scoped to a different app, so nothing was filled.",
            "Use the secretRef on its matching app or request a new credential.",
        ),
        SecretReason::LoginRef => not_sent(
            "secret_requires_fill_login",
            "This login secretRef requires fillLogin rather than fillSecret.",
            "Call fillLogin with this secretRef.",
        ),
        SecretReason::CardRef => not_sent(
            "secret_card_unsupported",
            "Card credentials cannot be filled into native desktop apps.",
            "Ask the user to enter payment details directly.",
        ),
        _ => not_sent(
            "secret_unavailable",
            "Could not read the secretRef on this host.",
            "Ask the user again with handoff.create.",
        ),
    }
}

fn resolve_element_token(
    el: &Map<String, Value>,
    bound: &BoundWindow,
    obs: Option<&ScreenObservations>,
) -> Option<String> {
    let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let element = crate::cua::desktop::observations::ElementRef {
        id: text("id"),
        target_id: text("targetId"),
        observation_id: text("observationId"),
        surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
    };
    if element.target_id != bound.target_id || element.surface_generation != bound.epoch {
        return None;
    }
    obs?.index.resolve_element(&element).map(str::to_owned)
}

/// The picture a point was read from, when the caller names it.
fn region_of(args: &Map<String, Value>) -> Option<&str> {
    args.get("regionId").and_then(Value::as_str)
}

fn boxed_app(error: Box<crate::cua::screen_error::ScreenRunError>) -> Box<AppError> {
    Box::new(app_error(&error))
}

fn resolve_target_spec(
    bound: &BoundWindow,
    obs: Option<&ScreenObservations>,
    target_val: Option<&Value>,
    fallback_args: &Map<String, Value>,
) -> Result<ResolvedSecretTarget, Box<AppError>> {
    let mut guard_map = Map::new();
    let mut resolved = ResolvedSecretTarget::Focused;

    let raw_target = target_val.or_else(|| fallback_args.get("elementRef"));
    if let Some(val) = raw_target {
        let Some(obj) = val.as_object() else {
            return Err(Box::new(not_sent(
                "invalid_argument",
                "Secret fill target must be an elementRef or { x, y } point object.",
                "Observe the window and pass a valid elementRef or coordinates.",
            )));
        };
        let element_obj = obj
            .get("elementRef")
            .and_then(Value::as_object)
            .or_else(|| {
                (obj.contains_key("observationId") && obj.contains_key("id")).then_some(obj)
            });
        let has_coords = obj.contains_key("x") || obj.contains_key("y");
        if element_obj.is_some() && has_coords {
            return Err(Box::new(not_sent(
                "invalid_argument",
                "Pass either an elementRef or point coordinates for a secret fill target, not both.",
                "Choose a single target representation.",
            )));
        }
        if let Some(el) = element_obj {
            guard_map.insert("elementRef".into(), Value::Object(el.clone()));
            let token = resolve_element_token(el, bound, obs).ok_or_else(|| {
                Box::new(not_sent(
                    "stale_reference",
                    "That element target is no longer valid for this window.",
                    "Observe the window again before filling the secret.",
                ))
            })?;
            resolved = ResolvedSecretTarget::ElementToken(token);
        } else if has_coords {
            let x = obj.get("x").and_then(Value::as_f64);
            let y = obj.get("y").and_then(Value::as_f64);
            match (x, y) {
                (Some(x), Some(y)) if x.is_finite() && y.is_finite() => {
                    let (x, y) = capture_point(bound, region_of(obj), (x, y)).map_err(boxed_app)?;
                    guard_map.insert("x".into(), json!(x));
                    guard_map.insert("y".into(), json!(y));
                    resolved = ResolvedSecretTarget::Point { x, y };
                }
                _ => {
                    return Err(Box::new(not_sent(
                        "invalid_argument",
                        "Target coordinates x and y must be finite numbers.",
                        "Pass valid finite coordinates or an elementRef.",
                    )));
                }
            }
        } else {
            return Err(Box::new(not_sent(
                "invalid_argument",
                "Secret fill target must specify elementRef or finite { x, y } coordinates.",
                "Observe the window and pass a valid target.",
            )));
        }
    } else if fallback_args.contains_key("x") || fallback_args.contains_key("y") {
        let x = fallback_args.get("x").and_then(Value::as_f64);
        let y = fallback_args.get("y").and_then(Value::as_f64);
        match (x, y) {
            (Some(x), Some(y)) if x.is_finite() && y.is_finite() => {
                let (x, y) =
                    capture_point(bound, region_of(fallback_args), (x, y)).map_err(boxed_app)?;
                guard_map.insert("x".into(), json!(x));
                guard_map.insert("y".into(), json!(y));
                resolved = ResolvedSecretTarget::Point { x, y };
            }
            _ => {
                return Err(Box::new(not_sent(
                    "invalid_argument",
                    "Target coordinates x and y must be finite numbers.",
                    "Pass valid finite coordinates or an elementRef.",
                )));
            }
        }
    }

    // Fail closed on browser web areas / address bars so web credentials stay on screen.tab().
    let resolve_cb = |el: &Map<String, Value>, b: &BoundWindow| resolve_element_token(el, b, obs);
    crate::cua::desktop::browser_surface::guard(bound, "type_secret", &guard_map, &resolve_cb)
        .map_err(Box::new)?;

    Ok(resolved)
}

fn optional_u64(args: &Map<String, Value>, snake: &str, camel: &str) -> Option<u64> {
    args.get(snake)
        .or_else(|| args.get(camel))
        .and_then(Value::as_u64)
}

fn optional_delivery_mode(args: &Map<String, Value>) -> Option<String> {
    args.get("delivery_mode")
        .or_else(|| args.get("deliveryMode"))
        .or_else(|| args.get("delivery"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "background" | "foreground"))
}

fn build_type_secret_params(
    opts: &TypeSecretOptions<'_>,
    target: &ResolvedSecretTarget,
    text: &str,
) -> Value {
    let mut map = Map::new();
    map.insert("pid".into(), json!(opts.pid));
    map.insert("window_id".into(), json!(opts.window_id));
    match target {
        ResolvedSecretTarget::Focused => {}
        ResolvedSecretTarget::ElementToken(token) => {
            map.insert("element_token".into(), json!(token));
        }
        ResolvedSecretTarget::Point { x, y } => {
            map.insert("x".into(), json!(x));
            map.insert("y".into(), json!(y));
        }
    }
    map.insert("text".into(), json!(text));
    map.insert("host_authority".into(), json!(opts.host_authority));
    map.insert("session".into(), json!(opts.session));
    if let Some(mode) = opts.delivery_mode {
        map.insert("delivery_mode".into(), json!(mode));
    }
    if let Some(ms) = opts.delay_ms {
        map.insert("delay_ms".into(), json!(ms));
    }
    if let Some(ms) = opts.type_budget_ms {
        map.insert("type_budget_ms".into(), json!(ms));
    }
    Value::Object(map)
}

fn classify_type_secret_reply(envelope: &Value) -> StepOutcome {
    if is_driver_connection_lost(envelope) {
        return StepOutcome::Uncertain(AppError::new(
            "unknown_outcome",
            "The computer use driver disconnected during secret fill; check the app before retrying.",
            Effect::Unknown,
        ));
    }
    if let Some(rpc_err) = envelope.get("error") {
        let code_num = rpc_err.get("code").and_then(Value::as_i64);
        // Only JSON-RPC 2.0 standard MethodNotFound (-32601) is protocol proof that the tool does
        // not exist and was never dispatched; never refund based on free-form error text.
        if code_num == Some(-32601) {
            return StepOutcome::RefusedNotSent(not_sent(
                "type_secret_unsupported",
                "The pinned computer use driver does not support host-only type_secret yet.",
                "Update the computer use driver to a release that supports type_secret, or ask the user to type the secret.",
            ));
        }
        return StepOutcome::Uncertain(AppError::new(
            "type_secret_failed",
            "Secret fill failed with an unknown driver error; check the app before retrying.",
            Effect::Unknown,
        ));
    }

    let status_str = envelope.get("status").and_then(Value::as_str);
    let result = envelope.get("result");
    let structured = result.and_then(|r| r.get("structuredContent"));
    let is_error = result.and_then(|r| r.get("isError")) == Some(&Value::Bool(true));
    let dispatched = structured
        .and_then(|s| s.get("dispatched"))
        .and_then(Value::as_bool);
    let effect_str = structured
        .and_then(|s| s.get("effect"))
        .and_then(Value::as_str);
    let raw_code = structured
        .and_then(|s| {
            s.get("refusal")
                .and_then(|r| r.get("code"))
                .or_else(|| s.get("code"))
                .or_else(|| s.get("error_code"))
                .or_else(|| s.get("refused"))
                .or_else(|| s.get("detail"))
        })
        .and_then(Value::as_str);

    // Refund strictly on trusted structured pre-dispatch proof (never on free-form error text):
    // 1. Driver explicitly reported `dispatched: false`.
    // 2. Host refused before any wire send (`status == "not_started"` and `dispatched != true`).
    // 3. Driver explicitly reported structured `effect == "refused"` with a known pre-type refusal
    //    code and `dispatched != true`.
    let refused_before_typing = dispatched == Some(false)
        || (status_str == Some("not_started") && dispatched != Some(true))
        || (dispatched != Some(true)
            && effect_str == Some("refused")
            && raw_code.is_some_and(|c| PRE_TYPE_REFUSAL_CODES.contains(&c)));

    if refused_before_typing {
        let app_err = match raw_code {
            Some("type_secret_host_only") => not_sent(
                "type_secret_host_only",
                "The computer use driver refused type_secret host authority verification.",
                "Restart the computer use driver and try again.",
            ),
            Some("hard_denied_app" | "app_excluded" | "computer_denylist_refused") => not_sent(
                "app_excluded",
                "This application is excluded from secret fill by privacy policy.",
                "Ask the user to enter credentials in excluded apps directly.",
            ),
            Some("secure_input_active") => secure_refusal(),
            Some("stale_element_token") => not_sent(
                "stale_reference",
                "That target field is no longer valid; nothing was typed.",
                "Observe the window again and retry.",
            ),
            Some("window_gone") => not_sent(
                "window_gone",
                "The target window is no longer open; nothing was typed.",
                "Re-bind the window and try again.",
            ),
            Some("window_not_key") => not_sent(
                "window_not_key",
                "The target window was not active; nothing was typed.",
                "Bring the window to the front and retry.",
            ),
            Some("user_interacting") => not_sent(
                "user_interacting",
                "The user is currently typing or moving the pointer; nothing was typed.",
                "Wait until the user finishes, then retry.",
            ),
            Some("background_unavailable") => not_sent(
                "background_unavailable",
                "Background secret typing is unavailable for this window; nothing was typed.",
                "Request foreground approval or ask the user to enter the secret.",
            ),
            Some("unknown_tool" | "method_not_found" | "unsupported") => not_sent(
                "type_secret_unsupported",
                "The pinned computer use driver does not support host-only type_secret yet.",
                "Update the computer use driver to a release that supports type_secret.",
            ),
            Some(other) => {
                let safe = crate::screen::app_port::SafeRefusalCode::parse_or_unknown(other);
                not_sent(
                    "type_secret_refused",
                    "The computer use driver refused secret fill before typing.",
                    "Observe the window and retry, or ask the user to enter the secret.",
                )
                .with_raw_code(safe)
            }
            None => not_sent(
                "type_secret_unsupported",
                "The computer use driver refused secret fill before typing.",
                "Update the computer use driver or ask the user to enter the secret.",
            ),
        };
        return StepOutcome::RefusedNotSent(app_err);
    }

    if is_error
        || effect_str == Some("unknown")
        || effect_str == Some("partial")
        || (dispatched == Some(true) && raw_code.is_some())
    {
        return StepOutcome::Uncertain(AppError::new(
            "unknown_outcome",
            "Secret fill may have partially typed before failing; the secretRef was spent.",
            Effect::Unknown,
        ));
    }

    StepOutcome::Confirmed
}

impl CuaAppEngine {
    pub(super) async fn prepare_secret_fill_context(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args_map: &Map<String, Value>,
    ) -> Result<(u64, u64, String, Option<String>), AppError> {
        let (app, bundle_id, pid, window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound.app_id.clone(),
                bound.bundle_id.clone(),
                bound.pid,
                bound.window_id,
            )
        };
        if bundle_id
            .as_deref()
            .is_some_and(crate::cua::manifest::is_excluded_application)
            || crate::cua::manifest::is_excluded_application(&app)
        {
            return Err(not_sent(
                "app_excluded",
                "This application is excluded from secret fill by privacy policy.",
                "Ask the user to enter credentials in excluded apps directly.",
            ));
        }
        self.refuse_window_yield(Some(window_id))?;
        let bound = Self::bound_key(ctx)
            .and_then(|key| inner.bound.get(&key))
            .ok_or_else(super::errors_redaction::not_bound)?;
        inner
            .foreign
            .check(&ctx.thread, bound, "type_secret", args_map)?;
        let app_key_str = bundle_id.clone().unwrap_or_else(|| app.clone());
        self.approved(inner, ctx, &app_key_str).await?;
        if let Some(key) = Self::bound_key(ctx) {
            self.refuse_silent_freeze(inner, ctx, &key, "type_secret")
                .await?;
        }
        let delivery_mode = optional_delivery_mode(args_map);
        if delivery_mode.as_deref() == Some("foreground") || inner.raised_unattended.contains(&pid)
        {
            let run_key = (ctx.thread.clone(), ctx.run_id.clone());
            let ended = inner.foreground_ended.contains(&run_key);
            self.secret_foreground_approved(ctx, &app_key_str, ended)
                .await?;
        }
        inner
            .foreign
            .note_input(pid, foreign_input::InputSource::Thread(ctx.thread.clone()));
        for bound in inner.bound.values_mut().filter(|b| b.pid == pid) {
            bound.frames_outdated = true;
        }
        self.activity_handle().touch_session(&ctx.thread);
        if window_id > 0
            && let Ok(pid32) = u32::try_from(pid)
        {
            self.promote_live_target(&ctx.thread, pid32, window_id);
        }
        Ok((pid, window_id, app_key_str, delivery_mode))
    }

    /// A saved secret typed in the foreground, or into a window raised without a person, needs a
    /// person's full-access run or the person's approval in this run.
    async fn secret_foreground_approved(
        &self,
        ctx: &AppCallCtx,
        app: &str,
        ended: bool,
    ) -> Result<(), AppError> {
        let (thread, run) = (&ctx.thread, &ctx.run_id);
        let approved = self.desk.foreground_allowed(thread, run).await;
        if approved && !ended {
            return Ok(());
        }
        let denied = self.desk.foreground_denied(thread, run).await;
        if !denied && self.desk.full_access_run(thread, run).await {
            return Ok(());
        }
        if approved || (ended && !denied) {
            return Err(not_sent(
                "foreground_not_approved",
                "This run gave up foreground control with endForeground.",
                "It does not come back in this run. Ask the person to enter the secret.",
            ));
        }
        // `computer_use.request` grants a full-access run the foreground without a card, so the card
        // for the secret is opened here.
        if !denied && self.desk.full_access_foreground_run(thread, run).await {
            let why = format!("Type a saved secret into {app} in the foreground");
            let asked = self.desk.ask_foreground(thread, run, &why).await;
            return Err(not_sent(
                "foreground_not_approved",
                "Typing a saved secret in the foreground needs the person's approval in this run.",
                if asked.is_ok() {
                    "GOAT opened the approval card. Retry once the person approved it."
                } else {
                    "No approval card could be opened. Ask the person to enter the secret."
                },
            ));
        }
        Err(not_sent(
            "foreground_not_approved",
            "Foreground control is not approved for this run.",
            "Request foreground approval with computer_use.request({ foreground: true }) first.",
        ))
    }

    pub(super) async fn fill_secret(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        let secret_ref = extract_secret_ref(args_map).map_err(|e| *e)?;
        let Some(secrets) = ctx.secret_requests.clone() else {
            return Err(not_sent(
                "secret_vault_unavailable",
                "Secret-vault autofill is unavailable in this session.",
                "Ask the user to enter the secret directly.",
            ));
        };
        let (pid, window_id, app_id, delivery_mode) = self
            .prepare_secret_fill_context(inner, ctx, args_map)
            .await?;
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let resolved_target = {
            let bound = inner
                .bound
                .get(&key)
                .ok_or_else(super::errors_redaction::not_bound)?;
            let obs = inner.observations.get(&ctx.thread);
            resolve_target_spec(bound, obs, args_map.get("target"), args_map).map_err(|e| *e)?
        };
        let delay_ms = optional_u64(args_map, "delay_ms", "delayMs");
        let type_budget_ms = optional_u64(args_map, "type_budget_ms", "typeBudgetMs");
        self.driver_for_thread(inner, Some(&app_id), Some(&ctx.thread), ctx.deadline)
            .await?;
        let Some(host_key) = inner.secret_fill_host_key.clone() else {
            return Err(not_sent(
                "type_secret_host_only",
                "Host secret fill authority key is not initialized for the active driver.",
                "Restart the computer use driver and retry.",
            ));
        };
        let session = host_cursor_session_for_generation(inner.generation);
        let rpc_deadline =
            (tokio::time::Instant::now() + DEFAULT_PER_INPUT_RPC_TIMEOUT).min(ctx.deadline);
        let captured_envelope: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);
        let step_error: std::sync::Mutex<Option<AppError>> = std::sync::Mutex::new(None);

        let driver = inner
            .driver
            .as_ref()
            .ok_or_else(Self::driver_unavailable_error)?;
        let use_result = secrets
            .use_app_secret(&secret_ref, &ctx.thread, Some(&app_id), |secret_value| {
                let opts = TypeSecretOptions {
                    pid,
                    window_id,
                    host_authority: host_key.as_str(),
                    session: &session,
                    delivery_mode: delivery_mode.as_deref(),
                    delay_ms,
                    type_budget_ms,
                };
                let params =
                    build_type_secret_params(&opts, &resolved_target, secret_value.expose());
                drop(secret_value);
                let captured = &captured_envelope;
                let step_err = &step_error;
                async move {
                    let reply = driver.call_host_type_secret(params, rpc_deadline).await;
                    let outcome = classify_type_secret_reply(&reply.envelope);
                    *captured.lock().unwrap_or_else(|e| e.into_inner()) = Some(reply.envelope);
                    match outcome {
                        StepOutcome::Confirmed => Ok::<_, ()>(LoginDelivery::Complete),
                        StepOutcome::RefusedNotSent(err) => {
                            *step_err.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
                            Ok(LoginDelivery::None)
                        }
                        StepOutcome::Uncertain(err) => {
                            *step_err.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
                            Ok(LoginDelivery::Uncertain)
                        }
                    }
                }
            })
            .await;

        let mut person_stopped = false;
        if let Some(envelope) = captured_envelope.into_inner().unwrap_or(None) {
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &envelope);
            Self::record_driver_call_outcome(inner, &envelope);
            if is_driver_connection_lost(&envelope)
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
        let delivery = match use_result {
            Ok(d) => d,
            Err(UseError::Secret(err)) => return Err(secret_error_to_app_error(&err)),
            Err(UseError::Fill(())) => {
                return Err(AppError::new(
                    "unknown_outcome",
                    "Secret fill failed unexpectedly; check the app before retrying.",
                    Effect::Unknown,
                ));
            }
        };
        if let Some(err) = step_error.into_inner().unwrap_or(None) {
            return Err(err);
        }
        debug_assert_eq!(delivery, LoginDelivery::Complete);
        Ok(AppReply {
            value: json!({
                "filled": true,
                "secretRef": "[REDACTED:secret]",
                "delivery": "complete",
            }),
            effect: Effect::Started,
            image: None,
        })
    }

    pub(super) async fn fill_login(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        let secret_ref = extract_secret_ref(args_map).map_err(|e| *e)?;
        let Some(secrets) = ctx.secret_requests.clone() else {
            return Err(not_sent(
                "secret_vault_unavailable",
                "Secret-vault autofill is unavailable in this session.",
                "Ask the user to enter the login directly.",
            ));
        };
        let (pid, window_id, app_id, delivery_mode) = self
            .prepare_secret_fill_context(inner, ctx, args_map)
            .await?;
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let (username_target, password_target) = {
            let bound = inner
                .bound
                .get(&key)
                .ok_or_else(super::errors_redaction::not_bound)?;
            let obs = inner.observations.get(&ctx.thread);
            let u = resolve_target_spec(
                bound,
                obs,
                args_map
                    .get("usernameTarget")
                    .or_else(|| args_map.get("username_target")),
                &empty,
            )
            .map_err(|e| *e)?;
            let p_val = args_map
                .get("passwordTarget")
                .or_else(|| args_map.get("password_target"));
            let p = if p_val.is_some() {
                Some(resolve_target_spec(bound, obs, p_val, &empty).map_err(|e| *e)?)
            } else {
                None
            };
            (u, p)
        };
        let advance_with_tab = args_map
            .get("advanceWithTab")
            .or_else(|| args_map.get("advance_with_tab"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let delay_ms = optional_u64(args_map, "delay_ms", "delayMs");
        let type_budget_ms = optional_u64(args_map, "type_budget_ms", "typeBudgetMs");
        self.driver_for_thread(inner, Some(&app_id), Some(&ctx.thread), ctx.deadline)
            .await?;
        let Some(host_key) = inner.secret_fill_host_key.clone() else {
            return Err(not_sent(
                "type_secret_host_only",
                "Host secret fill authority key is not initialized for the active driver.",
                "Restart the computer use driver and retry.",
            ));
        };
        let session = host_cursor_session_for_generation(inner.generation);
        let captured_envelopes: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
        let step_error: std::sync::Mutex<Option<AppError>> = std::sync::Mutex::new(None);
        let driver = inner
            .driver
            .as_ref()
            .ok_or_else(Self::driver_unavailable_error)?;
        let deadline = ctx.deadline;

        let use_result = secrets
            .use_app_login(&secret_ref, &ctx.thread, Some(&app_id), |login_secret| {
                let opts = TypeSecretOptions {
                    pid,
                    window_id,
                    host_authority: host_key.as_str(),
                    session: &session,
                    delivery_mode: delivery_mode.as_deref(),
                    delay_ms,
                    type_budget_ms,
                };
                let user_params =
                    build_type_secret_params(&opts, &username_target, login_secret.username.as_str());
                let pass_target_resolved = password_target
                    .clone()
                    .unwrap_or(ResolvedSecretTarget::Focused);
                let pass_params = build_type_secret_params(
                    &opts,
                    &pass_target_resolved,
                    login_secret.password.as_str(),
                );
                let needs_tab = password_target.is_none() && advance_with_tab;
                drop(login_secret);
                let captured = &captured_envelopes;
                let step_err = &step_error;
                let session_ref = session.clone();
                let delivery_ref = delivery_mode.clone();
                async move {
                    let step1_deadline =
                        (tokio::time::Instant::now() + DEFAULT_PER_INPUT_RPC_TIMEOUT).min(deadline);
                    let reply1 = driver
                        .call_host_type_secret(user_params, step1_deadline)
                        .await;
                    let outcome1 = classify_type_secret_reply(&reply1.envelope);
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(reply1.envelope);
                    match outcome1 {
                        StepOutcome::Confirmed => {}
                        StepOutcome::RefusedNotSent(err) => {
                            *step_err.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
                            return Ok::<_, ()>(LoginDelivery::None);
                        }
                        StepOutcome::Uncertain(err) => {
                            *step_err.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
                            return Ok(LoginDelivery::Uncertain);
                        }
                    }

                    if needs_tab {
                        let mut tab_args = json!({
                            "pid": pid,
                            "window_id": window_id,
                            "key": "Tab",
                            "session": session_ref,
                        });
                        if let (Some(map), Some(mode)) =
                            (tab_args.as_object_mut(), delivery_ref.as_deref())
                        {
                            map.insert("delivery_mode".into(), json!(mode));
                        }
                        let tab_deadline =
                            (tokio::time::Instant::now() + DEFAULT_PER_INPUT_RPC_TIMEOUT)
                                .min(deadline);
                        let tab_reply = driver
                            .call_envelope("press_key", tab_args, tab_deadline)
                            .await;
                        let tab_failed = is_driver_connection_lost(&tab_reply.envelope)
                            || tab_reply.envelope.get("error").is_some()
                            || tab_reply
                                .envelope
                                .get("result")
                                .and_then(|r| r.get("isError"))
                                == Some(&Value::Bool(true));
                        captured
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(tab_reply.envelope);
                        if tab_failed {
                            *step_err.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(AppError::new(
                                    "login_fill_partial",
                                    "Username was typed, but advancing focus to the password field failed; the login secretRef was spent.",
                                    Effect::Started,
                                ));
                            return Ok(LoginDelivery::Partial);
                        }
                    }

                    let step2_deadline =
                        (tokio::time::Instant::now() + DEFAULT_PER_INPUT_RPC_TIMEOUT).min(deadline);
                    let reply2 = driver
                        .call_host_type_secret(pass_params, step2_deadline)
                        .await;
                    let outcome2 = classify_type_secret_reply(&reply2.envelope);
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(reply2.envelope);
                    match outcome2 {
                        StepOutcome::Confirmed => Ok(LoginDelivery::Complete),
                        StepOutcome::RefusedNotSent(_) | StepOutcome::Uncertain(_) => {
                            *step_err.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(AppError::new(
                                    "login_fill_partial",
                                    "Username was typed, but password fill did not complete; the login secretRef was spent.",
                                    Effect::Started,
                                ));
                            Ok(LoginDelivery::Partial)
                        }
                    }
                }
            })
            .await;

        let mut person_stopped = false;
        let mut saw_drop = false;
        for envelope in captured_envelopes.into_inner().unwrap_or_default() {
            if self.dispatch_embedded_daemon_signals(inner, &envelope) {
                person_stopped = true;
            }
            Self::record_driver_call_outcome(inner, &envelope);
            if is_driver_connection_lost(&envelope) {
                saw_drop = true;
            }
        }
        if saw_drop
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        }
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        let delivery = match use_result {
            Ok(d) => d,
            Err(UseError::Secret(err)) => return Err(secret_error_to_app_error(&err)),
            Err(UseError::Fill(())) => {
                return Err(AppError::new(
                    "unknown_outcome",
                    "Login fill failed unexpectedly; check the app before retrying.",
                    Effect::Unknown,
                ));
            }
        };
        if let Some(err) = step_error.into_inner().unwrap_or(None) {
            return Err(err);
        }
        debug_assert_eq!(delivery, LoginDelivery::Complete);
        Ok(AppReply {
            value: json!({
                "filled": true,
                "usernameFilled": true,
                "passwordFilled": true,
                "secretRef": "[REDACTED:login]",
                "delivery": "complete",
            }),
            effect: Effect::Started,
            image: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_type_secret_reply_handles_computer_denylist_refused_and_hard_denied_app() {
        // Exact #418 envelope: dispatched: false, no `effect` field.
        let denylist_418 = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "code": "computer_denylist_refused",
                    "operation": "type_secret",
                    "matched_rule": "1password",
                    "effect_started": false,
                    "dispatched": false
                }
            }
        });
        match classify_type_secret_reply(&denylist_418) {
            StepOutcome::RefusedNotSent(err) => {
                assert_eq!(err.code(), "app_excluded");
                assert!(err.nothing_sent());
            }
            _ => panic!("expected RefusedNotSent(app_excluded) for #418 denylist envelope"),
        }

        // Pre-type refusal via effect: "refused" without explicit dispatched field.
        for code in ["computer_denylist_refused", "hard_denied_app"] {
            let envelope = json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "code": code,
                        "effect": "refused"
                    }
                }
            });
            match classify_type_secret_reply(&envelope) {
                StepOutcome::RefusedNotSent(err) => {
                    assert_eq!(err.code(), "app_excluded", "{code}");
                    assert!(err.nothing_sent(), "{code}");
                }
                _ => panic!("expected RefusedNotSent(app_excluded) for {code}"),
            }
        }

        // If dispatched: true is reported, fail closed (spend ref, never refund).
        let already_dispatched = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "code": "computer_denylist_refused",
                    "dispatched": true
                }
            }
        });
        assert!(matches!(
            classify_type_secret_reply(&already_dispatched),
            StepOutcome::Uncertain(_)
        ));
    }
}
