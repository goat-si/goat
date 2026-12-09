//! [AsideEngine] against an in-memory `aside mcp`: readiness states, one persistent session,
//! the served operations, and refusals that never move a tab.

use super::super::mcp_stdio::fake::{CLOSE, CallScript, serve, tool_text};
use super::*;
use goat2_contracts::screen_relay::ScreenRelayUrl;
use std::sync::atomic::AtomicUsize;

const KEY: &str = "goat2-local:thr_a";

enum Mode {
    NotInstalled,
    Serve {
        tools: &'static [&'static str],
        script: CallScript,
    },
}

struct FakeLauncher {
    mode: Mode,
    launches: AtomicUsize,
    calls: Mutex<Vec<Arc<AtomicUsize>>>,
}

impl FakeLauncher {
    fn new(mode: Mode) -> Arc<Self> {
        Arc::new(Self {
            mode,
            launches: AtomicUsize::new(0),
            calls: Mutex::new(Vec::new()),
        })
    }
    fn launches(&self) -> usize {
        self.launches.load(Ordering::SeqCst)
    }
    fn calls(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.load(Ordering::SeqCst))
            .sum()
    }
}

impl AsideLauncher for FakeLauncher {
    fn launch(&self) -> Result<AsideTransport, LaunchError> {
        self.launches.fetch_add(1, Ordering::SeqCst);
        match &self.mode {
            Mode::NotInstalled => Err(LaunchError::NotInstalled),
            Mode::Serve { tools, script } => {
                let (reader, writer, calls) = serve(tools, script.clone());
                self.calls.lock().unwrap().push(calls);
                Ok(AsideTransport {
                    reader,
                    writer,
                    child: None,
                })
            }
        }
    }
}

fn code(params: &Value) -> String {
    params["arguments"]["code"].as_str().unwrap_or_default().to_owned()
}

fn result(value: Value) -> Option<Value> {
    Some(tool_text(&format!("GOAT_RESULT {value}"), false))
}

/// A healthy Aside: ready, opens tabs, reads a ten-letter page, has no history to go back to.
fn healthy(params: &Value) -> Option<Value> {
    assert_eq!(params["name"], "repl");
    assert_eq!(params["arguments"]["title"], "GOAT agent tab");
    let code = code(params);
    if code.contains("ASIDE_READY") {
        return Some(tool_text("ASIDE_READY", false));
    }
    let page = json!({"url": "https://example.com/", "title": "Example"});
    if code.contains("innerText") {
        return result(json!({"url": "https://example.com/", "title": "Example", "text": "abcdefghij"}));
    }
    if code.contains("goBack") {
        return result(json!({"url": "https://example.com/", "title": "Example", "moved": false}));
    }
    if code.contains("closeTab") {
        return result(json!({}));
    }
    result(page)
}

fn make_engine(mode: Mode) -> (AsideEngine, Arc<FakeLauncher>) {
    let launcher = FakeLauncher::new(mode);
    let engine = AsideEngine::with_budget("mac", launcher.clone(), Duration::from_millis(300));
    (engine, launcher)
}

fn serving(script: fn(&Value) -> Option<Value>) -> Mode {
    Mode::Serve {
        tools: &["repl", "exec", "browser_profiles"],
        script: Arc::new(script),
    }
}

fn key() -> ScreenRelayThreadKey {
    ScreenRelayThreadKey::new(KEY).unwrap()
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn open(url: &str) -> ScreenTabRequest {
    ScreenTabRequest::Open {
        url: ScreenRelayUrl::new(url).unwrap(),
    }
}

fn on_tab(op: &str, tab: &ScreenTabRef, extra: Value) -> ScreenTabRequest {
    let mut request = json!({"op": op, "tabRef": tab});
    request.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    serde_json::from_value(request).unwrap()
}

async fn open_tab(engine: &AsideEngine) -> ScreenTabRef {
    match engine.send(&key(), open("https://example.com/"), soon()).await {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), value, ..
        }) => {
            assert_eq!(value.unwrap().as_value()["title"], "Example");
            tab
        }
        other => panic!("open: {other:?}"),
    }
}

fn refusal(sent: &TabSend) -> Option<&ScreenTabRefusalReason> {
    match sent {
        TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => Some(reason),
        _ => None,
    }
}

#[tokio::test]
async fn a_missing_cli_is_not_installed_and_is_not_rechecked_at_once() {
    let (engine, launcher) = make_engine(Mode::NotInstalled);
    let d = engine.diagnose().await;
    assert_eq!(d.state, EngineDiagnosisState::NotInstalled);
    assert_eq!(d.engine, BrowserEngine::Aside);
    assert_eq!(d.device, "mac");
    assert!(d.next_step.unwrap().starts_with("Install Aside from aside.com"));
    assert_eq!(engine.diagnose().await.state, EngineDiagnosisState::NotInstalled);
    assert_eq!(launcher.launches(), 1);
}

