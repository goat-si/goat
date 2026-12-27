//! Secret fills on a tab (login, card, one-time code): vault errors, delivery receipts and the fill call.

use super::*;

#[path = "secret_fill_frame.rs"]
mod frame;
use frame::{FieldFrame, address_refusal, field_frame, frame_origin_mismatch};

pub(super) fn map_secret_error(err: &crate::secrets::SecretRequestError) -> Value {
    use goat2_contracts::SecretRequestFailureReason as R;
    let (code, next_step) = match err.reason {
        R::RefUnavailable | R::RefExpired => (
            "credential_unavailable",
            "Ask the person for the credential again with goat_handoff_create.",
        ),
        R::OriginMismatch => (
            "origin_mismatch",
            "Navigate to the matching origin before filling this credential.",
        ),
        R::InvalidRef
        | R::LoginRef
        | R::CardRef
        | R::OriginRequired
        | R::OriginBound
        | R::NotAFileRequest
        | R::InvalidCard
        | R::InvalidAuthenticatorSetupKey
        | R::AnswerMismatch
        | R::TooShortForSignIn => (
            "invalid_argument",
            "Check the secretRef and fill method before retrying.",
        ),
        _ => (
            "credential_unavailable",
            "Ask the person for the credential with goat_handoff_create.",
        ),
    };
    refused(code, &err.to_string(), next_step)
}

/// Refusals that always come before the page is touched: the host never sent the request, or the
/// desktop refused it before setting any field (its live checks, the origin and taint fences, the
/// deadline, the parameters, and the in-page frame-origin check that runs before the setter). Only
/// these put a one-use ref back. Any other refusal (`field_mismatch`, `devtools_open`, `tab_closed`,
/// `unavailable`, `disconnected`, an unknown code) can follow a field that already holds the value,
/// so the ref is spent.
const REFUSED_BEFORE_TYPING: &[&str] = &[
    "not_sent",
    "browser_unavailable",
    "browser_not_installed",
    "helper_unavailable",
    "user_in_control",
    "not_in_control",
    "not_owner",
    "lease_lost",
    "stale_generation",
    "origin_mismatch",
    "expired",
    "redaction_refused",
    "redaction_history_lost",
    "params_not_allowed",
    "method_not_allowed",
    "request_id_required",
    "unsupported_op",
    "version_unsupported",
    "not_authorized",
];

/// The delivery a refused fill counts as: [crate::secrets::LoginDelivery::None] (the ref goes back)
/// only for a refusal in [REFUSED_BEFORE_TYPING], otherwise uncertain (the ref is spent).
pub(super) fn delivery_after_refusal(body: &Value) -> crate::secrets::LoginDelivery {
    let code = body
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str);
    if code.is_some_and(|code| REFUSED_BEFORE_TYPING.contains(&code)) {
        crate::secrets::LoginDelivery::None
    } else {
        crate::secrets::LoginDelivery::Uncertain
    }
}

/// A login or card fill the desktop answered with `delivery: "none"` is still settled as uncertain,
/// so the ref is spent: the desktop gives that same answer when a page listener threw after a field
/// was set, and the page may hold the value. The receipt keeps what the desktop reported.
pub(super) fn spent_unless_sent_nothing(
    delivery: crate::secrets::LoginDelivery,
) -> crate::secrets::LoginDelivery {
    match delivery {
        crate::secrets::LoginDelivery::None => crate::secrets::LoginDelivery::Uncertain,
        other => other,
    }
}

pub(super) fn parse_delivery(value: &Value) -> crate::secrets::LoginDelivery {
    match value.get("delivery").and_then(Value::as_str) {
        Some("none") => crate::secrets::LoginDelivery::None,
        Some("partial") => crate::secrets::LoginDelivery::Partial,
        Some("complete") => crate::secrets::LoginDelivery::Complete,
        Some("uncertain") => crate::secrets::LoginDelivery::Uncertain,
        _ if value.get("filled") == Some(&Value::Bool(false)) => {
            crate::secrets::LoginDelivery::None
        }
        _ => crate::secrets::LoginDelivery::Complete,
    }
}

