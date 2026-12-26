//! `live_view_close_tab`: the person closes a host-served Browser tab (desktop remote browser panel,
//! hosted web, phone). The host closes the real tab in the browser that holds it, ends live control
//! of it, and every subscribed client hears the closed owner record; a refusal leaves the tab open.

use super::*;
use crate::screen::headless_browser::FallbackTabPort;
use crate::screen::live_frames::BrowserLiveFramesHub;
use crate::screen::relay::{RelaySink, TabPort, TabSend, WriteGate};
use goat2_contracts::screen_relay::{
    ScreenRelayEpoch, ScreenRelayRequestId, ScreenRelayThreadKey, ScreenRelayValue,
    ScreenTabController, ScreenTabEventKind, ScreenTabOutcome, ScreenTabRef,
    ScreenTabRefusalReason, ScreenTabRequest, ScreenTabReset,
};
use std::sync::OnceLock;

/// What the scripted desktop does with a Close.
#[derive(Clone, Copy)]
enum OnClose {
    /// As the desktop's AutomationPorts: the closed state event, then the answer.
    Close,
    /// The person at the desktop holds the tab.
    RefuseUserInControl,
}

struct Desktop {
    seq: u64,
    open: Arc<std::sync::Mutex<Vec<String>>>,
    sent: Arc<std::sync::Mutex<Vec<ScreenTabRequest>>>,
}

fn ok(value: Value) -> ScreenTabOutcome {
    ScreenTabOutcome::Ok {
        tab_ref: None,
        value: ScreenRelayValue::new(value),
        receipt: None,
        truncated: false,
    }
}

/// The desktop's runtime id of a bare tab id of thread "env:t" (AutomationPortsContract.ts runtimeTabIdFor):
/// the relay names tabs by it, while the agent's cells and the panel use the bare id.
fn runtime_id(tab: &str) -> String {
    format!(r#"["env","t",null,"{tab}"]"#)
}

fn tab_ref(tab: &str) -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new("env:t"),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(runtime_id(tab)).unwrap(),
        generation: 1,
    }
}

/// Attaches a scripted desktop holding agent tabs `tabs` of thread "t", and a browser live view
/// over the host's relay (as host_open builds it), to the fake host.
fn attach_desktop(
    host: &Arc<Fake>,
    tabs: &[&str],
    on_close: OnClose,
) -> (Desktop, Arc<FallbackTabPort>) {
    let relay = host.screen_relay.clone();
    relay.set_environment("env".into());
    let open: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(
        tabs.iter().map(|t| runtime_id(t)).collect(),
    ));
    let sent: Arc<std::sync::Mutex<Vec<ScreenTabRequest>>> = Arc::default();
    let seq_cell = Arc::new(OnceLock::<u64>::new());
    let weak = Arc::downgrade(&relay);
    let (open_for_sink, sent_for_sink, seq_for_sink) =
        (open.clone(), sent.clone(), seq_cell.clone());
    let sink: RelaySink = Arc::new(move |frame, gate: WriteGate| {
        let (open, sent, weak, seq) = (
            open_for_sink.clone(),
            sent_for_sink.clone(),
            weak.clone(),
            seq_for_sink.clone(),
        );
        tokio::spawn(async move {
            let mut frame = frame;
            if gate.admit(&mut frame).is_none() {
                return;
            }
            let HostFrame::ScreenTabRequest {
                id,
                thread_key,
                request,
                ..
            } = frame
            else {
                return;
            };
            sent.lock().unwrap().push(request.clone());
            let (Some(relay), Some(seq)) = (weak.upgrade(), seq.get().copied()) else {
                return;
            };
            let id: ScreenRelayRequestId = id;
            let outcome = match (&request, on_close) {
                (ScreenTabRequest::Close { tab_ref, .. }, OnClose::Close) => {
                    open.lock()
                        .unwrap()
                        .retain(|t| t != tab_ref.tab_id.as_str());
                    assert!(relay.event_with_controller(
                        seq,
                        &thread_key,
                        tab_ref,
                        &ScreenTabEventKind::State,
                        Some(&ScreenTabReset::Closed),
                        Some(&ScreenTabController::Agent),
                    ));
                    ok(json!({}))
                }
                (ScreenTabRequest::Close { .. }, OnClose::RefuseUserInControl) => {
                    ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::UserInControl,
                        receipt: None,
                        diagnostic: None,
                    }
                }
                (ScreenTabRequest::ListTabs {}, _) => {
                    let tabs: Vec<Value> = open
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|t| json!({"tabId": t}))
                        .collect();
                    ok(json!({"tabs": tabs}))
                }
                _ => ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::UnsupportedOp,
                    receipt: None,
                    diagnostic: None,
                },
            };
            relay.reply(seq, &id, outcome);
        });
        true
    });
    let seq = relay.attach(
        ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
        sink,
    );
    seq_cell.set(seq).unwrap();
    let key = ScreenRelayThreadKey::new("env:t").unwrap();
    for tab in tabs {
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab_ref(tab),
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent),
        ));
    }
    let port = Arc::new(FallbackTabPort::new(relay, None));
    *host.browser_preview_frames.lock().unwrap() =
        Some(BrowserLiveFramesHub::from_tabs(port.clone()));
    (Desktop { seq, open, sent }, port)
}

