//! Outcome contracts of the direct backend against a scripted browser: what evaluate, screenshot points,
//! uploads, fetch and loopback navigation answer, and which CDP calls they make.

use super::browser::Browser;
use super::ops;
use super::outcome::is_unknown;
use super::security_fetch_webauthn_tests::{insert_tab, make_test_browser};
use super::tab::TabHandle;
use super::transport::{CdpError, CdpTarget, CdpTransport, QUEUED, TransportEvent};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

type Reply = Option<Result<Value, CdpError>>;
type Answer = Box<dyn Fn(&Arc<Browser>, &str, &Value) -> Reply + Send + Sync>;

/// A browser that records every call and answers from a script; anything the script leaves out gets the
/// answer of an empty page without cookies or fields.
struct Scripted {
    answer: Answer,
    browser: OnceLock<Weak<Browser>>,
    calls: Mutex<Vec<(String, Value)>>,
    /// Told whenever an input waits for room.
    waits: Notify,
}

impl Scripted {
    fn sent(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let sent = calls.iter().filter(|call| call.0 == method);
        sent.map(|call| call.1.clone()).collect()
    }

    fn inputs(&self) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|c| c.0.starts_with("Input.")).count()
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
        // An input (or witness read) waits for room; only an input answers under the state lock.
        let input = method.starts_with("Input.");
        if input || params["functionDeclaration"] == super::scripts::PAGE_WITNESS_FN {
            self.waits.notify_one();
            tokio::task::yield_now().await;
        }
        let _ = QUEUED.try_with(|queued| queued.set(true));
        let call = (method.to_owned(), params.clone());
        self.calls.lock().unwrap().push(call);
        if !input {
            tokio::task::yield_now().await;
        }
        let browser = self.browser.get().and_then(Weak::upgrade);
        match browser.and_then(|browser| (self.answer)(&browser, method, &params)) {
            // A page that stands still.
            Some(Err(CdpError::Connect)) => std::future::pending().await,
            Some(answer) => return answer,
            None => {}
        }
        Ok(match method {
            "Storage.getCookies" | "Network.getCookies" => json!({"cookies": []}),
            "Page.createIsolatedWorld" => json!({"executionContextId": 9}),
            "Runtime.callFunctionOn" => match params.to_string().contains("px-captcha") {
                true => json!({"result": {"value": false}}),
                false => json!({"result": {"value": {"values": [], "complete": true}}}),
            },
            "DOMSnapshot.captureSnapshot" => json!({"strings": [], "documents": []}),
            _ => json!({}),
        })
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}

    fn says_when_queued(&self) -> bool {
        true
    }
}

struct Fixture {
    transport: Arc<Scripted>,
    handle: TabHandle,
    _events: mpsc::UnboundedSender<TransportEvent>,
}

impl Fixture {
    /// A browser that gives this answer to one method.
    async fn answering(only: &'static str, reply: Result<Value, CdpError>) -> Self {
        Self::new(move |_, method, _| (method == only).then(|| reply.clone())).await
    }

