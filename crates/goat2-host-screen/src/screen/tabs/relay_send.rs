//! Sending a tab call over the relay and unwrapping its outcome, including the bounded `listTabs` retry.

use super::*;
use crate::direct_cdp::egress::is_explicit_loopback_host;
use crate::screen::engines::ChromeExtensionEngine;
use goat2_contracts::BrowserEngine;
use goat2_contracts::screen_relay::{ScreenTabDiagnosticRule, ScreenTabRefusalDiagnostic};

pub(super) struct OkReply {
    pub(super) tab_ref: Option<ScreenTabRef>,
    pub(super) value: Value,
    pub(super) truncated: bool,
}

pub(super) async fn send_and_unwrap(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    request: ScreenTabRequest,
    deadline: Instant,
    effecting: bool,
) -> Result<OkReply, (Value, bool)> {
    send_and_unwrap_with_upload_roots(port, thread, request, deadline, effecting, &[]).await
}

/// What an agent may do about a refused screenshot. None of these shows what was hidden.
fn diagnostic_step(diagnostic: ScreenTabRefusalDiagnostic) -> Option<&'static str> {
    use ScreenTabDiagnosticRule as Rule;
    Some(match diagnostic.rule {
        Rule::MaskMoved | Rule::PageChanged => {
            "The page changed while its picture was checked for secrets. Wait until it settles, for example with tab.waitFor(), then try screenshot() again, or use tab.read()."
        }
        Rule::ChangeBesideHidden => {
            "The page keeps changing while a part of it stays hidden (error.detail.diagnostic says what kind). Wait until it settles or go to a view without that part, then try screenshot() again, or use tab.read()."
        }
        Rule::FrameTransform => {
            "A turned or skewed frame holds something that must stay hidden, so its place in the picture is not known. Use tab.read() for this page."
        }
        Rule::PageUnreadable | Rule::ImageMasking => {
            "The page could not be checked for secrets in time. Wait until it has loaded and try screenshot() once more; if it is refused again, use tab.read()."
        }
        Rule::SecretFillFence => {
            "A secret was filled on this page, so no picture is taken of it until the tab goes to another page. Finish the form, or check tab.status()."
        }
        Rule::FrameNavigated | Rule::NoControlSession => return None,
    })
}

/// Decodes a wire-compatible locator refusal reason (`locator_error:v1:<base>:<locator>[:<field_id>]`)
/// emitted by desktop `ScreenRelay.ts` or direct-CDP bridges without breaking `ScreenTabOutcome`'s
/// `deny_unknown_fields` contract. Returns `(base_reason, LocatorError)`.
fn decode_wire_locator_refusal(
    raw_reason: &str,
) -> Option<(String, crate::screen::auth_diagnostics::LocatorError)> {
    use crate::screen::auth_diagnostics::LocatorError;
    let rest = raw_reason.strip_prefix("locator_error:v1:")?;
    let mut parts = rest.splitn(3, ':');
    let base = parts.next()?.trim();
    let locator_kind = parts.next()?.trim();
    let extra = parts.next().map(str::trim);
    if base.is_empty() {
        return None;
    }
    let locator_error = match locator_kind {
        "not_user_visible" => {
            let field_id = extra.filter(|s| !s.is_empty())?;
            LocatorError::NotUserVisible {
                field_id: field_id.to_owned(),
            }
        }
        "element_not_found" => LocatorError::ElementNotFound,
        "unsupported_frame" => LocatorError::UnsupportedFrame,
        "field_type_mismatch" => LocatorError::FieldTypeMismatch,
        "field_invalid" => LocatorError::FieldInvalid,
        "field_not_editable" => LocatorError::FieldNotEditable,
        "submit_invalid" => LocatorError::SubmitInvalid,
        _ => return None,
    };
    Some((base.to_owned(), locator_error))
}

#[cfg(test)]
pub(super) fn unwrap_tab_outcome(
    outcome: ScreenTabOutcome,
    effecting: bool,
) -> Result<OkReply, (Value, bool)> {
    unwrap_tab_outcome_for(outcome, effecting, false, None)
}

