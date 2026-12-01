//! Screen-cell tab calls routed through the desktop relay ([super::relay::TabPort]).
//!
//! The host keeps its own table of the tab targetRefs it minted for the current turn: a call
//! whose ref is not one of them (another turn, another thread, a forged or edited ref) is
//! refused before anything is sent. Only a refusal says nothing was sent; a request the desktop
//! did not answer may have landed and is never replayed.
use super::relay::{TabPort, TabSend};
use goat2_contracts::screen_relay::{
    ScreenRelayUrl, ScreenTabHistoryDirection, ScreenTabOutcome, ScreenTabRef, ScreenTabRequest,
};
use serde_json::{Value, json};
use tokio::time::Instant;

/// A tab targetRef the host minted for an open, and the desktop tab it names.
pub(super) struct StoredTab {
    minted: Value,
    tab: ScreenTabRef,
}

/// The tab methods the relay serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabMethod {
    Open,
    Navigate,
    Back,
    Forward,
    Close,
    Observe,
    Logs,
}

impl TabMethod {
    /// The relayed method for a cell call: observe only on a tab target (on an app target it is
    /// the app engine's).
    pub(super) fn route(method: &str, tab_target: bool) -> Option<Self> {
        Some(match method {
            "open_tab" => Self::Open,
            "navigate_tab" => Self::Navigate,
            "back_tab" => Self::Back,
            "forward_tab" => Self::Forward,
            "close_tab" => Self::Close,
            "tab_logs" => Self::Logs,
            "observe" if tab_target => Self::Observe,
            _ => return None,
        })
    }

    /// Whether the call can change the tab; only these can have landed.
    pub(super) fn effecting(self) -> bool {
        !matches!(self, Self::Observe | Self::Logs)
    }
}

fn first_arg(frame: &Value) -> Value {
    frame["args"]
        .as_array()
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or_else(|| json!({}))
}

/// Whether a call names a tab target (in the frame or its argument).
pub(super) fn is_tab_target(frame: &Value) -> bool {
    let kind =
        |v: Option<&Value>| v.and_then(|r| r.get("kind")).and_then(Value::as_str) == Some("tab");
    kind(frame.get("targetRef")) || kind(first_arg(frame).get("targetRef"))
}

pub(super) struct TabCallCtx<'a> {
    pub thread: &'a str,
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub deadline: Instant,
    pub return_bytes: usize,
}

fn refused(code: &str, message: &str, next_step: &str) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":false}})
}

fn possibly_landed(code: &str, message: &str, next_step: &str) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":true,"safety":{"possibleCommit":true}}})
}

fn unavailable() -> Value {
    refused(
        "browser_unavailable",
        "No GOAT desktop browser is attached to this host; nothing was sent.",
        "Open the GOAT desktop app on this machine; its browser attaches to the host by itself. Then run the cell again.",
    )
}

fn refusal_step(reason: &str) -> &'static str {
    match reason {
        "user_in_control" | "not_in_control" => {
            "The person controls this tab; wait until they hand it back, then observe it again."
        }
        "tab_closed" => "The tab is closed; open a new one with screen.openTab({url}).",
        "stale_generation" => {
            "The tab's page was replaced; take the tab again before acting on it."
        }
        "tab_limit" => "Close a tab this thread no longer needs, then open the new one.",
        "no_history_entry" => "There is no page to go to in that direction.",
        _ => "Nothing was sent; check the tab with observe() before trying again.",
    }
}