#[tokio::test]
async fn an_old_cli_without_the_repl_tool_asks_for_an_update() {
    let (engine, _) = make_engine(Mode::Serve { tools: &["exec"], script: Arc::new(healthy) });
    let d = engine.diagnose().await;
    assert_eq!(d.state, EngineDiagnosisState::NotInstalled);
    assert!(d.next_step.unwrap().contains("aside update"));
}

#[tokio::test]
async fn the_cli_messages_map_to_not_running_and_not_signed_in() {
    let (engine, _) = make_engine(serving(|_| {
        Some(tool_text("Error: Aside isn't running on this machine. Ask the user to open Aside, then retry the same command.", true))
    }));
    let d = engine.diagnose().await;
    assert_eq!(d.state, EngineDiagnosisState::NotRunning);
    assert!(d.next_step.unwrap().starts_with("Open Aside on this machine"));

    let (engine, _) = make_engine(serving(|_| {
        Some(tool_text("Error: Sign in first: run 'aside login' (or start Aside Browser).", true))
    }));
    let d = engine.diagnose().await;
    assert_eq!(d.state, EngineDiagnosisState::NotSignedIn);
    assert!(d.next_step.unwrap().contains("aside login"));
}

#[tokio::test]
async fn no_answer_within_the_budget_is_busy() {
    let (engine, _) = make_engine(serving(|_| None));
    let started = Instant::now();
    let d = engine.diagnose().await;
    assert_eq!(d.state, EngineDiagnosisState::Busy);
    assert!(started.elapsed() < Duration::from_secs(2), "bounded by the budget");
}

#[tokio::test]
async fn one_session_serves_the_check_and_every_tab_call() {
    let (engine, launcher) = make_engine(serving(healthy));
    assert_eq!(engine.diagnose().await.state, EngineDiagnosisState::Ready);
    let tab = open_tab(&engine).await;
    assert!(tab.tab_id.as_str().starts_with("aside-"));
    assert_eq!(tab.thread_id.as_str(), KEY);
    let status = engine.send(&key(), on_tab("status", &tab, json!({})), soon()).await;
    assert!(matches!(status, TabSend::Answered(ScreenTabOutcome::Ok { .. })));
    let nav = on_tab("navigate", &tab, json!({"url": "https://example.org/?q=\"x\""}));
    assert!(matches!(engine.send(&key(), nav, soon()).await, TabSend::Answered(ScreenTabOutcome::Ok { .. })));
    assert_eq!(engine.diagnose().await.state, EngineDiagnosisState::Ready, "kept, not rechecked");
    assert_eq!(launcher.launches(), 1, "aside mcp starts once");
    assert_eq!(launcher.calls(), 4, "probe, open, status, navigate");
}

#[tokio::test]
async fn read_page_answers_a_character_window() {
    let (engine, _) = make_engine(serving(healthy));
    let tab = open_tab(&engine).await;
    let read = on_tab("read_page", &tab, json!({"offset": 2, "maxChars": 3}));
    let TabSend::Answered(ScreenTabOutcome::Ok { value: Some(value), .. }) =
        engine.send(&key(), read, soon()).await
    else {
        panic!("read_page");
    };
    let value = value.as_value();
    assert_eq!(value["text"], "cde");
    assert_eq!(value["totalChars"], 10);
    assert_eq!(value["truncated"], true);
    assert_eq!(value["nextOffset"], 5);
    assert_eq!(value["url"], "https://example.com/");
}

#[tokio::test]
async fn unserved_operations_are_refused_without_a_call() {
    let (engine, launcher) = make_engine(serving(healthy));
    let tab = open_tab(&engine).await;
    let calls = launcher.calls();
    for request in [
        on_tab("observe", &tab, json!({})),
        on_tab("screenshot", &tab, json!({})),
        on_tab("analyze", &tab, json!({})),
    ] {
        let sent = engine.send(&key(), request, soon()).await;
        assert_eq!(refusal(&sent), Some(&ScreenTabRefusalReason::UnsupportedOp));
    }
    let list = engine.send(&key(), ScreenTabRequest::ListTabs {}, soon()).await;
    assert_eq!(refusal(&list), Some(&ScreenTabRefusalReason::UnsupportedOp));
    assert_eq!(launcher.calls(), calls);
}

