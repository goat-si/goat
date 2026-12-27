//! Outcome contracts of the direct backend against a scripted browser: what evaluate, screenshot points,
//! uploads, fetch and loopback navigation answer, and which CDP calls they make.

use super::browser::Browser;
use super::ops;
use super::outcome::is_unknown;
use super::security_fetch_webauthn_tests::{insert_tab, make_test_browser};
use super::tab::{Context, TabHandle};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use async_trait::async_trait;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;

type Answer = Box<dyn Fn(&str, &Value) -> Option<Result<Value, CdpError>> + Send + Sync>;

/// A browser that records every call and answers from a script; anything the script leaves out gets the
/// answer of an empty page without cookies or fields.
struct Scripted {
    answer: Answer,
    calls: Mutex<Vec<(String, Value)>>,
}

impl Scripted {
    fn sent(&self, method: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, params)| params.clone())
            .collect()
    }

    fn inputs(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m.starts_with("Input."))
            .count()
    }
}

#[async_trait]
impl CdpTransport for Scripted {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_owned(), params.clone()));
        if let Some(answer) = (self.answer)(method, &params) {
            return answer;
        }
        Ok(match method {
            "Storage.getCookies" => json!({"cookies": []}),
            "Page.createIsolatedWorld" => json!({"executionContextId": 9}),
            "Runtime.callFunctionOn" => {
                json!({"result": {"value": {"values": [], "complete": true}}})
            }
            _ => json!({}),
        })
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

struct Fixture {
    transport: Arc<Scripted>,
    handle: TabHandle,
    context: Arc<Context>,
    _events: mpsc::UnboundedSender<TransportEvent>,
}

impl Fixture {
    async fn new(
        blocked_hosts: &[&str],
        answer: impl Fn(&str, &Value) -> Option<Result<Value, CdpError>> + Send + Sync + 'static,
    ) -> Self {
        let transport = Arc::new(Scripted {
            answer: Box::new(answer),
            calls: Mutex::default(),
        });
        let blocked = blocked_hosts.iter().map(|h| (*h).to_owned()).collect();
        let (browser, context, events) = make_test_browser(transport.clone(), blocked).await;
        insert_tab(&browser, &context, "https://app.example/");
        let handle = TabHandle {
            browser,
            tab_id: "tab-1".to_owned(),
            session_id: "sess-1".to_owned(),
            external_tab_id: None,
            request_id: "req-1".to_owned(),
            deadline: Instant::now() + Duration::from_secs(10),
            frame: None,
        };
        Self {
            transport,
            handle,
            context,
            _events: events,
        }
    }

    async fn op(&self, op: &str, request: Value) -> Value {
        self.op_with(op, request, &[]).await
    }

    async fn op_with(&self, op: &str, request: Value, roots: &[PathBuf]) -> Value {
        let request: Map<String, Value> = request.as_object().cloned().unwrap();
        ops::dispatch(&self.handle, op, &request, roots).await
    }
}

fn refusal(reason: &str) -> Value {
    json!({"kind": "refused", "reason": reason})
}

fn not_allowed() -> CdpError {
    CdpError::Protocol {
        code: -32000,
        message: "Not allowed".to_owned(),
    }
}

/// An expression that never parsed is refused; one that threw while it ran is evaluation_failed with an
/// honest "may have acted", does not latch the tab, and is never a lost channel.
#[tokio::test]
async fn evaluate_names_a_failed_expression_and_says_whether_it_ran() {
    let threw = json!({"kind": "unknown", "reason": "evaluation_failed"});
    let syntax = json!({"className": "SyntaxError"});
    let frames = json!({"callFrames": [{"functionName": "parse"}]});
    // The frames as the description of an error shows them while the console is off.
    let shown = json!({"className": "SyntaxError", "description": "SyntaxError: bad\n    at <anonymous>:1:7"});
    for (details, expected) in [
        (
            json!({"text": "Uncaught", "exception": syntax}),
            refusal("evaluation_failed"),
        ),
        (
            json!({"text": "Uncaught", "exception": syntax, "stackTrace": frames}),
            threw.clone(),
        ),
        (
            json!({"text": "Uncaught (in promise)", "exception": syntax}),
            threw.clone(),
        ),
        (
            json!({"text": "Uncaught", "exception": shown}),
            threw.clone(),
        ),
        (
            json!({"text": "Uncaught", "exception": {"className": "TypeError"}}),
            threw.clone(),
        ),
        (json!({"text": "Uncaught"}), threw.clone()),
    ] {
        for page_hides_frames in [false, true] {
            let (answer, shown) = (details.clone(), shown.clone());
            let fixture = Fixture::new(&[], move |method, params| {
                (method == "Runtime.evaluate").then(|| {
                    // Every other expression is the host's own question whether errors here show frames.
                    let answer = match (params["expression"] == "go()", page_hides_frames) {
                        (true, _) => answer.clone(),
                        (false, false) => json!({"text": "Uncaught", "exception": shown}),
                        (false, true) => {
                            json!({"text": "Uncaught", "exception": {"className": "SyntaxError"}})
                        }
                    };
                    Ok(json!({"result": {}, "exceptionDetails": answer}))
                })
            })
            .await;
            let outcome = fixture.op("evaluate", json!({"expression": "go()"})).await;
            let expected = if page_hides_frames { &threw } else { &expected };
            assert_eq!(&outcome, expected, "{details}");
            assert!(!is_unknown(&outcome), "{details} latched the tab");
        }
    }
    // The extension transport reports no stack, so nothing there proves the expression never ran.
    let mut extension = Fixture::new(&[], |method, _| match method {
        "Runtime.evaluate" => Some(Ok(json!({
            "result": {},
            "exceptionDetails": {"text": "Uncaught", "exception": {"className": "SyntaxError"}},
        }))),
        "Network.getCookies" => Some(Ok(json!({"cookies": []}))),
        _ => None,
    })
    .await;
    extension.handle.external_tab_id = Some(42);
    let outcome = extension
        .op("evaluate", json!({"expression": "go()"}))
        .await;
    assert_eq!(outcome, threw);

    let lost = Fixture::new(&[], |method, _| {
        (method == "Runtime.evaluate").then_some(Err(CdpError::Closed))
    })
    .await;
    let outcome = lost.op("evaluate", json!({"expression": "go()"})).await;
    assert_eq!(outcome["reason"], "lost_channel");
    assert!(is_unknown(&outcome));
}