pub(super) fn unwrap_tab_outcome_for(
    outcome: ScreenTabOutcome,
    effecting: bool,
    desktop_attached: bool,
    requested_engine: Option<&goat2_contracts::BrowserEngine>,
) -> Result<OkReply, (Value, bool)> {
    match outcome {
        // A refusal whose receipt says the request was dispatched (or is unknown) contradicts
        // itself: never nothing-sent.
        ScreenTabOutcome::Refused {
            receipt: Some(receipt),
            ..
        } if !matches!(receipt.kind, ScreenTabReceiptKind::Refused) => Err(if effecting {
            (
                possibly_landed(
                    "unknown_outcome",
                    "The desktop's refusal carried a receipt that says the request was sent; it may have taken effect.",
                    "Observe the tab before retrying; never resend blindly.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "no_answer",
                    "The desktop could not answer this read.",
                    "Read the tab again.",
                ),
                false,
            )
        }),
        ScreenTabOutcome::Refused {
            reason, diagnostic, ..
        } => {
            let raw_reason = serde_json::to_value(&reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "refused".into());
            let (reason, wire_locator_error) = match decode_wire_locator_refusal(&raw_reason) {
                Some((base, le)) => (base, Some(le)),
                None => (raw_reason, None),
            };
            if reason == "bot_challenge" {
                return Err((auth_wall::challenge_refusal(), false));
            }
            if let Some(webauthn_signal) =
                crate::direct_cdp::webauthn::decode_refusal_reason(&reason)
            {
                return Err((
                    auth_wall::webauthn_refusal(webauthn_signal.as_ref(), None),
                    false,
                ));
            }
            // The desktop scrolled the target into view and then found it still clipped or covered: no click went
            // out, but the scroll did, so the agent hears both (never "nothing was sent").
            if let Some(blocked) = reason
                .strip_prefix("scrolled_")
                .filter(|code| matches!(*code, "not_in_viewport" | "occluded"))
            {
                let body = json!({"error": {
                    "code": blocked,
                    "message": "The page scrolled toward the target, but no click or text was sent: the target is still clipped, outside the viewport or covered.",
                    "nextStep": refusal_step(blocked),
                    "effectStarted": true,
                    "detail": {"clickSent": false, "scrolled": true},
                }});
                return Err((body, true));
            }
            // The click that should focus the target went out before the focus was found elsewhere.
            if reason == "focus_mismatch" {
                let body = json!({"error": {
                    "code": reason,
                    "message": "The target was clicked, but the keyboard focus is not in it, so no text or key was sent.",
                    "nextStep": "Observe the tab: something may have taken the focus or replaced the field. Then target the field that takes the text. A canvas or the page itself cannot hold the focus: click it, then press the key without a target.",
                    "effectStarted": true,
                    "detail": {"clickSent": true, "textSent": false},
                }});
                return Err((body, true));
            }
            let message = match reason.as_str() {
                "no_open_dialog" => {
                    "No JavaScript dialog is open on this tab; nothing was sent.".to_owned()
                }
                "unavailable" => unavailable_message(requested_engine).to_owned(),
                _ => format!("The desktop refused the tab request ({reason}); nothing was sent."),
            };
            if reason == "chrome_access_refused" {
                return Err((
                    json!({"error": {"code": reason, "message": message,
                    "effectStarted": false, "nothingSent": true,
                    "nextStep": "Chrome is refused to a run that was stopped or has ended, and to a thread of an archived or shared bot. Use GOAT browser instead (engine: \"builtin\")."}}),
                    false,
                ));
            }
            let step = diagnostic
                .filter(|_| reason == "redaction_refused")
                .and_then(diagnostic_step)
                .unwrap_or_else(|| {
                    if reason == "unavailable" {
                        unavailable_step(desktop_attached, requested_engine)
                    } else {
                        refusal_step(&reason)
                    }
                });
            let mut body = if reason == "transient_frame_navigation" {
                refused_retryable(&reason, &message, step, 300)
            } else {
                refused(&reason, &message, step)
            };
            if diagnostic.is_some() || wire_locator_error.is_some() {
                let mut detail = serde_json::Map::new();
                if let Some(diagnostic) = diagnostic
                    && let Ok(val) = serde_json::to_value(diagnostic)
                {
                    detail.insert("diagnostic".into(), val);
                }
                if let Some(locator_error) = wire_locator_error
                    && let Ok(val) = serde_json::to_value(locator_error)
                {
                    detail.insert("locator_error".into(), val);
                }
                // The cell's error keeps detail, and drops keys it does not know.
                body["error"]["detail"] = Value::Object(detail);
            }
            Err((body, false))
        }
        ScreenTabOutcome::Ok {
            tab_ref,
            value,
            truncated,
            ..
        } => Ok(OkReply {
            tab_ref,
            value: value.map(|v| v.as_value().clone()).unwrap_or(Value::Null),
            truncated,
        }),
        ScreenTabOutcome::Unknown { reason, .. } => {
            let reason_str = serde_json::to_value(&reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned));
            match reason_str.as_deref() {
                // The browser closed the new tab, so nothing is left that later steps could act on by mistake: the
                // cell goes on, for example to wait for a development server. A request may still have been sent.
                Some(code @ ("navigation_failed" | "navigation_blocked")) => {
                    let message = match code {
                        "navigation_blocked" => {
                            "GOAT's browser rules stopped the page from loading, so the browser closed the new tab."
                        }
                        _ => "The page did not load, so the browser closed the new tab.",
                    };
                    let body = json!({"error": {
                        "code": code,
                        "message": message,
                        "nextStep": refusal_step(code),
                        "effectStarted": true,
                    }});
                    Err((body, false))
                }
                Some("evaluation_failed") => Err((
                    possibly_landed(
                        "evaluation_failed",
                        "The JavaScript expression threw an exception in the page; earlier statements may have taken effect.",
                        "Inspect the page with observe() or fix the expression before retrying.",
                    ),
                    true,
                )),
                Some("redaction_refused") => Err((
                    possibly_landed(
                        "redaction_refused",
                        "The tab action ran, but sensitive page content or secret coverage blocked returning its result; earlier statements may have taken effect.",
                        refusal_step("redaction_refused"),
                    ),
                    true,
                )),
                Some("redaction_history_lost") => Err((
                    possibly_landed(
                        "redaction_history_lost",
                        "The tab action ran, but the tab's redaction history was reset and its result was withheld; earlier statements may have taken effect.",
                        refusal_step("redaction_history_lost"),
                    ),
                    true,
                )),
                _ => Err(if effecting {
                    (
                        possibly_landed(
                            "unknown_outcome",
                            "The desktop cannot tell whether the tab request took effect.",
                            "Observe the tab before retrying; never resend blindly.",
                        ),
                        true,
                    )
                } else {
                    (
                        refused(
                            "no_answer",
                            "The desktop could not answer this read.",
                            "Read the tab again.",
                        ),
                        false,
                    )
                }),
            }
        }
        ScreenTabOutcome::Other(_) => Err(if effecting {
            (
                possibly_landed(
                    "unknown_outcome",
                    "The desktop cannot tell whether the tab request took effect.",
                    "Observe the tab before retrying; never resend blindly.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "no_answer",
                    "The desktop could not answer this read.",
                    "Read the tab again.",
                ),
                false,
            )
        }),
    }
}