pub(super) fn delivery_receipt(delivery: crate::secrets::LoginDelivery) -> Value {
    if delivery == crate::secrets::LoginDelivery::UsernameOnly {
        return json!({
            "filled": true,
            "delivery": "partial",
            "filledFields": ["username"],
            "passwordRemaining": true,
            "nextStep": "Only the username was typed. Go on to the password step, wait until its password field shows, then call tab.fillLogin once more with the same secretRef within 10 minutes.",
        });
    }
    let delivery_str = match delivery {
        crate::secrets::LoginDelivery::None => "none",
        crate::secrets::LoginDelivery::Partial | crate::secrets::LoginDelivery::UsernameOnly => {
            "partial"
        }
        crate::secrets::LoginDelivery::Complete => "complete",
        crate::secrets::LoginDelivery::Uncertain => "uncertain",
    };
    json!({
        "filled": delivery != crate::secrets::LoginDelivery::None,
        "delivery": delivery_str,
    })
}

/// What a login fill of a username and a password achieved. Only an answer that lists the username
/// and nothing else proves the password was not typed; any other partial answer spends the ref.
fn parse_login_delivery(value: &Value) -> crate::secrets::LoginDelivery {
    let fields = value.get("filledFields").and_then(Value::as_array);
    let username_only =
        fields.is_some_and(|fields| matches!(fields.as_slice(), [only] if only == "username"));
    match parse_delivery(value) {
        crate::secrets::LoginDelivery::Partial if username_only => {
            crate::secrets::LoginDelivery::UsernameOnly
        }
        other => other,
    }
}

/// The page's password field, for the second step of a login when the cell names no field.
const PASSWORD_FIELD: &str = "input[type=\"password\"]";

pub(super) fn classify_browser_action_outcome(
    method: TabMethod,
    value: &mut Value,
) -> (Option<&'static str>, Vec<String>) {
    let Some(verification) = value
        .as_object_mut()
        .and_then(|obj| obj.remove("_verification"))
    else {
        return (None, Vec::new());
    };
    if !method.effecting() {
        return (None, Vec::new());
    }
    let verdict = verification.get("verdict").and_then(Value::as_str);
    let Some(raw_evidence) = verification.get("evidence").and_then(Value::as_array) else {
        return (None, Vec::new());
    };
    // confirmed: the desktop saw the change. suspected_noop: the input went out, yet the state it set (a checked
    // click's checkbox) was read back unchanged, or a drag found nothing to drag from or drop on. Either
    // needs observed evidence; anything else stays unverifiable.
    let category = match verdict {
        Some("confirmed") => "confirmed",
        Some("suspected_noop") if matches!(method, TabMethod::Click | TabMethod::Drag) => {
            "suspected_noop"
        }
        _ => return (None, Vec::new()),
    };
    if raw_evidence.is_empty() {
        return (None, Vec::new());
    }
    let mut evidence = Vec::with_capacity(raw_evidence.len());
    for item in raw_evidence {
        let Some(s) = item.as_str() else {
            return (None, Vec::new());
        };
        if !s.starts_with("observed:") {
            return (None, Vec::new());
        }
        evidence.push(s.to_owned());
    }
    (Some(category), evidence)
}