/// The cell's view of a desktop observation (P3-B's Observation): numbered elements, the
/// indexed text and the host targetRef. Content stays as the desktop masked it.
fn observation(value: &Value, target_ref: &Value, generation: u64, cut: bool) -> Value {
    let mut lines = Vec::new();
    let mut elements = Vec::new();
    for (i, element) in value["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let index = i + 1;
        let role = element["role"].as_str().unwrap_or("generic");
        if let Some(reason) = element["omitted"].as_str() {
            lines.push(format!("[{index}] {role} (omitted: {reason})"));
        } else {
            let mut line = format!("[{index}] {role}");
            if let Some(name) = element["name"].as_str() {
                line.push_str(&format!(" {name:?}"));
            }
            if let Some(text) = element["text"].as_str() {
                line.push(' ');
                line.push_str(text);
            }
            if let Some(href) = element["href"].as_str() {
                line.push_str(&format!(" -> {href}"));
            }
            if let Some(states) = element["states"].as_array().filter(|s| !s.is_empty()) {
                let states: Vec<&str> = states.iter().filter_map(Value::as_str).collect();
                line.push_str(&format!(" [{}]", states.join(", ")));
            }
            lines.push(line);
        }
        let mut entry = json!({"index": index, "role": role,
            "ref": {"frameId": element["frameId"], "backendNodeId": element["backendNodeId"]}});
        if let Some(name) = element.get("name").filter(|n| n.is_string()) {
            entry["name"] = name.clone();
        }
        elements.push(entry);
    }
    let omitted: Vec<Value> = value["omitted"]["byReason"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(kind, count)| json!({"kind": kind, "count": count}))
        .collect();
    let mut shown = json!({
        "observationId": crate::util::new_id("obs"),
        "mode": "full",
        "url": value["url"],
        "title": value["title"],
        "targetRef": target_ref,
        "targetGeneration": generation,
        "surfaceGeneration": value["surfaceGeneration"],
        "truncated": cut || value["truncated"] == true,
        "omitted": omitted,
        "elements": elements,
        "indexedText": lines.join("\n"),
    });
    if let Some(dialog) = value.get("dialog").filter(|d| d.is_object()) {
        shown["dialog"] = dialog.clone();
    }
    shown
}