pub(super) async fn send_list_tabs_bounded(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    deadline: Instant,
) -> Result<OkReply, (Value, bool)> {
    let no_answer = |message| {
        (
            refused(
                "no_answer",
                message,
                "Check that the GOAT desktop app is responsive, then retry listTabs().",
            ),
            false,
        )
    };
    let timeout = || {
        no_answer(
            "The desktop preview relay did not answer list_tabs within the bounded response timeout.",
        )
    };
    for attempt in 0..LIST_TABS_MAX_ATTEMPTS {
        let now = Instant::now();
        if now >= deadline {
            return Err(if attempt == 0 {
                (
                    refused(
                        "not_sent",
                        "The tab request was not sent: the cell's deadline passed before sending; nothing was sent.",
                        "Run the step again if the cell has time left.",
                    ),
                    false,
                )
            } else {
                timeout()
            });
        }
        let until = deadline.min(now + LIST_TABS_ATTEMPT_TIMEOUT);
        let request = ScreenTabRequest::ListTabs {};
        let send = port.send_with_upload_roots(thread, request, until, &[]);
        let result = tokio::time::timeout_at(until + RELAY_TIMEOUT_GRACE, send)
            .await
            .unwrap_or(TabSend::NoAnswer);
        match result {
            TabSend::Unavailable => return Err((unavailable_from(port), false)),
            TabSend::Answered(outcome) => {
                return unwrap_tab_outcome_for(outcome, false, port.desktop_attached(), None);
            }
            _ if attempt + 1 < LIST_TABS_MAX_ATTEMPTS
                && deadline.saturating_duration_since(Instant::now())
                    >= LIST_TABS_RETRY_MIN_REMAINING =>
            {
                continue;
            }
            TabSend::NotSent if attempt == 0 => return Err(not_sent()),
            TabSend::NotSent => {
                return Err(no_answer(
                    "The desktop preview relay stopped answering list_tabs within the bounded response timeout.",
                ));
            }
            TabSend::NoAnswer => return Err(timeout()),
        }
    }
    Err(timeout())
}