// discipline-allow: suppression-reason moved unchanged from screen/tabs.rs (PART_HOT W3 slice 6); the arguments are the call inputs.
#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_secret_fill(
    port: &dyn TabPort,
    ctx: &TabCallCtx<'_>,
    thread: &goat2_contracts::ThreadId,
    method: TabMethod,
    args: &Value,
    tab_ref: ScreenTabRef,
    frames: Option<Value>,
) -> (Value, bool) {
    let Some(secret_ref_raw) = args
        .get("secretRef")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return (
            invalid_arg(
                "secretRef must be a non-empty string; nothing was sent.",
                "Pass the secretRef returned by a secret request.",
            ),
            false,
        );
    };
    let Ok(mut target) = parse_target(args) else {
        return (
            invalid_arg(
                "Invalid target for secret fill; nothing was sent.",
                "Pass a valid element ref, selector, or omit target.",
            ),
            false,
        );
    };
    // The observed element the cell clicked right before this fill. A fill without a target goes to
    // the focused field, which the page around a frame of another origin cannot see.
    let clicked = args.get("clickedRef").and_then(parse_element_ref);
    let Some(secrets) = ctx.secret_requests else {
        return (
            refused(
                "credential_unavailable",
                "No credential store is available on this host; nothing was sent.",
                "Ask the person for the credential with goat_handoff_create.",
            ),
            false,
        );
    };
    // Query the tab's live URL directly from the desktop (never trusting cell-supplied origins).
    let status_reply = match send_and_unwrap(
        port,
        thread,
        ScreenTabRequest::Status {
            tab_ref: tab_ref.clone(),
        },
        ctx.deadline,
        false,
    )
    .await
    {
        Ok(reply) => reply,
        Err(err) => return err,
    };
    let live_url = status_reply
        .value
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(page_origin) = crate::secrets::normalize_secret_origin(live_url) else {
        return (
            refused(
                "origin_required",
                "This tab is not on an http(s) origin; nothing was sent.",
                "Navigate to an http(s) sign-in page before filling credentials.",
            ),
            false,
        );
    };
    let hosts = ctx.browser_policy.browser_policy().blocked_hosts;
    if let Some(refusal) = address_refusal(live_url, &hosts) {
        return (refusal, false);
    }
    let named = match &target {
        Some(ScreenTabTarget::Ref { element_ref }) => Some(element_ref),
        Some(_) => None,
        None => clicked.as_ref(),
    };
    let frame_id = named.and_then(|r| r.frame_id.as_ref()).map(|f| f.as_str());
    let origin = match field_frame(frames.as_ref(), frame_id) {
        FieldFrame::Page => page_origin.clone(),
        FieldFrame::Child { url } => {
            if let Some(refusal) = address_refusal(&url, &hosts) {
                return (refusal, false);
            }
            if target.is_none() {
                target = clicked
                    .clone()
                    .map(|element_ref| ScreenTabTarget::Ref { element_ref });
            }
            crate::secrets::normalize_secret_origin(&url).unwrap_or_default()
        }
        FieldFrame::Closed => String::new(),
    };
    if origin.is_empty() {
        return (
            refused(
                "origin_required",
                "This field is in a frame whose site GOAT cannot confirm or keeps closed to agents, so nothing was filled.",
                "Ask the person to complete this step directly with goat_handoff_create.",
            ),
            false,
        );
    }
    let Some(origin_url) = ScreenRelayUrl::new(&origin) else {
        return (
            refused(
                "origin_required",
                "This tab's origin is not a valid http(s) URL; nothing was sent.",
                "Navigate to an http(s) sign-in page before filling credentials.",
            ),
            false,
        );
    };
    let secret_ref = crate::secrets::SecretRef::new(secret_ref_raw);
    let map_secret_error = |err: &crate::secrets::SecretRequestError| {
        if origin != page_origin
            && err.reason == goat2_contracts::SecretRequestFailureReason::OriginMismatch
        {
            return frame_origin_mismatch(&origin, &page_origin);
        }
        map_secret_error(err)
    };
    let fill_target = crate::secrets::FillTarget {
        secret_ref: &secret_ref,
        thread_id: thread,
        origin: &origin,
    };

    match method {
        TabMethod::FillSecret => {
            // Reserved like a login: a value that cannot be sent, or a desktop refusal before
            // anything was typed, puts the one-use ref back; a fill that may have typed spends it.
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let outcome = secrets
                .use_secret(fill_target, |secret| {
                    let refused_slot = &refused_before_send;
                    async move {
                        let Some(value) = ScreenRelaySecretValue::new(secret.into_inner()) else {
                            *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                invalid_arg(
                                    "Stored secret cannot be sent to the browser (empty, over 8192 characters, or contains disallowed control characters); nothing was sent.",
                                    "Use a valid credential value or enter it manually.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        let req = ScreenTabRequest::FillSecret {
                            tab_ref,
                            target,
                            origin: origin_url,
                            kind: ScreenTabSecretFillKind::Secret,
                            value,
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => Ok(parse_delivery(&ok.value)),
                            Err((err_body, false)) => {
                                let delivery = delivery_after_refusal(&err_body);
                                *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some((err_body, false));
                                Ok(delivery)
                            }
                            Err(err) => Err(err),
                        }
                    }
                })
                .await;
            if let Some(err) = refused_before_send
                .into_inner()
                .unwrap_or_else(|e| e.into_inner())
            {
                return err;
            }
            match outcome {
                Ok(delivery) => (json!({"result": {"v": delivery_receipt(delivery)}}), true),
                Err(crate::secrets::UseError::Secret(err)) => (map_secret_error(&err), false),
                Err(crate::secrets::UseError::Fill(err)) => err,
            }
        }
        TabMethod::FillLogin => {
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let reported: Mutex<Option<crate::secrets::LoginDelivery>> = Mutex::new(None);
            let thread_id = thread.as_str().to_owned();
            let fill_origins = [origin.clone(), page_origin.clone()];
            let outcome = secrets
                .use_login(fill_target, |mut login| {
                    let refused_slot = &refused_before_send;
                    let reported_slot = &reported;
                    async move {
                        // The first step cleared the username: only the password is left to type.
                        let password_step = login.username.is_empty();
                        let username =
                            ScreenRelaySecretValue::new(std::mem::take(&mut login.username));
                        let password =
                            ScreenRelaySecretValue::new(std::mem::take(&mut login.password));
                        let Some(password) = password.filter(|_| password_step || username.is_some())
                        else {
                            *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                refused(
                                    "credential_unavailable",
                                    "Stored login credential could not be sent to the browser; nothing was sent.",
                                    "Ask the person for the credential again with goat_handoff_create.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        // Record the fill_login attempt only after `use_login` verified a real,
                        // origin-bound saved login ref (so bogus secretRefs cannot bypass the
                        // saved-login handoff guard).
                        for fill_origin in &fill_origins {
                            crate::screen::login_handoff_guard::record_fill_login_attempt(
                                &thread_id,
                                fill_origin,
                            );
                        }
                        let req = match username {
                            Some(username) => ScreenTabRequest::FillLogin {
                                tab_ref,
                                target,
                                origin: origin_url,
                                username,
                                password,
                            },
                            None => ScreenTabRequest::FillSecret {
                                tab_ref,
                                target: target
                                    .or_else(|| {
                                        clicked.map(|element_ref| ScreenTabTarget::Ref {
                                            element_ref,
                                        })
                                    })
                                    .or_else(|| {
                                        ScreenRelaySelector::new(PASSWORD_FIELD).map(|selector| {
                                            ScreenTabTarget::Selector { selector }
                                        })
                                    }),
                                origin: origin_url,
                                kind: ScreenTabSecretFillKind::Secret,
                                value: password,
                            },
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => {
                                let delivery = if password_step {
                                    parse_delivery(&ok.value)
                                } else {
                                    parse_login_delivery(&ok.value)
                                };
                                *reported_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(delivery);
                                Ok(spent_unless_sent_nothing(delivery))
                            }
                            Err((err_body, false)) => {
                                // A page without its password field yet: a fill of one value looks for
                                // its field before it types, so the login keeps its second step.
                                let delivery = if password_step
                                    && err_body["error"]["code"] == "field_mismatch"
                                {
                                    crate::secrets::LoginDelivery::None
                                } else {
                                    delivery_after_refusal(&err_body)
                                };
                                *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some((err_body, false));
                                Ok(delivery)
                            }
                            Err(err) => Err(err),
                        }
                    }
                })
                .await;
            if let Some(err) = refused_before_send
                .into_inner()
                .unwrap_or_else(|e| e.into_inner())
            {
                return err;
            }
            match outcome {
                Ok(delivery) => {
                    let delivery = reported
                        .into_inner()
                        .unwrap_or_else(|e| e.into_inner())
                        .unwrap_or(delivery);
                    (json!({"result": {"v": delivery_receipt(delivery)}}), true)
                }
                Err(crate::secrets::UseError::Secret(err)) => (map_secret_error(&err), false),
                Err(crate::secrets::UseError::Fill(err)) => err,
            }
        }
        TabMethod::FillCard => {
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let reported: Mutex<Option<crate::secrets::LoginDelivery>> = Mutex::new(None);
            let outcome = secrets
                .use_card(fill_target, |card| {
                    let refused_slot = &refused_before_send;
                    let reported_slot = &reported;
                    async move {
                        let (
                            Some(number),
                            Some(expiry_month),
                            Some(expiry_year),
                            Some(cvc),
                            Some(name),
                        ) = (
                            ScreenRelaySecretValue::new(card.number),
                            ScreenRelaySecretValue::new(card.expiry_month),
                            ScreenRelaySecretValue::new(card.expiry_year),
                            ScreenRelaySecretValue::new(card.cvc),
                            ScreenRelaySecretValue::new(card.name),
                        )
                        else {
                            *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                refused(
                                    "credential_unavailable",
                                    "Stored card details could not be sent to the browser; nothing was sent.",
                                    "Ask the person for the card details again with goat_handoff_create.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        let req = ScreenTabRequest::FillCard {
                            tab_ref,
                            target,
                            origin: origin_url,
                            number,
                            expiry_month,
                            expiry_year,
                            cvc,
                            name,
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => {
                                let delivery = parse_delivery(&ok.value);
                                *reported_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(delivery);
                                Ok(spent_unless_sent_nothing(delivery))
                            }
                            Err((err_body, false)) => {
                                let delivery = delivery_after_refusal(&err_body);
                                *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some((err_body, false));
                                Ok(delivery)
                            }
                            Err(err) => Err(err),
                        }
                    }
                })
                .await;
            if let Some(err) = refused_before_send
                .into_inner()
                .unwrap_or_else(|e| e.into_inner())
            {
                return err;
            }
            match outcome {
                Ok(delivery) => {
                    let delivery = reported
                        .into_inner()
                        .unwrap_or_else(|e| e.into_inner())
                        .unwrap_or(delivery);
                    (json!({"result": {"v": delivery_receipt(delivery)}}), true)
                }
                Err(crate::secrets::UseError::Secret(err)) => (map_secret_error(&err), false),
                Err(crate::secrets::UseError::Fill(err)) => err,
            }
        }
        TabMethod::FillOneTimeCode => {
            let refused_before_send: Mutex<Option<(Value, bool)>> = Mutex::new(None);
            let outcome = secrets
                .use_one_time_code(fill_target, |setup| {
                    let refused_slot = &refused_before_send;
                    async move {
                        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
                        let Some(code) =
                            crate::secrets::authenticator::generate_code(&setup, now_ms)
                                .and_then(ScreenRelaySecretValue::new)
                        else {
                            *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                refused(
                                    "credential_unavailable",
                                    "Could not generate a one-time code; nothing was sent.",
                                    "Ask the person for a one-time code with goat_handoff_create.",
                                ),
                                false,
                            ));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        let req = ScreenTabRequest::FillSecret {
                            tab_ref,
                            target,
                            origin: origin_url,
                            kind: ScreenTabSecretFillKind::OneTimeCode,
                            value: code,
                        };
                        match send_and_unwrap(port, thread, req, ctx.deadline, true).await {
                            Ok(ok) => Ok(parse_delivery(&ok.value)),
                            Err((err_body, false)) => {
                                let delivery = delivery_after_refusal(&err_body);
                                *refused_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some((err_body, false));
                                Ok(delivery)
                            }
                            Err(err) => Err(err),
                        }
                    }
                })
                .await;
            if let Some(err) = refused_before_send
                .into_inner()
                .unwrap_or_else(|e| e.into_inner())
            {
                return err;
            }
            match outcome {
                Ok(delivery) => (json!({"result": {"v": delivery_receipt(delivery)}}), true),
                Err(crate::secrets::UseError::Secret(err)) => (map_secret_error(&err), false),
                Err(crate::secrets::UseError::Fill(err)) => err,
            }
        }
        _ => unreachable!("handle_secret_fill only handles fill methods"),
    }
}