/// One relayed tab call. Returns the reply body ({result} or {error}) and whether its effect
/// may have landed.
pub(super) async fn call(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &std::sync::Mutex<super::child::Bindings>,
) -> (Value, bool) {
    let Some(port) = port else {
        return (unavailable(), false);
    };
    if !port.enabled() {
        return (
            refused(
                "browser_unavailable",
                "Desktop tab automation is switched off on this host; nothing was sent.",
                "Tab automation is switched off on this host (GOAT2_SCREEN_RELAY=0); remove that setting and restart the host, or use app targets.",
            ),
            false,
        );
    }
    let thread = goat2_contracts::ThreadId::new(ctx.thread);
    let args = first_arg(frame);
    // The tab this call names, resolved only from the host's own table.
    let resolve = || -> Option<(Value, ScreenTabRef)> {
        let target = frame.get("targetRef")?;
        if args.get("targetRef") != Some(target) {
            return None;
        }
        let table = tabs.lock().unwrap();
        if table.turn != ctx.turn_id {
            return None;
        }
        let stored = table.tabs.get(target.get("id")?.as_str()?)?;
        (stored.minted == *target).then(|| (stored.minted.clone(), stored.tab.clone()))
    };
    let stale = || {
        refused(
            "stale_reference",
            "The tab target is no longer valid; nothing was sent.",
            "Open the tab again with screen.openTab({url}) in this turn.",
        )
    };
    let url = || {
        args.get("url")
            .and_then(Value::as_str)
            .and_then(ScreenRelayUrl::new)
    };
    let bad_url = || {
        refused(
            "invalid_argument",
            "A url of 1 to 8192 characters without control characters is needed; nothing was sent.",
            "Pass a full url, for example http://localhost:3000.",
        )
    };
    let (request, target) = match method {
        TabMethod::Open => match url() {
            Some(url) => (ScreenTabRequest::Open { url }, None),
            None => return (bad_url(), false),
        },
        _ => {
            let Some((minted, tab_ref)) = resolve() else {
                return (stale(), false);
            };
            let request = match method {
                TabMethod::Navigate => match url() {
                    Some(url) => ScreenTabRequest::Navigate {
                        tab_ref: tab_ref.clone(),
                        url,
                    },
                    None => return (bad_url(), false),
                },
                TabMethod::Back | TabMethod::Forward => ScreenTabRequest::History {
                    tab_ref: tab_ref.clone(),
                    direction: if method == TabMethod::Back {
                        ScreenTabHistoryDirection::Back
                    } else {
                        ScreenTabHistoryDirection::Forward
                    },
                },
                TabMethod::Close => ScreenTabRequest::Close {
                    tab_ref: tab_ref.clone(),
                },
                TabMethod::Observe => {
                    if args.get("screenshot") == Some(&Value::Bool(true)) {
                        return (
                            refused(
                                "unsupported",
                                "Tab screenshots are not available yet; nothing was sent.",
                                "Observe the tab without screenshot.",
                            ),
                            false,
                        );
                    }
                    ScreenTabRequest::Observe {
                        tab_ref: tab_ref.clone(),
                        limits: None,
                    }
                }
                TabMethod::Logs => {
                    let since = match args.get("since") {
                        None => None,
                        Some(v) => match v.as_u64().filter(|n| *n < (1u64 << 53)) {
                            Some(n) => Some(n),
                            None => {
                                return (
                                    refused(
                                        "invalid_argument",
                                        "since must be a whole number; nothing was sent.",
                                        "Pass the next value an earlier logs() call returned.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::Logs {
                        tab_ref: tab_ref.clone(),
                        since,
                    }
                }
                TabMethod::Open => unreachable!("handled above"),
            };
            (request, Some((minted, tab_ref)))
        }
    };
    let effecting = method.effecting();
    let outcome = match port.send(&thread, request, ctx.deadline).await {
        TabSend::Unavailable => return (unavailable(), false),
        TabSend::NotSent => {
            return (
                refused(
                    "not_sent",
                    "The tab request was not sent: the cell's deadline passed or the desktop reattached first; nothing was sent.",
                    "Run the step again if the cell has time left.",
                ),
                false,
            );
        }
        TabSend::NoAnswer => {
            return if effecting {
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
            };
        }
        TabSend::Answered(outcome) => outcome,
    };
    let (value, truncated) = match outcome {
        // A refusal whose receipt says the request was dispatched (or is unknown) contradicts
        // itself: never nothing-sent.
        ScreenTabOutcome::Refused {
            receipt: Some(receipt),
            ..
        } if !matches!(
            receipt.kind,
            goat2_contracts::screen_relay::ScreenTabReceiptKind::Refused
        ) =>
        {
            return if effecting {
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
            };
        }
        ScreenTabOutcome::Refused { reason, .. } => {
            let reason = serde_json::to_value(&reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "refused".into());
            let message =
                format!("The desktop refused the tab request ({reason}); nothing was sent.");
            return (refused(&reason, &message, refusal_step(&reason)), false);
        }
        ScreenTabOutcome::Ok {
            tab_ref,
            value,
            truncated,
            ..
        } => {
            if method == TabMethod::Open {
                let thread_key = port.thread_key(&thread);
                let Some(tab_ref) = tab_ref.filter(|t| {
                    thread_key
                        .as_ref()
                        .is_some_and(|k| t.thread_id.as_str() == k.as_str())
                }) else {
                    return (
                        possibly_landed(
                            "invalid_reply",
                            "The desktop answered the open without a tab of this thread; a tab may have opened.",
                            "List the thread's tabs in the desktop before opening another.",
                        ),
                        true,
                    );
                };
                let id = crate::util::new_id("target");
                let reference = json!({"kind":"tab","environmentId":ctx.thread,"runId":ctx.run_id,
                    "turnId":ctx.turn_id,"id":id,"generation":tab_ref.generation});
                let value = json!({"targetRef": reference, "tab": {"tabId": tab_ref.tab_id}});
                let mut table = tabs.lock().unwrap();
                if table.turn == ctx.turn_id {
                    table.tabs.insert(
                        id,
                        StoredTab {
                            minted: reference,
                            tab: tab_ref,
                        },
                    );
                }
                (value, false)
            } else {
                (
                    value.map(|v| v.as_value().clone()).unwrap_or(Value::Null),
                    truncated,
                )
            }
        }
        ScreenTabOutcome::Unknown { .. } | ScreenTabOutcome::Other(_) => {
            return if effecting {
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
            };
        }
    };
    let value = match method {
        TabMethod::Observe => {
            let (minted, tab) = target.expect("observe resolved a tab");
            if !value.is_object() {
                return (
                    refused(
                        "invalid_reply",
                        "The desktop answered the observation without a page.",
                        "Read the tab again.",
                    ),
                    false,
                );
            }
            observation(&value, &minted, tab.generation, truncated)
        }
        TabMethod::Logs => {
            let mut logs = json!({});
            for key in ["entries", "next", "dropped", "omitted"] {
                if let Some(field) = value.get(key) {
                    logs[key] = field.clone();
                }
            }
            logs["truncated"] = json!(truncated || value["truncated"] == true);
            logs
        }
        TabMethod::Open => value,
        _ => json!({"sent": true}),
    };
    // Host backstop: a reply over the cell's return limit is refused, never cut; an effect stays.
    let size = serde_json::to_vec(&value).map_or(usize::MAX, |b| b.len());
    if size > ctx.return_bytes {
        let body = if effecting {
            possibly_landed(
                "reply_too_large",
                "The tab reply exceeded the cell's return limit.",
                "Observe the tab before retrying.",
            )
        } else {
            refused(
                "reply_too_large",
                "The tab reply exceeded the cell's return limit.",
                "Raise the cell's returnBytes limit or read less.",
            )
        };
        return (body, effecting);
    }
    (json!({"result": {"v": value}}), effecting)
}

#[cfg(test)]
mod tests {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    use crate::screen::child::CellRequest;
    use crate::screen::relay::fake::{FakeDesktop, tab};
    use crate::screen::relay::{TabPort, TabRelay};
    use crate::screen::supervisor::Supervisor;
    use goat2_contracts::screen_relay::{
        ScreenRelayValue, ScreenTabOutcome, ScreenTabReceipt, ScreenTabReceiptKind,
        ScreenTabRequest, ScreenTabUnknownReason,
    };
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn relay() -> Arc<TabRelay> {
        let relay = Arc::new(TabRelay::with_credential(
            crate::screen::relay::new_credential(),
        ));
        relay.set_environment("env".into());
        relay
    }

    fn supervisor(relay: &Arc<TabRelay>, app: Option<Arc<FakeApp>>) -> Supervisor {
        Supervisor::with_app_engine(
            crate::screen::test_support::ensure_helper(),
            app.map(|a| a as Arc<dyn crate::screen::app_port::AppEngine>),
        )
        .with_tab_port(Some(relay.clone() as Arc<dyn TabPort>))
    }

    async fn cell(
        s: &Supervisor,
        turn: &str,
        id: &str,
        code: &str,
    ) -> crate::screen::supervisor::CellResult {
        let request = CellRequest {
            run_id: "run",
            turn_id: turn,
            cell_id: id,
            code,
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: crate::screen::goat_port::CellMode::Screen,
            code_ctx: None,
        };
        s.run(s.admit("t").unwrap(), request).await.unwrap()
    }

    fn ok(value: Option<Value>) -> ScreenTabOutcome {
        ScreenTabOutcome::Ok {
            tab_ref: None,
            value: value.map(|v| ScreenRelayValue::new(v).unwrap()),
            truncated: false,
            receipt: None,
        }
    }

    fn page() -> Value {
        json!({"version":1,"ref":{"threadId":"env:t","tabId":"tab-1","generation":1},"surfaceGeneration":2,
            "url":"http://localhost:3000/","title":"Home","frames":[],
            "elements":[
                {"frameId":"f","backendNodeId":5,"parentBackendNodeId":null,"role":"button","name":"Sign in"},
                {"frameId":"f","backendNodeId":6,"parentBackendNodeId":5,"role":"textbox","omitted":"sensitive"}],
            "truncated":false,"omitted":{"total":1,"byReason":{"sensitive":1}},"limits":{},"delivery":{}})
    }

    fn desktop(request: &ScreenTabRequest) -> Option<ScreenTabOutcome> {
        Some(match request {
            ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-1", 1)),
                value: None,
                truncated: false,
                receipt: None,
            },
            ScreenTabRequest::Observe { .. } => ok(Some(page())),
            ScreenTabRequest::Logs { .. } => ok(Some(
                json!({"version":1,"entries":[{"seq":3,"timestamp":1,"kind":"console.log","text":"ready"}],
                "next":3,"truncated":false,"dropped":0,"omitted":0,"delivery":{"secret":"not for the cell"}}),
            )),
            _ => ok(None),
        })
    }

    /// Dev S22's browser half against a fake desktop, mixed with app calls in one cell: open,
    /// goto, back, observe, logs and close each reach the desktop as their own op, app calls
    /// reach the app engine in order, and only the effecting tab calls count as possibly landed.
    #[tokio::test]
    async fn a_cell_drives_a_desktop_tab_and_an_app_through_the_relay() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let app = Arc::new(FakeApp::new());
        app.reply(
            AppMethod::ListApps,
            json!({"apps":[{"pid":42}]}),
            Effect::NotSent,
        );
        let s = supervisor(&relay, Some(app.clone()));
        let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const apps = await screen.list_apps(); \
            await t.goto('http://localhost:3000/b'); await t.back(); \
            const o = await t.observe(); const l = await t.logs({since: 0}); await t.close(); \
            return ({kind: t.kind, tabId: t.tabId, text: o.text, url: o.url, next: l.next, entries: l.entries.length, delivery: l.delivery, apps: apps.apps.length})").await;
        assert_eq!(
            result.frame["value"],
            json!({"kind":"tab","tabId":"tab-1","text":"[1] button \"Sign in\"\n[2] textbox (omitted: sensitive)",
                "url":"http://localhost:3000/","next":3,"entries":1,"apps":1}),
            "{}",
            result.frame
        );
        let ops: Vec<String> = desktop
            .requests()
            .into_iter()
            .map(|(_, key, request)| {
                assert_eq!(key, "env:t");
                serde_json::to_value(&request).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            ops,
            ["open", "navigate", "history", "observe", "logs", "close"]
        );
        assert_eq!(app.calls().len(), 1);
        // open 1, list_apps 2, goto 3, back 4, observe 5, logs 6, close 7
        assert_eq!(result.possibly_landed_call_ids, vec![1, 3, 4, 7]);
    }

    #[tokio::test]
    async fn without_an_attached_desktop_tab_calls_say_how_to_attach_and_send_nothing() {
        let relay = relay();
        let s = supervisor(&relay, None);
        let result = cell(&s, "turn", "a", "try { return await screen.openTab({url:'http://localhost:3000'}) } catch (e) { return ({code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep}) }").await;
        assert_eq!(
            result.frame["value"]["code"], "browser_unavailable",
            "{}",
            result.frame
        );
        assert_eq!(result.frame["value"]["nothingSent"], true);
        assert!(
            result.frame["value"]["nextStep"]
                .as_str()
                .unwrap()
                .contains("GOAT desktop app")
        );
        assert!(result.possibly_landed_call_ids.is_empty());
    }

    /// An unknown answer is possibly landed (never nothingSent), and a desktop refusal is
    /// nothingSent with the desktop's reason.
    #[tokio::test]
    async fn unknown_is_possibly_landed_and_only_a_refusal_is_nothing_sent() {
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |request| match request {
            ScreenTabRequest::Navigate { .. } => Some(ScreenTabOutcome::Unknown {
                reason: ScreenTabUnknownReason::LostChannel,
            }),
            ScreenTabRequest::History { .. } => Some(ScreenTabOutcome::Refused {
                reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::UserInControl,
                receipt: None,
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); const out = []; \
            for (const step of [() => t.goto('http://x.test'), () => t.back()]) { try { await step() } catch (e) { out.push([e.code, e.nothingSent]) } } return out").await;
        assert_eq!(
            result.frame["value"],
            json!([["unknown_outcome", false], ["user_in_control", true]]),
            "{}",
            result.frame
        );
        assert_eq!(result.possibly_landed_call_ids, vec![1, 2]);
    }

    /// A tab kept in screen.state from an earlier turn is refused by the host before anything
    /// is sent (its targetRef names the old turn).
    #[tokio::test]
    async fn a_tab_from_an_earlier_turn_is_refused_before_sending() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);
        cell(
            &s,
            "turn-1",
            "a",
            "screen.state.t = await screen.openTab({url:'http://localhost:3000'}); return 1",
        )
        .await;
        let result = cell(
            &s,
            "turn-2",
            "b",
            "try { return await screen.state.t.observe() } catch (e) { return [e.code, e.nothingSent] }",
        )
        .await;
        assert_eq!(
            result.frame["value"],
            json!(["stale_reference", true]),
            "{}",
            result.frame
        );
        assert_eq!(
            desktop.requests().len(),
            1,
            "only the first turn's open left the host"
        );
    }

    /// Answers open with a tab and every other request with one fixed outcome.
    struct Fixed(ScreenTabOutcome);
    #[async_trait::async_trait]
    impl TabPort for Fixed {
        fn thread_key(
            &self,
            thread: &goat2_contracts::ThreadId,
        ) -> Option<goat2_contracts::screen_relay::ScreenRelayThreadKey> {
            goat2_contracts::screen_relay::ScreenRelayThreadKey::new(format!(
                "env:{}",
                thread.as_str()
            ))
        }
        async fn send(
            &self,
            _: &goat2_contracts::ThreadId,
            request: ScreenTabRequest,
            _: tokio::time::Instant,
        ) -> crate::screen::relay::TabSend {
            crate::screen::relay::TabSend::Answered(match request {
                ScreenTabRequest::Open { .. } => desktop(&request).unwrap(),
                _ => self.0.clone(),
            })
        }
    }

    /// Review P2 (9741043c): a refusal whose receipt says dispatched is not nothing-sent; the
    /// effecting call stays possibly landed.
    #[tokio::test]
    async fn a_refusal_with_a_dispatched_receipt_is_possibly_landed() {
        let receipt = ScreenTabReceipt {
            kind: ScreenTabReceiptKind::Dispatched,
            request_id: goat2_contracts::screen_relay::ScreenRelayRequestId::new(format!(
                "{}.host0123456789abcdef-1:2",
                crate::screen::relay::fake::EPOCH
            ))
            .unwrap(),
        };
        let port = Arc::new(Fixed(ScreenTabOutcome::Refused {
            reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::TabClosed,
            receipt: Some(receipt),
        }));
        let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
            .with_tab_port(Some(port as Arc<dyn TabPort>));
        let result = cell(
            &s,
            "turn",
            "a",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { return await t.back() } catch (e) { return [e.code, e.nothingSent] }",
        )
        .await;
        assert_eq!(
            result.frame["value"],
            json!(["unknown_outcome", false]),
            "{}",
            result.frame
        );
        assert_eq!(result.possibly_landed_call_ids, vec![1, 2]);
    }
}