#[tokio::test]
async fn history_without_an_entry_and_closed_tabs_are_refused() {
    let (engine, launcher) = make_engine(serving(healthy));
    let tab = open_tab(&engine).await;
    let back = engine
        .send(&key(), on_tab("history", &tab, json!({"direction": "back"})), soon())
        .await;
    assert_eq!(refusal(&back), Some(&ScreenTabRefusalReason::NoHistoryEntry));
    let close = engine.send(&key(), on_tab("close", &tab, json!({})), soon()).await;
    assert!(matches!(close, TabSend::Answered(ScreenTabOutcome::Ok { .. })));
    let calls = launcher.calls();
    let after = engine.send(&key(), on_tab("status", &tab, json!({})), soon()).await;
    assert_eq!(refusal(&after), Some(&ScreenTabRefusalReason::TabClosed));
    assert_eq!(launcher.calls(), calls, "a forgotten tab sends nothing");

    let other = ScreenRelayThreadKey::new("goat2-local:thr_b").unwrap();
    let tab = open_tab(&engine).await;
    let foreign = engine.send(&other, on_tab("status", &tab, json!({})), soon()).await;
    assert_eq!(refusal(&foreign), Some(&ScreenTabRefusalReason::NotOwner));
}

#[tokio::test]
async fn a_tab_the_repl_lost_is_closed() {
    let (engine, _) = make_engine(serving(|params| {
        if code(params).contains("openTab(") {
            return result(json!({"url": "https://example.com/", "title": "Example"}));
        }
        result(json!({"gone": true}))
    }));
    let tab = open_tab(&engine).await;
    let sent = engine.send(&key(), on_tab("reload", &tab, json!({})), soon()).await;
    assert_eq!(refusal(&sent), Some(&ScreenTabRefusalReason::TabClosed));
}

#[tokio::test]
async fn a_dead_session_disconnects_its_tabs_for_good() {
    let (engine, launcher) = make_engine(serving(|params| {
        let code = code(params);
        if code.contains("ASIDE_READY") {
            return Some(tool_text("ASIDE_READY", false));
        }
        if code.contains("openTab(") {
            return result(json!({"url": "https://example.com/", "title": "Example"}));
        }
        Some(json!({CLOSE: true}))
    }));
    assert_eq!(engine.diagnose().await.state, EngineDiagnosisState::Ready);
    let tab = open_tab(&engine).await;
    // The server exits during the call: the effect may have landed.
    let sent = engine.send(&key(), on_tab("reload", &tab, json!({})), soon()).await;
    assert!(matches!(sent, TabSend::NoAnswer));
    // The tab is never re-run in a new session.
    let sent = engine.send(&key(), on_tab("status", &tab, json!({})), soon()).await;
    assert_eq!(refusal(&sent), Some(&ScreenTabRefusalReason::Disconnected));
    // The ready answer was dropped: the next check starts a new server.
    assert_eq!(engine.diagnose().await.state, EngineDiagnosisState::Ready);
    assert_eq!(launcher.launches(), 2);
    let sent = engine.send(&key(), on_tab("status", &tab, json!({})), soon()).await;
    assert_eq!(refusal(&sent), Some(&ScreenTabRefusalReason::Disconnected));
}

#[tokio::test]
async fn an_unavailable_aside_refuses_an_open_and_a_page_error_may_have_landed() {
    let (engine, _) = make_engine(serving(|_| {
        Some(tool_text("Error: Aside isn't running on this machine.", true))
    }));
    let sent = engine.send(&key(), open("https://example.com/"), soon()).await;
    assert_eq!(refusal(&sent), Some(&ScreenTabRefusalReason::Unavailable));

    let (engine, _) = make_engine(serving(|_| {
        Some(tool_text("Error: page.goto: net::ERR_NAME_NOT_RESOLVED; please sign in to continue", true))
    }));
    let sent = engine.send(&key(), open("https://example.com/"), soon()).await;
    assert!(refusal(&sent).is_none());

    let (engine, _) = make_engine(serving(|_| {
        Some(tool_text("Error: page.goto: net::ERR_NAME_NOT_RESOLVED", true))
    }));
    let sent = engine.send(&key(), open("https://example.com/"), soon()).await;
    assert!(matches!(
        sent,
        TabSend::Answered(ScreenTabOutcome::Unknown { reason: ScreenTabUnknownReason::LostChannel })
    ));
}

#[test]
fn scripts_quote_urls_and_ids_as_string_literals() {
    assert_eq!(js("https://a.test/?q=\"x\"&y='z'"), "\"https://a.test/?q=\\\"x\\\"&y='z'\"");
    assert_eq!(js("</script>\n"), "\"</script>\\n\"");
    assert_eq!(
        parse_result("noise\nGOAT_RESULT {\"a\":1}\nGOAT_RESULT {\"a\":2}\n"),
        Some(json!({"a": 2}))
    );
    assert_eq!(parse_result("nothing"), None);
}