fn not_sent() -> (Value, bool) {
    (
        refused(
            "not_sent",
            "The tab request was not sent: the cell's deadline passed or the desktop reattached first; nothing was sent.",
            "Run the step again if the cell has time left.",
        ),
        false,
    )
}

pub(super) async fn send_and_unwrap_with_upload_roots(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    request: ScreenTabRequest,
    deadline: Instant,
    effecting: bool,
    upload_roots: &[std::path::PathBuf],
) -> Result<OkReply, (Value, bool)> {
    if matches!(request, ScreenTabRequest::ListTabs {}) {
        return send_list_tabs_bounded(port, thread, deadline).await;
    }
    let requested = match &request {
        ScreenTabRequest::OpenInEngine { engine, .. }
        | ScreenTabRequest::ListEngineTabs { engine, .. }
        | ScreenTabRequest::ClaimExternalTab { engine, .. } => Some(engine.clone()),
        _ => None,
    };
    let loopback = match &request {
        ScreenTabRequest::OpenInEngine { url, .. } => {
            url::Url::parse(&agent_url::normalized(url.as_str()))
                .is_ok_and(|url| url.host_str().is_some_and(is_explicit_loopback_host))
        }
        _ => false,
    };
    let tab = crate::screen::headless_browser::request_tab_owned(&request);
    let requested_engine = requested.clone().or_else(|| match &request {
        ScreenTabRequest::SelectTab {
            tab_id: Some(id), ..
        } => port.tab_engine(thread, id.as_str()),
        _ => tab
            .as_ref()
            .and_then(|t| port.tab_engine(thread, t.tab_id.as_str())),
    });
    let send_result = match tokio::time::timeout_at(
        deadline + RELAY_TIMEOUT_GRACE,
        port.send_with_upload_roots(thread, request, deadline, upload_roots),
    )
    .await
    {
        Ok(res) => res,
        Err(_) => TabSend::NoAnswer,
    };
    let outcome = match send_result {
        TabSend::Unavailable => {
            return Err((unavailable_from_for(port, requested_engine.as_ref()), false));
        }
        TabSend::NotSent => return Err(not_sent()),
        TabSend::NoAnswer => {
            return Err(if effecting {
                (
                    possibly_landed(
                        "unknown_outcome",
                        "The desktop did not answer; the tab request may have taken effect.",
                        "Observe the tab before retrying; never resend blindly.",
                    ),
                    true,
                )
            } else {
                (
                    refused(
                        "no_answer",
                        "The desktop did not answer this read.",
                        "Read the tab again.",
                    ),
                    false,
                )
            });
        }
        TabSend::Answered(outcome) => outcome,
    };
    if let ScreenTabOutcome::Refused {
        reason, receipt, ..
    } = &outcome
        && receipt
            .as_ref()
            .is_none_or(|r| r.kind == ScreenTabReceiptKind::Refused)
    {
        if reason.as_str() == "bot_challenge"
            && let Some(tab) = tab
        {
            super::super::handoff_lease::hold(&tab, true);
        }
        if let Some(engine @ (BrowserEngine::Chrome | BrowserEngine::Aside)) = requested {
            let code = reason.as_str();
            if code == "extension_not_connected" {
                // The router checks consent before reporting a missing connection.
                let connected = port
                    .chrome_bridge_broker()
                    .map(|b| b.connected_profiles())
                    .unwrap_or_default();
                let step = ChromeExtensionEngine::connection_step(&engine, &connected);
                return Err((
                    refused(
                        code,
                        "The requested browser profile is not connected.",
                        step,
                    ),
                    false,
                ));
            }
            if code == "blocked_host" && loopback {
                return Err((
                    refused(
                        code,
                        "Signed-in browser extensions block loopback by default to protect local services.",
                        r#"For local development on loopback use engine: "builtin". Respect any host blocks set by the person."#,
                    ),
                    false,
                ));
            }
        }
    }
    unwrap_tab_outcome_for(
        outcome,
        effecting,
        port.desktop_attached(),
        requested_engine.as_ref(),
    )
}