/// Subscribes to thread "t" and returns the live owner records of its replay, by tab id.
async fn subscribe_owners(ws: &mut Socket) -> HashMap<String, Value> {
    write(
        ws,
        json!({"type":"subscribe_thread", "subId":"s", "threadId":"t"}),
    )
    .await;
    let mut owners = HashMap::new();
    loop {
        let frame = read(ws).await;
        if frame["type"] == "browser_tab_owner" {
            owners.insert(frame["tabId"].as_str().unwrap().to_owned(), frame);
        } else if frame["type"] == "browser_tab_owners_caught_up" {
            return owners;
        }
    }
}

async fn close_tab(ws: &mut Socket, req: &str, tab: &str) -> Value {
    write(
        ws,
        json!({"type":"live_view_close_tab", "reqId": req, "clientRequestId": format!("c-{req}"), "threadId":"t", "tabId": tab}),
    )
    .await;
    read_until(ws, |frame| {
        frame["type"] == "command_result" && frame["reqId"] == req
    })
    .await
}

async fn desktop_tabs(port: &FallbackTabPort) -> Vec<String> {
    let listed = TabPort::send(
        port,
        &ThreadId::from("t"),
        ScreenTabRequest::ListTabs {},
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await;
    let TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) = listed else {
        panic!("list_tabs answered {listed:?}");
    };
    value.map(|v| v.as_value().clone()).unwrap_or_default()["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["tabId"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn closing_a_browser_tab_closes_it_on_the_desktop_and_tells_every_client() {
    let (_dir, host, url) = setup().await;
    let (desktop, port) = attach_desktop(&host, &["tab-a", "tab-b"], OnClose::Close);
    let mut observer = connect(&url).await;
    let replay = subscribe_owners(&mut observer).await;
    let (a, b) = (runtime_id("tab-a"), runtime_id("tab-b"));
    assert_eq!(replay[&a]["owner"], "agent", "{replay:?}");
    assert_eq!(replay[&b]["owner"], "agent", "{replay:?}");
    assert_eq!(desktop_tabs(&port).await, [a.clone(), b.clone()]);

    // The panel names the tab by the bare id the agent's cell reported.
    let mut closer = connect(&url).await;
    let answer = close_tab(&mut closer, "close-1", "tab-a").await;
    assert_eq!(answer["ok"], true, "{answer}");

    // The desktop got one Close for exactly that tab of that thread.
    let closes: Vec<ScreenTabRequest> = desktop
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|r| matches!(r, ScreenTabRequest::Close { .. }))
        .cloned()
        .collect();
    assert_eq!(
        closes,
        [ScreenTabRequest::Close {
            tab_ref: tab_ref("tab-a"),
            by_person: Some(true),
        }]
    );

    // The other client hears the closed owner record at once; tab-b is untouched.
    let closed = tokio::time::timeout(
        Duration::from_secs(2),
        read_until(&mut observer, |frame| frame["type"] == "browser_tab_owner"),
    )
    .await
    .expect("closed owner record reaches the subscribed client");
    assert_eq!(closed["tabId"], a.as_str(), "{closed}");
    assert_eq!(closed["closed"], true, "{closed}");
    assert!(closed["sequence"].as_u64() > replay[&a]["sequence"].as_u64());

    // The tab is gone from the browser's list and from the host's live owner records.
    assert_eq!(desktop_tabs(&port).await, std::slice::from_ref(&b));
    assert_eq!(*desktop.open.lock().unwrap(), std::slice::from_ref(&b));
    let (live, _) = host.screen_relay.watch_owners(&ThreadId::from("t"));
    let live: Vec<&str> = live.iter().map(|o| o.tab_ref.tab_id.as_str()).collect();
    assert_eq!(live, [b.as_str()]);

    // Closing it again (another window, a retry) is ok and sends nothing more.
    let again = close_tab(&mut closer, "close-2", "tab-a").await;
    assert_eq!(again["ok"], true, "{again}");
    let close_count = desktop
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|r| matches!(r, ScreenTabRequest::Close { .. }))
        .count();
    assert_eq!(close_count, 1);
    let _ = desktop.seq;
}

#[tokio::test]
async fn a_refused_close_answers_an_error_and_the_tab_stays_open() {
    let (_dir, host, url) = setup().await;
    let (desktop, port) = attach_desktop(&host, &["tab-a"], OnClose::RefuseUserInControl);
    let mut ws = connect(&url).await;
    let answer = close_tab(&mut ws, "close-1", "tab-a").await;
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["reason"], "not_in_control", "{answer}");
    assert_eq!(desktop_tabs(&port).await, [runtime_id("tab-a")]);
    let (live, _) = host.screen_relay.watch_owners(&ThreadId::from("t"));
    assert_eq!(live.len(), 1);
    assert!(!live[0].closed);
    let _ = desktop.seq;
}

#[tokio::test]
async fn a_host_without_browser_live_view_refuses_the_close() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    let answer = close_tab(&mut ws, "close-1", "tab-a").await;
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["reason"], "not_available", "{answer}");
}

#[tokio::test]
async fn a_tab_of_a_detached_desktop_is_not_reported_closed() {
    let (_dir, host, url) = setup().await;
    let (desktop, _port) = attach_desktop(&host, &["tab-a"], OnClose::Close);
    host.screen_relay.detach(desktop.seq);
    let mut ws = connect(&url).await;
    let answer = close_tab(&mut ws, "close-1", "tab-a").await;
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["reason"], "not_available", "{answer}");
    assert!(desktop.sent.lock().unwrap().is_empty());
}