/// A screenshot pixel without a screenshot of the current page is refused before any input is sent.
#[tokio::test]
async fn screenshot_points_without_a_screenshot_are_stale() {
    let fixture = Fixture::new(&[], |_, _| None).await;
    let shot =
        json!({"kind": "point", "point": {"x": 40, "y": 20, "coordinateSpace": "screenshot"}});
    let css = json!({"kind": "point", "point": {"x": 1, "y": 1}});
    for (op, request) in [
        ("click", json!({"target": shot})),
        ("click", json!({"target": shot, "timeoutMs": 200})),
        ("hover", json!({"target": shot})),
        ("scroll", json!({"target": shot, "deltaY": 10})),
        ("type_text", json!({"target": shot, "text": "a"})),
        ("set_value", json!({"target": shot, "text": "a"})),
        ("drag", json!({"from": shot, "to": css})),
        ("drag", json!({"from": css, "to": shot})),
        (
            "drag",
            json!({"path": [css["point"].clone(), shot["point"].clone()]}),
        ),
        ("verify_state", json!({"condition": {"target": shot}})),
        ("wait_for", json!({"condition": {"target": shot}})),
    ] {
        assert_eq!(
            fixture.op(op, request.clone()).await,
            refusal("stale_reference"),
            "{op} {request}"
        );
    }
    assert_eq!(fixture.transport.inputs(), 0);

    // With a current screenshot the same pixel is clicked at its CSS position.
    fixture
        .handle
        .with_tab(|t| t.screenshot_scale = Some((0.5, 0.5, 0.0, 0.0)));
    let clicked = fixture.op("click", json!({"target": shot})).await;
    assert_eq!(clicked["kind"], "ok", "{clicked}");
    let pressed: Vec<Value> = fixture
        .transport
        .sent("Input.dispatchMouseEvent")
        .into_iter()
        .filter(|p| p["type"] == "mousePressed")
        .map(|p| json!([p["x"], p["y"]]))
        .collect();
    assert_eq!(pressed, [json!([20.0, 10.0])]);
}

/// Clearing a field releases both keys it presses, and shortcuts carry their editing command.
#[tokio::test]
async fn synthesized_keys_go_up_again_and_shortcuts_carry_commands() {
    let fixture = Fixture::new(&[], |_, _| None).await;
    let cleared = fixture
        .op(
            "set_value",
            json!({"target": {"kind": "point", "point": {"x": 5, "y": 5}}, "text": ""}),
        )
        .await;
    assert_eq!(cleared["kind"], "ok", "{cleared}");
    let keys: Vec<Value> = fixture
        .transport
        .sent("Input.dispatchKeyEvent")
        .into_iter()
        .map(|p| json!([p["type"], p["key"]]))
        .collect();
    assert_eq!(
        keys,
        [
            json!(["rawKeyDown", "a"]),
            json!(["keyUp", "a"]),
            json!(["rawKeyDown", "Backspace"]),
            json!(["keyUp", "Backspace"]),
        ]
    );

    for (key, modifiers, expected) in [
        ("a", json!(["meta"]), vec![json!(["selectAll"])]),
        ("A", json!(["ctrl"]), vec![json!(["selectAll"])]),
        ("z", json!(["meta", "shift"]), vec![json!(["redo"])]),
        ("a", json!([]), vec![]),
        ("a", json!(["ctrl", "alt"]), vec![]),
        ("k", json!(["ctrl"]), vec![]),
    ] {
        let fixture = Fixture::new(&[], |_, _| None).await;
        let pressed = fixture
            .op("press_key", json!({"key": key, "modifiers": modifiers}))
            .await;
        assert_eq!(pressed["kind"], "ok", "{pressed}");
        let commands: Vec<Value> = fixture
            .transport
            .sent("Input.dispatchKeyEvent")
            .into_iter()
            .filter_map(|p| p.get("commands").cloned())
            .collect();
        assert_eq!(commands, expected, "{key} {modifiers}");
    }
}