#[cfg(test)]
#[tokio::test]
async fn chrome_list_tabs_unavailable_when_desktop_attached_never_says_open_goat_desktop_app() {
    use crate::screen::relay::fake::FakeDesktop;
    use goat2_contracts::{BrowserEngine::Chrome, ThreadId, screen_relay::ScreenTabRefusalReason};
    let relay = super::tests::relay();
    let refused = ScreenTabOutcome::Refused {
        reason: ScreenTabRefusalReason::Unavailable,
        receipt: None,
        diagnostic: None,
    };
    let _desktop = FakeDesktop::attach(&relay, move |_| Some(refused.clone()));
    let t = ThreadId::new("t");
    let dl = Instant::now() + std::time::Duration::from_secs(5);
    let chrome = ScreenTabRequest::ListEngineTabs {
        engine: Chrome,
        profile: None,
    };
    for (req, want) in [
        (chrome, "screen.app()"),
        (ScreenTabRequest::ListTabs {}, "GOAT Desktop"),
    ] {
        let res = send_and_unwrap(&*relay, &t, req, dl, false).await;
        let step = res.err().unwrap().0["error"]["nextStep"].to_string();
        assert!(
            !step
                .to_ascii_lowercase()
                .contains("open the goat desktop app")
                && step.contains(want),
            "{step}"
        );
    }
}

#[cfg(test)]
#[tokio::test]
async fn extension_open_guidance_distinguishes_aside_only_and_loopback() {
    use crate::chrome_bridge::broker::ChromeBridgeBroker;
    use crate::chrome_bridge::tests::{connect_fake_extension, short_temp_dir};
    use crate::screen::engines::{
        chrome_authorizer::TestChromeAuthorizer, host_routing_port_with_chrome,
    };
    use crate::screen::relay::fake::FakeDesktop;
    use goat2_contracts::{
        ThreadId,
        screen_relay::{ScreenRelayUrl, ScreenTabRefusalReason},
    };
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").unwrap();
    let relay = super::tests::relay();
    let router = host_routing_port_with_chrome(relay.clone(), "test", Some(broker.handle()), None);
    router.set_chrome_authorizer(Arc::new(TestChromeAuthorizer));
    let open = async |port: &dyn TabPort, engine, code: &str| {
        let request = ScreenTabRequest::OpenInEngine {
            engine,
            url: ScreenRelayUrl::new("http://127.0.0.1:3000/").unwrap(),
            profile: None,
        };
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let thread = ThreadId::new("t");
        let Err((body, false)) = send_and_unwrap(port, &thread, request, deadline, true).await
        else {
            panic!("expected a refusal before dispatch");
        };
        assert_eq!(body["error"]["code"], code);
        body["error"]["nextStep"].as_str().unwrap().to_owned()
    };
    let chrome = async || open(&router, BrowserEngine::Chrome, "extension_not_connected").await;
    assert!(chrome().await.contains("No Chrome or Aside"));
    let (_aside, ..) =
        connect_fake_extension(tmp.path(), "aside", &"1".repeat(32), "Personal", None).await;
    let step = chrome().await;
    assert!(step.contains("Aside is connected") && step.contains(r#"engine: "aside""#));
    broker.shutdown().await;
    let _blocked = FakeDesktop::attach(&relay, |_| {
        Some(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::BlockedHost,
            receipt: None,
            diagnostic: None,
        })
    });
    let step = open(&*relay, BrowserEngine::Aside, "blocked_host").await;
    assert!(step.contains("loopback") && step.contains(r#"engine: "builtin""#));
}