    async fn new(
        answer: impl Fn(&Arc<Browser>, &str, &Value) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let transport = Arc::new(Scripted {
            answer: Box::new(answer),
            browser: OnceLock::new(),
            calls: Mutex::default(),
            waits: Notify::new(),
        });
        let blocked = vec!["bank.example".to_owned()];
        let (browser, context, events) = make_test_browser(transport.clone(), blocked).await;
        insert_tab(&browser, &context, "https://app.example/");
        transport.browser.set(Arc::downgrade(&browser)).unwrap();
        let [tab_id, session_id, request_id] = ["tab-1", "sess-1", "req-1"].map(str::to_owned);
        let handle = TabHandle {
            browser,
            tab_id,
            session_id,
            external_tab_id: None,
            request_id,
            deadline: Instant::now() + Duration::from_secs(10),
            frame: None,
        };
        Self {
            transport,
            handle,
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

fn emit(browser: &Arc<Browser>, method: &str, params: Value) {
    let event = TransportEvent::Cdp {
        target: CdpTarget::session("sess-1"),
        method: method.to_owned(),
        params,
    };
    super::events::handle_transport_event(browser, event);
}

/// A refusal of the Chrome extension, as the bridge hands it on.
fn extension_refusal(message: &str) -> CdpError {
    let (code, message) = (-32000, message.to_owned());
    CdpError::Protocol { code, message }
}

/// An expression that never parsed is refused; one that threw while it ran is evaluation_failed with an
/// honest "may have acted", does not latch the tab, and is never a lost channel.
#[tokio::test]
async fn evaluate_names_a_failed_expression_and_says_whether_it_ran() {
    let threw = json!({"kind": "unknown", "reason": "evaluation_failed"});
    let syntax = json!({"className": "SyntaxError"});
    // The frames as the description of an error shows them while the console is off.
    let shown = json!({"className": "SyntaxError", "description": "SyntaxError: bad\n    at <anonymous>:1:7"});
    let uncaught = |exception: &Value| json!({"text": "Uncaught", "exception": exception});
    let mut ran = uncaught(&syntax);
    ran["stackTrace"] = json!({"callFrames": [{"functionName": "parse"}]});
    let promise = json!({"text": "Uncaught (in promise)", "exception": syntax});
    for (details, expected) in [
        (uncaught(&syntax), refusal("evaluation_failed")),
        (ran, threw.clone()),
        (promise, threw.clone()),
        (uncaught(&shown), threw.clone()),
        (uncaught(&json!({"className": "TypeError"})), threw.clone()),
        (json!({"text": "Uncaught"}), threw.clone()),
    ] {
        for page_hides_frames in [false, true] {
            let answer = details.clone();
            let fixture = Fixture::new(move |_, method, params| {
                (method == "Runtime.evaluate").then(|| {
                    // Every other expression is the host's own question whether errors here show frames.
                    if params["expression"] != "go()" {
                        assert_eq!(params["throwOnSideEffect"], true);
                        return Ok(json!({"result": {"value": !page_hides_frames}}));
                    }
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
    let thrown = json!({"result": {}, "exceptionDetails": uncaught(&syntax)});
    let mut extension = Fixture::answering("Runtime.evaluate", Ok(thrown)).await;
    extension.handle.external_tab_id = Some(42);
    let evaluate = async |f: &Fixture| f.op("evaluate", json!({"expression": "go()"})).await;
    assert_eq!(evaluate(&extension).await, threw);

    let lost = Fixture::answering("Runtime.evaluate", Err(CdpError::Closed)).await;
    let outcome = evaluate(&lost).await;
    assert_eq!(outcome["reason"], "lost_channel");
    assert!(is_unknown(&outcome));
}

/// Whether a CAPTCHA shows is not known then, so nothing that could act on the page goes out.
#[tokio::test]
async fn a_page_that_cannot_be_looked_at_gets_no_input() {
    for (reply, reason) in [
        (Err(CdpError::Timeout), "expired"),
        (Ok(json!({"result": {}})), "unavailable"),
    ] {
        let fixture = Fixture::answering("Runtime.callFunctionOn", reply).await;
        for op in ["click", "press_key", "evaluate"] {
            for args in [json!({}), json!({"emulation": {"reset": true}})] {
                assert_eq!(fixture.op(op, args).await, refusal(reason), "{op}");
            }
        }
        assert_eq!(fixture.transport.inputs(), 0);
        assert!(fixture.transport.sent("Runtime.evaluate").is_empty());
    }
}

/// An op waits for the page more than once before it acts, and its input for room in the queue to Chrome. Another
/// document that takes over meanwhile gets nothing at all.
#[tokio::test]
async fn a_document_that_takes_over_before_an_op_acts_gets_nothing() {
    use super::scripts::{CHALLENGE_PROBE_FN, PAGE_WITNESS_FN};
    let key = json!({"key": "Enter", "modifiers": ["shift"]});
    let point = json!({"target": {"kind": "point", "point": {"x": 5, "y": 5}}});
    let root = std::fs::canonicalize(env!("CARGO_MANIFEST_DIR")).unwrap();
    let element = json!({"target": {"kind": "ref", "elementRef": {"backendNodeId": 7}}, "text": "a", "label": "a", "files": [root.join("Cargo.toml")]});
    let named = [
        (CHALLENGE_PROBE_FN, "press_key", &key, "unpainted_tab"),
        (CHALLENGE_PROBE_FN, "upload", &element, "unpainted_tab"),
        (PAGE_WITNESS_FN, "press_key", &key, "unpainted_tab"),
        (PAGE_WITNESS_FN, "click", &point, "unpainted_tab"),
        ("", "press_key", &key, "unpainted_tab"),
        ("before_witness", "press_key", &key, "unpainted_tab"),
    ];
    // What these answer depends on where they stop.
    let others = ["select", "select_text", "set_value", "paste", "upload"];
    let others = others.map(|op| (PAGE_WITNESS_FN, op, &element, ""));
    for (read, op, args, reason) in named.into_iter().chain(others) {
        let fixture = Fixture::new(move |browser, _, params| {
            if params["functionDeclaration"] == read {
                browser.with_tab("tab-1", |t| t.invalidate_document());
                browser.with_tab("tab-1", |t| t.paint_state.mark_painted());
            }
            None
        })
        .await;
        let page = async {
            if read.is_empty() || read == "before_witness" {
                fixture.transport.waits.notified().await;
                if read.is_empty() {
                    fixture.transport.waits.notified().await;
                }
                fixture.handle.with_tab(|t| t.invalidate_document());
            }
        };
        let roots = [root.clone()];
        // Polled in this order, so the page changes before a waiting call is tried again.
        let ((), outcome) = futures_util::join!(page, fixture.op_with(op, args.clone(), &roots));
        assert!(outcome == refusal(reason) || reason.is_empty(), "{outcome}");
        assert_ne!(outcome["kind"], "ok", "{op}");
        assert_eq!(fixture.transport.inputs(), 0, "{op}");
        let all = fixture.transport.calls.lock().unwrap();
        if read == "before_witness" {
            assert!(
                !all.iter()
                    .any(|c| c.1["functionDeclaration"] == PAGE_WITNESS_FN)
            );
        } else {
            let look = all.iter().position(|c| c.1["functionDeclaration"] == read);
            assert_eq!(look, (!read.is_empty()).then(|| all.len() - 1), "{op}");
        }
    }
    // A child frame whose loader moves while an input waits for room gets nothing.
    let mut child = Fixture::new(|_, _, _| None).await;
    let role = super::browser::SessionRole::Child {
        tab: Some("tab-1".into()),
        context: None,
        worker_url: None,
    };
    {
        let mut s = child.handle.browser.state.lock().unwrap();
        s.sessions.insert("fs".into(), role);
        s.frames
            .loader
            .insert("f1".into(), ("fs".into(), "L1".into()));
    }
    let scope = super::tab::FrameScope {
        session_id: "fs".into(),
        frame_id: "f1".into(),
        loader_id: "L1".into(),
        card_gateway: false,
    };
    child.handle.frame = Some(scope);
    let swap = async {
        child.transport.waits.notified().await;
        let mut s = child.handle.browser.state.lock().unwrap();
        s.frames
            .loader
            .insert("f1".into(), ("fs".into(), "L2".into()));
    };
    let send = child
        .handle
        .cdp_raw("Input.dispatchKeyEvent", key, child.handle.deadline);
    assert!(futures_util::join!(swap, send).1.is_err() && child.transport.inputs() == 0);
}

/// Another session may show another page. An input whose session is gone is not sent again, and one that follows a read
/// that lost its session is not sent at all. The page is compared and the input queued without a gap for an event.
#[tokio::test]
async fn an_input_does_not_follow_the_tab_to_a_new_session() {
    let lost_err = || Some(Err(extension_refusal("Session with given id not found.")));
    let attach = || Some(Ok(json!({"sessionId": "sess-2"})));
    for (op, lost, sent, reason) in [
        ("press_key", "Input.dispatchKeyEvent", 1, "lost_channel"),
        ("scroll", "Page.getLayoutMetrics", 0, "unpainted_tab"),
    ] {
        let fixture = Fixture::new(move |b, m, _| match m {
            "Target.attachToTarget" => attach(),
            _ if m == lost => {
                assert_eq!(b.state.try_lock().is_err(), m.starts_with("Input."));
                lost_err()
            }
            _ => None,
        })
        .await;
        let out = fixture.op(op, json!({"key": "Enter", "deltaY": 9})).await;
        assert_eq!(
            (out["reason"].as_str(), fixture.transport.inputs()),
            (Some(reason), sent),
            "{op}"
        );
    }
    // Non-admitted input (e.g. live view) still retries on a newly attached session.
    let tries = std::sync::atomic::AtomicUsize::new(0);
    let live = Fixture::new(move |_, m, _| match m {
        "Target.attachToTarget" => attach(),
        "Input.dispatchKeyEvent"
            if tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 =>
        {
            lost_err()
        }
        _ => None,
    })
    .await;
    let sent = live
        .handle
        .cdp_raw("Input.dispatchKeyEvent", json!({}), live.handle.deadline)
        .await;
    assert!(sent.is_ok() && live.transport.inputs() == 2);
}

/// A screenshot pixel without a screenshot of the current page is refused before any input is sent.
#[tokio::test]
async fn screenshot_points_without_a_screenshot_are_stale() {
    let fixture = Fixture::new(|_, _, _| None).await;
    let shot =
        json!({"kind": "point", "point": {"x": 40, "y": 20, "coordinateSpace": "screenshot"}});
    let css = json!({"kind": "point", "point": {"x": 1, "y": 1}});
    let path = json!([css["point"], shot["point"]]);
    for (op, request) in [
        ("click", json!({"target": shot})),
        ("click", json!({"target": shot, "timeoutMs": 200})),
        ("hover", json!({"target": shot})),
        ("scroll", json!({"target": shot, "deltaY": 10})),
        ("type_text", json!({"target": shot, "text": "a"})),
        ("set_value", json!({"target": shot, "text": "a"})),
        ("drag", json!({"from": shot, "to": css})),
        ("drag", json!({"from": css, "to": shot})),
        ("drag", json!({"path": path})),
        ("verify_state", json!({"condition": {"target": shot}})),
        ("wait_for", json!({"condition": {"target": shot}})),
    ] {
        let pointed = fixture.op(op, request.clone()).await;
        assert_eq!(pointed, refusal("stale_reference"), "{op} {request}");
    }
    assert_eq!(fixture.transport.inputs(), 0);

    // With a current screenshot the same pixel is clicked at its CSS position.
    let handle = &fixture.handle;
    handle.with_tab(|t| t.screenshot_scale = Some((0.5, 0.5, 0.0, 0.0)));
    let clicked = fixture.op("click", json!({"target": shot})).await;
    assert_eq!(clicked["kind"], "ok", "{clicked}");
    let mut pressed = fixture.transport.sent("Input.dispatchMouseEvent");
    pressed.retain(|p| p["type"] == "mousePressed");
    let at: Vec<_> = pressed.iter().map(|p| json!([p["x"], p["y"]])).collect();
    assert_eq!(at, [json!([20.0, 10.0])]);
}

/// Clearing a field releases both keys it presses, and shortcuts carry their editing command.
#[tokio::test]
async fn synthesized_keys_go_up_again_and_shortcuts_carry_commands() {
    let fixture = Fixture::new(|_, _, _| None).await;
    let request = json!({"target": {"kind": "point", "point": {"x": 5, "y": 5}}, "text": ""});
    let cleared = fixture.op("set_value", request).await;
    assert_eq!(cleared["kind"], "ok", "{cleared}");
    let key_events = |f: &Fixture| f.transport.sent("Input.dispatchKeyEvent").into_iter();
    let keys = key_events(&fixture).map(|p| format!("{} {}", p["type"], p["key"]).replace('"', ""));
    let expected = "rawKeyDown a, keyUp a, rawKeyDown Backspace, keyUp Backspace";
    assert_eq!(keys.collect::<Vec<_>>().join(", "), expected);

    for (key, modifiers, expected) in [
        ("a", json!(["meta"]), vec![json!(["selectAll"])]),
        ("A", json!(["ctrl"]), vec![json!(["selectAll"])]),
        ("z", json!(["meta", "shift"]), vec![json!(["redo"])]),
        ("a", json!([]), vec![]),
        ("a", json!(["ctrl", "alt"]), vec![]),
        ("k", json!(["ctrl"]), vec![]),
    ] {
        let fixture = Fixture::new(|_, _, _| None).await;
        let request = json!({"key": key, "modifiers": modifiers});
        let pressed = fixture.op("press_key", request).await;
        assert_eq!(pressed["kind"], "ok", "{pressed}");
        let commands = key_events(&fixture).filter_map(|p| p.get("commands").cloned());
        let commands: Vec<Value> = commands.collect();
        assert_eq!(commands, expected, "{key} {modifiers}");
    }
}

/// Files Chrome refuses to take by path reach the input in parts. What stops them says whether they may be attached.
#[tokio::test]
async fn uploads_without_file_access_go_in_parts() {
    const PART: usize = super::ops_upload::PART_BYTES;
    const NO_ACCESS: &str = "file_access_not_enabled";
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let file = root.join("a.txt");
    let secret = "sensitive_surface: Typing or filling secret fields requires the person.";
    let payment = "sensitive_surface: Payment and checkout actions require the person.";
    let yielded = "user_in_control: Tab 1 is under user control";
    // What happens, the size, the parts sent, and the answer for an input and for a button that opens one.
    for (event, size, sent, on_input, on_button) in [
        ("", 5, 1, "ok", "ok"),
        ("", 2 * PART + 1, 3, "ok", "ok"),
        ("lost by path", 5, 0, "lost_channel", "lost_channel"),
        ("lost", 5, 1, "lost_channel", "lost_channel"),
        ("lost", PART + 1, 1, "unavailable", "lost_channel"),
        ("changed", PART + 1, 1, "field_mismatch", "lost_channel"),
        ("navigated", 5, 0, "field_mismatch", "field_mismatch"),
        ("taken before", 5, 0, "user_in_control", "lost_channel"),
        ("taken", PART + 1, 1, "user_in_control", "lost_channel"),
        ("dialog", PART + 1, 1, "unavailable", "lost_channel"),
        (yielded, PART + 1, 1, "user_in_control", "lost_channel"),
        (payment, 5, 1, "unavailable", "lost_channel"),
        (secret, 5, 1, NO_ACCESS, NO_ACCESS),
        ("", 32 * 1024 * 1024 + 1, 0, NO_ACCESS, NO_ACCESS),
    ] {
        let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        std::fs::write(&file, &bytes).unwrap();
        // The first input is an ordinary one. The other two targets sit in a closed shadow root.
        let shadow = super::pierce::CLOSED_SHADOW_ID_OFFSET + 7;
        for (tag, kind, id, expected) in [
            ("INPUT", "file", 7, on_input),
            ("INPUT", "file", shadow, on_input),
            ("BUTTON", "button", shadow, on_button),
        ] {
            if id == 7 && event == "navigated" {
                continue; // Its object goes with the document.
            }
            let fixture = Fixture::new(move |browser, method, params| {
                let take = |browser: &Browser| browser.with_tab("tab-1", |t| t.mark_user_in_control("trusted_click"));
                Some(Ok(match method {
                    "DOM.describeNode" => json!({"node": {"nodeName": tag, "attributes": ["type", kind]}}),
                    "DOM.getContentQuads" => json!({"quads": [[0, 0, 10, 0, 10, 10, 0, 10]]}),
                    "Input.dispatchMouseEvent" if params["type"] == "mouseReleased" => {
                        emit(browser, "Page.fileChooserOpened", json!({"frameId": "main-frame-1", "backendNodeId": 9, "mode": "selectSingle"}));
                        json!({})
                    }
                    "DOM.setFileInputFiles" if event == "lost by path" => return Some(Err(CdpError::Closed)),
                    "DOM.setFileInputFiles" => return Some(Err(extension_refusal("file_access_not_enabled: Chrome denied local file access"))),
                    "DOM.resolveNode" => {
                        match event {
                            "navigated" => emit(browser, "Page.frameNavigated", json!({"frame": {"id": "main-frame-1", "loaderId": "next", "url": "https://app.example/"}})),
                            "taken before" => drop(take(browser)),
                            _ => {}
                        }
                        json!({"object": {"objectId": "input"}})
                    }
                    "Runtime.callFunctionOn" if params["functionDeclaration"] == super::scripts::FILE_INPUT_BY_ID_FN => {
                        let _ = (event == "taken before").then(|| take(browser));
                        json!({"result": {"subtype": "node", "objectId": "input"}})
                    }
                    "Runtime.callFunctionOn" if params["objectId"] == "input" => {
                        let part = &params["arguments"][0]["value"];
                        // The page stands still, and what happened reaches the host after the part went out.
                        let later = browser.clone();
                        match event {
                            "taken" => drop(tokio::spawn(async move { take(&later) })),
                            "dialog" => drop(tokio::spawn(async move { emit(&later, "Page.javascriptDialogOpening", json!({"type": "prompt", "message": "Name?", "url": "https://app.example/"})) })),
                            "lost" => return Some(Err(CdpError::Closed)),
                            _ if event.contains(':') => return Some(Err(extension_refusal(event))),
                            "changed" => return Some(Ok(json!({"result": {"value": "field_mismatch"}}))),
                            _ if part["seq"].as_u64().unwrap() + 1 == part["total"] => return Some(Ok(json!({"result": {"value": "attached"}}))),
                            _ => return Some(Ok(json!({"result": {"value": "held"}}))),
                        }
                        return Some(Err(CdpError::Connect));
                    }
                    _ => return None,
                }))
            })
            .await;
            let handle = &fixture.handle;
            handle.with_tab(|t| t.pierced_closed_nodes.insert(7));
            let target = json!({"kind": "ref", "elementRef": {"backendNodeId": id}});
            let request = json!({"target": target, "files": [file.to_string_lossy()]});
            let roots = std::slice::from_ref(&root);
            let outcome = fixture.op_with("upload", request, roots).await;
            let answer = outcome.get("reason").unwrap_or(&outcome["kind"]);
            assert_eq!(answer, expected, "{event} {size} {tag} {id}");
            let mut parts = fixture.transport.sent("Runtime.callFunctionOn");
            parts.retain(|call| call["objectId"] == "input");
            assert_eq!(parts.len(), sent, "{event} {size} {tag} {id}");
            let calls = fixture.transport.calls.lock().unwrap();
            let last = calls.iter().rfind(|c| c.1["objectId"] == "input");
            assert!(last.is_none_or(|call| call.0 == "Runtime.releaseObject"));
            let mut received = Vec::new();
            for (seq, call) in parts.iter().enumerate() {
                let part = &call["arguments"][0]["value"];
                let first = (seq == 0).then_some(json!(["a.txt", "text/plain"]));
                let named = part
                    .get("fileName")
                    .map(|name| json!([name, part["mimeType"]]));
                assert_eq!(named, first);
                let upload = &parts[0]["arguments"][0]["value"]["uploadId"];
                assert_eq!((&part["seq"], &part["uploadId"]), (&json!(seq), upload));
                let chunk = part["chunkBase64"].as_str().unwrap();
                received.extend(STANDARD.decode(chunk).unwrap());
            }
            assert!(expected != "ok" || received == bytes, "{size} {tag}");
        }
    }
}

/// A host the person blocked is refused before the page is asked to fetch it.
#[tokio::test]
async fn fetch_checks_the_host_policy_before_the_page_runs() {
    let fixture = Fixture::new(|_, _, _| None).await;
    let request = json!({"url": "https://www.bank.example/statement"});
    let outcome = fixture.op("fetch", request).await;
    assert_eq!(outcome, refusal("blocked_host"));
    assert!(fixture.transport.sent("Runtime.callFunctionOn").is_empty());
}

/// A page that does not load is a failed open. An aborted load or a download is not: the server answered, and
/// something may have come of it.
#[tokio::test]
async fn an_open_names_a_page_that_did_not_load() {
    let unknown = |reason| json!({"kind": "unknown", "reason": reason});
    let (lost, failed) = (unknown("lost_channel"), unknown("navigation_failed"));
    let url = "http://127.0.0.1:43123/app";
    let blocked = refusal("params_not_allowed");
    for (error, download, expected) in [
        ("net::ERR_CONNECTION_REFUSED", false, &failed),
        ("net::ERR_NAME_NOT_RESOLVED", false, &failed),
        ("net::ERR_ABORTED", false, &lost),
        ("net::ERR_FAILED", true, &lost),
        ("net::ERR_BLOCKED_BY_CLIENT", false, &blocked),
    ] {
        let answer = json!({"frameId": "main-frame-1", "errorText": error, "isDownload": download});
        let fixture = Fixture::answering("Page.navigate", Ok(answer)).await;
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
    let fixture = Fixture::new(|_, _, _| None).await;
    let answered = fixture.op("dialog", request.clone()).await;
    assert_eq!(answered, refusal("no_open_dialog"));
    assert!(fixture.transport.sent(ANSWER).is_empty());

    let (code, message) = (-32602, "No dialog is showing".to_owned());
    let fixture = Fixture::answering(ANSWER, Err(CdpError::Protocol { code, message })).await;
    let shown = json!({"type": "confirm", "message": "Sure?", "url": "https://app.example/"});
    emit(
        &fixture.handle.browser,
        "Page.javascriptDialogOpening",
        shown,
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
    let (url, host) = ("http://127.0.0.1:43123/app", "127.0.0.1");
    let failed = |error| Ok(json!({"frameId": "main-frame-1", "errorText": error}));
    for (answer, lands) in [
        (Ok(json!({"frameId": "main-frame-1"})), true),
        (failed("net::ERR_CONNECTION_REFUSED"), false),
        (failed("net::ERR_BLOCKED_BY_CLIENT"), false),
        (Err(CdpError::Timeout), false),
        (Err(CdpError::Closed), false),
    ] {
        let reply = answer.clone();
        let context = |browser: &Browser| browser.with_tab("tab-1", |t| t.context.clone()).unwrap();
        let fixture = Fixture::new(move |browser, method, _| {
            (method == "Page.navigate").then(|| {
                let grants = &context(browser).grants;
                assert!(grants.allows_endpoint(host, 43123));
                assert!(!grants.allows_endpoint(host, 43124));
                reply.clone()
            })
        })
        .await;
        fixture.op("navigate", json!({"url": url})).await;
        assert_eq!(fixture.transport.sent("Page.navigate").len(), 1);
        let grants = &context(&fixture.handle.browser).grants;
        assert_eq!(grants.allows(url), lands, "{answer:?}");
        assert_eq!(grants.allows_endpoint(host, 43123), lands, "{answer:?}");
    }
}

/// Cookies reach the masking by name: preferences and everyday values stay readable, sessions do not.
#[tokio::test]
async fn cookies_are_judged_by_name_and_value() {
    let page = "dark theme, yes 1 en-US, session zebra42horse, view 9f8e7d6c5b4a39281706";
    let cookies =
        "theme=dark lang=en-US seen=yes beta=1 sid=zebra42horse view=9f8e7d6c5b4a39281706";
    let cookies = cookies
        .split(' ')
        .map(|cookie| cookie.split_once('=').unwrap());
    let cookies: Vec<Value> = cookies
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect();
    let fixture = Fixture::new(move |_, method, _| match method {
        "Storage.getCookies" => Some(Ok(json!({"cookies": cookies}))),
        "Runtime.evaluate" => Some(Ok(json!({"result": {"value": page}}))),
        _ => None,
    })
    .await;
    let request = json!({"expression": "page()"});
    let outcome = fixture.op("evaluate", request).await;
    let masked = "dark theme, yes 1 en-US, session [REDACTED], view [REDACTED]";
    assert_eq!(outcome["value"]["result"], masked);
    let known = ops::known_secrets(&fixture.handle).await.unwrap();
    assert_eq!(known.cookies[0], ("theme".to_owned(), "dark".to_owned()));
    assert_eq!(known.cookies.len(), 6);
    assert!(known.sensitive_values.is_empty());
}

#[tokio::test]
async fn captcha_done_rechecks_attached_chrome_after_the_read() {
    use super::{ops::observe_tests::page_answer, tab::Controller};
    use crate::screen::{engines::*, handoff_lease::*, relay::*};
    use crate::screen::{headless_browser::FallbackTabPort, live_frames::BrowserLiveFramesHub};
    use goat2_contracts::{BrowserEngine::*, screen_relay::*, *};
    struct Engine(BrowserEngine, Arc<Fixture>);
    #[async_trait]
    impl ExternalTabEngine for Engine {
        fn engine(&self) -> BrowserEngine {
            self.0.clone()
        }
        fn tab_profile(&self, _: &str) -> Option<String> {
            Some("work".into())
        }
        async fn diagnose(&self) -> EngineDiagnosis {
            let ready = json!({"engine": self.0, "device": "", "state": "ready", "checkedAt": ""});
            serde_json::from_value(ready).unwrap()
        }
        async fn send(
            &self,
            _: &ScreenRelayThreadKey,
            req: ScreenTabRequest,
            _: Instant,
        ) -> TabSend {
            let handle = &self.1.handle;
            let value = if matches!(req, ScreenTabRequest::Observe { .. }) {
                ops::dispatch(handle, "observe", &Map::new(), &[]).await
            } else {
                assert!(matches!(req, ScreenTabRequest::ClaimExternalTab { .. }));
                json!({"kind":"ok","tabRef":handle.with_tab(|t| t.tab_ref()).unwrap()})
            };
            TabSend::Answered(serde_json::from_value(value).unwrap())
        }
    }
    let fx = Fixture::new(|_, m, p| page_answer(m, p, "https://app.example/", &json!([])));
    let fx = Arc::new(fx.await);
    let handle = &fx.handle;
    let relay = Arc::new(TabRelay::new());
    relay.set_environment("env".into());
    let thread = ThreadId::new("t");
    let tab = handle.with_tab(|t| {
        t.thread_key = relay.thread_key(&thread).unwrap().as_str().into();
        t.external_tab_id = Some(7);
        t.controller = Controller::Human;
        t.tab_ref()
    });
    let tab: ScreenTabRef = serde_json::from_value(tab.unwrap()).unwrap();
    let builtin = Arc::new(FallbackTabPort::new(relay.clone(), None));
    let frames = BrowserLiveFramesHub::from_tabs(builtin.clone());
    let claim = async |engine: BrowserEngine| {
        let cli: Arc<dyn ExternalTabEngine> = Arc::new(Engine(engine.clone(), fx.clone()));
        let port = RoutingTabPort::new(builtin.clone(), vec![cli], EngineSelection::Auto, "test");
        let port = Arc::new(port);
        port.set_chrome_authorizer(Arc::new(chrome_authorizer::TestChromeAuthorizer));
        let req = json!({"op":"claim_external_tab","engine":engine,"tabId":"7","profile":"work"});
        let req = serde_json::from_value(req).unwrap();
        let claimed = port.send(&thread, req, handle.deadline).await;
        let ok = matches!(claimed, TabSend::Answered(ScreenTabOutcome::Ok { .. }));
        assert!(ok);
        let held = scope(&port, &thread, ("run", "cell"), async { hold(&tab, true) }).await;
        assert_eq!(held, engine == Chrome);
        port
    };
    let cards = |port: &Arc<RoutingTabPort>| port.handoffs.pending(&thread, "cell");
    for cli in [Aside, Ego] {
        assert!(cards(&claim(cli).await).is_empty());
    }
    let port = claim(Chrome).await;
    let request = cards(&port).pop().unwrap().request;
    let done = || port.verify_accept(&thread, &request, true, &relay, &frames);
    let check = |p: &str| port.checked(&thread, &request, Some(p), &relay, &frames);
    let owes = |look| handle.with_tab(|t| std::mem::replace(&mut t.needs_fresh_observe, look));
    owes(true);
    assert!(check(&done().await.unwrap().proof()).is_ok());
    assert_eq!(owes(false), Some(true));
    let pass = done().await.unwrap();
    handle.with_tab(|t| t.invalidate_document());
    assert!(check(&pass.proof()).is_err());
    drop(pass);
    let pass = done().await.unwrap();
    let on = |event| super::events::handle_transport_event(&handle.browser, event);
    on(TransportEvent::HumanYield {
        external_tab_id: 7,
        reason: "human".into(),
    });
    let takeover = check(&pass.proof()).is_err();
    drop(pass);
    on(TransportEvent::HumanResume { external_tab_id: 7 });
    let pass = done().await.unwrap();
    on(TransportEvent::TabRemoved { external_tab_id: 7 });
    assert_eq!((takeover, check(&pass.proof()).is_err()), (true, true));
}