/// Chrome's "Allow access to file URLs" refusal is named on the closed-shadow and file-chooser paths too.
#[tokio::test]
async fn uploads_name_the_missing_file_access_on_every_path() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let file = root.join("a.txt");
    std::fs::write(&file, "hello").unwrap();
    let raw = 7;
    let id = super::pierce::CLOSED_SHADOW_ID_OFFSET + raw;
    for (tag, input_type, denied) in [
        ("INPUT", "file", true),
        ("BUTTON", "button", true),
        ("INPUT", "file", false),
        ("BUTTON", "button", false),
    ] {
        let browser: Arc<OnceLock<Weak<Browser>>> = Arc::default();
        let page = browser.clone();
        let fixture = Fixture::new(&[], move |method, params| match method {
            "DOM.describeNode" => Some(Ok(
                json!({"node": {"nodeName": tag, "attributes": ["type", input_type]}}),
            )),
            "DOM.getContentQuads" => Some(Ok(json!({"quads": [[0, 0, 10, 0, 10, 10, 0, 10]]}))),
            "Input.dispatchMouseEvent" if params["type"] == "mouseReleased" => {
                super::events::handle_transport_event(
                    &page.get().and_then(Weak::upgrade).expect("browser"),
                    TransportEvent::Cdp {
                        target: CdpTarget::session("sess-1"),
                        method: "Page.fileChooserOpened".to_owned(),
                        params: json!({"frameId": "main-frame-1", "backendNodeId": 9, "mode": "selectSingle"}),
                    },
                );
                None
            }
            "DOM.setFileInputFiles" => Some(Err(if denied {
                not_allowed()
            } else {
                CdpError::Closed
            })),
            _ => None,
        })
        .await;
        browser
            .set(Arc::downgrade(&fixture.handle.browser))
            .expect("set once");
        fixture
            .handle
            .with_tab(|t| t.pierced_closed_nodes.insert(raw));
        let outcome = fixture
            .op_with(
                "upload",
                json!({
                    "target": {"kind": "ref", "elementRef": {"backendNodeId": id}},
                    "files": [file.to_string_lossy()],
                }),
                std::slice::from_ref(&root),
            )
            .await;
        assert_eq!(
            fixture.transport.sent("DOM.setFileInputFiles").len(),
            1,
            "{tag}: {outcome}"
        );
        let expected = if denied {
            refusal("file_access_not_enabled")
        } else {
            json!({"kind": "unknown", "reason": "lost_channel"})
        };
        assert_eq!(outcome, expected, "{tag} denied={denied}");
    }
}

/// A host the person blocked is refused before the page is asked to fetch it.
#[tokio::test]
async fn fetch_checks_the_host_policy_before_the_page_runs() {
    let fixture = Fixture::new(&["bank.example"], |_, _| None).await;
    let outcome = fixture
        .op(
            "fetch",
            json!({"url": "https://www.bank.example/statement"}),
        )
        .await;
    assert_eq!(outcome, refusal("blocked_host"));
    assert!(fixture.transport.sent("Runtime.callFunctionOn").is_empty());
}

/// A page that does not load is a failed open. An aborted load or a download is not: the server answered, and
/// something may have come of it.
#[tokio::test]
async fn an_open_names_a_page_that_did_not_load() {
    let lost = json!({"kind": "unknown", "reason": "lost_channel"});
    let failed = json!({"kind": "unknown", "reason": "navigation_failed"});
    let url = "http://127.0.0.1:43123/app";
    for (error, download, expected) in [
        ("net::ERR_CONNECTION_REFUSED", false, &failed),
        ("net::ERR_NAME_NOT_RESOLVED", false, &failed),
        ("net::ERR_ABORTED", false, &lost),
        ("net::ERR_FAILED", true, &lost),
        (
            "net::ERR_BLOCKED_BY_CLIENT",
            false,
            &refusal("params_not_allowed"),
        ),
    ] {
        let fixture = Fixture::new(&[], move |method, _| {
            (method == "Page.navigate").then(|| {
                Ok(json!({"frameId": "main-frame-1", "errorText": error, "isDownload": download}))
            })
        })
        .await;
        let opened = super::ops_nav::open_navigate(&fixture.handle, url).await;
        assert_eq!(&opened, expected, "{error}");
        // The tab of a goto stays open, so its answer keeps saying that the outcome is unknown.
        if expected["kind"] == "unknown" {
            let went = fixture.op("navigate", json!({"url": url})).await;
            assert_eq!(went, lost, "{error}");
        }
    }
}

/// Without an open dialog there is nothing to answer, also when it closed a moment before.
#[tokio::test]
async fn answering_a_dialog_that_is_not_open_says_so() {
    const ANSWER: &str = "Page.handleJavaScriptDialog";
    let request = json!({"accept": true});
    let fixture = Fixture::new(&[], |_, _| None).await;
    let answered = fixture.op("dialog", request.clone()).await;
    assert_eq!(answered, refusal("no_open_dialog"));
    assert!(fixture.transport.sent(ANSWER).is_empty());

    let fixture = Fixture::new(&[], |method, _| {
        (method == ANSWER).then(|| {
            Err(CdpError::Protocol {
                code: -32602,
                message: "No dialog is showing".to_owned(),
            })
        })
    })
    .await;
    super::events::handle_transport_event(
        &fixture.handle.browser,
        TransportEvent::Cdp {
            target: CdpTarget::session("sess-1"),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({"type": "confirm", "message": "Sure?", "url": "https://app.example/"}),
        },
    );
    let open = || fixture.handle.with_tab(|tab| tab.dialog.is_some()).unwrap();
    assert!(open());
    let answered = fixture.op("dialog", request).await;
    assert_eq!(answered, refusal("no_open_dialog"));
    assert!(!open(), "the record of the closed dialog is dropped");
}

/// The proxy lets exactly the navigated host and port through while the navigation runs, and afterwards
/// only when it landed.
#[tokio::test]
async fn loopback_grants_follow_the_navigation() {
    let url = "http://127.0.0.1:43123/app";
    for (answer, lands) in [
        (Ok(json!({"frameId": "main-frame-1"})), true),
        (
            Ok(json!({"frameId": "main-frame-1", "errorText": "net::ERR_CONNECTION_REFUSED"})),
            false,
        ),
        (
            Ok(json!({"frameId": "main-frame-1", "errorText": "net::ERR_BLOCKED_BY_CLIENT"})),
            false,
        ),
        (Err(CdpError::Timeout), false),
        (Err(CdpError::Closed), false),
    ] {
        let context: Arc<OnceLock<Arc<Context>>> = Arc::default();
        let during = context.clone();
        let reply = answer.clone();
        let fixture = Fixture::new(&[], move |method, _| {
            (method == "Page.navigate").then(|| {
                let grants = &during.get().expect("context").grants;
                assert!(grants.allows_endpoint("127.0.0.1", 43123));
                assert!(!grants.allows_endpoint("127.0.0.1", 43124));
                reply.clone()
            })
        })
        .await;
        assert!(context.set(fixture.context.clone()).is_ok());
        fixture.op("navigate", json!({"url": url})).await;
        assert_eq!(fixture.transport.sent("Page.navigate").len(), 1);
        assert_eq!(fixture.context.grants.allows(url), lands, "{answer:?}");
        assert_eq!(
            fixture.context.grants.allows_endpoint("127.0.0.1", 43123),
            lands,
            "{answer:?}"
        );
    }
}

/// Cookies reach the masking by name: preferences and everyday values stay readable, sessions do not.
#[tokio::test]
async fn cookies_are_judged_by_name_and_value() {
    let page = "dark theme, yes 1 en-US, session zebra42horse, view 9f8e7d6c5b4a39281706";
    let fixture = Fixture::new(&[], move |method, _| match method {
        "Storage.getCookies" => Some(Ok(json!({"cookies": [
            {"name": "theme", "value": "dark"},
            {"name": "lang", "value": "en-US"},
            {"name": "seen", "value": "yes"},
            {"name": "beta", "value": "1"},
            {"name": "sid", "value": "zebra42horse"},
            {"name": "view", "value": "9f8e7d6c5b4a39281706"},
        ]}))),
        "Runtime.evaluate" => Some(Ok(json!({"result": {"value": page}}))),
        _ => None,
    })
    .await;
    let outcome = fixture
        .op("evaluate", json!({"expression": "page()"}))
        .await;
    assert_eq!(
        outcome["value"]["result"],
        "dark theme, yes 1 en-US, session [REDACTED], view [REDACTED]"
    );
    let known = ops::known_secrets(&fixture.handle).await.unwrap();
    assert_eq!(known.cookies[0], ("theme".to_owned(), "dark".to_owned()));
    assert_eq!(known.cookies.len(), 6);
    assert!(known.sensitive_values.is_empty());
}
