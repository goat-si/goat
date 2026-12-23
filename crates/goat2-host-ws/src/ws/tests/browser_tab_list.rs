//! The thread's browser tab list over the socket: what a reconnected desktop still has, headless tabs, and when the
//! list names every open tab (`tabsComplete`).

use super::*;

const EPOCH: &str = "0123456789abcdef0123456789abcdef";
const NEXT_EPOCH: &str = "fedcba9876543210fedcba9876543210";

/// Electron main's relay connection: attaches with `capabilities` and waits for the answer.
async fn attach(ws: &mut Socket, host: &Fake, req: &str, epoch: &str, capabilities: &[&str]) {
    let credential = host.screen_relay.credential_for_host_json().to_owned();
    write(
        ws,
        json!({"type":"desktop_screen_attach","reqId":req,"version":2,"epoch":epoch,"relayCredential":credential,"capabilities":capabilities}),
    )
    .await;
    let answer = read_until(ws, |f| f["type"] == "command_result" && f["reqId"] == req).await;
    assert_eq!(answer["ok"], true, "{answer}");
}

async fn show(ws: &mut Socket, tab: &str) {
    write(
        ws,
        json!({"type":"screen_tab_event","threadKey":"env:t","tabRef":{"threadId":"env:t","tabId":tab,"generation":1},"kind":"state","controller":"agent"}),
    )
    .await;
}

/// Reads the thread's feed up to the next end marker: the tabs it closed or named on the way, and the marker.
async fn next_marker(ws: &mut Socket) -> (Vec<String>, Vec<String>, Value) {
    let (mut named, mut closed) = (Vec::new(), Vec::new());
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), read(ws))
            .await
            .expect("an end marker");
        if frame["type"] == "browser_tab_owner" {
            let tab = frame["tabId"].as_str().unwrap().to_owned();
            if frame["closed"] == true {
                closed.push(tab);
            } else {
                named.push(tab);
            }
        } else if frame["type"] == "browser_tab_owners_caught_up" {
            return (named, closed, frame);
        }
    }
}

async fn watch(url: &str) -> Socket {
    let mut ws = connect(url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread", "subId":"s", "threadId":"t"}),
    )
    .await;
    ws
}

#[tokio::test]
async fn a_returning_desktop_retires_the_tabs_it_no_longer_has_for_every_client() {
    let (_dir, host, url) = setup().await;
    host.screen_relay.set_environment("env".into());
    let caps = ["blocked_browser_hosts", "tab_list"];
    let listed = ["blocked_browser_hosts", "tab_list", "tabs_listed"];
    let mut desktop = connect(&url).await;
    attach(&mut desktop, &host, "a1", EPOCH, &caps).await;
    for tab in ["kept", "gone"] {
        show(&mut desktop, tab).await;
    }
    attach(&mut desktop, &host, "a2", EPOCH, &listed).await;

    let mut client = watch(&url).await;
    let (mut named, _, marker) = next_marker(&mut client).await;
    named.sort();
    assert_eq!(named, ["gone", "kept"]);
    assert_eq!(marker["tabsComplete"], true, "{marker}");

    // The connection drops; one tab closes meanwhile. The desktop returns and lists what it still has.
    drop(desktop);
    let mut desktop = connect(&url).await;
    attach(&mut desktop, &host, "b1", EPOCH, &caps).await;
    show(&mut desktop, "kept").await;
    attach(&mut desktop, &host, "b2", EPOCH, &listed).await;
    let (_, closed, marker) = next_marker(&mut client).await;
    assert_eq!(closed, ["gone"]);
    assert_eq!(marker["tabsComplete"], true, "{marker}");

    // Another desktop process: nothing of the old one is left.
    drop(desktop);
    let mut desktop = connect(&url).await;
    attach(&mut desktop, &host, "c1", NEXT_EPOCH, &caps).await;
    attach(&mut desktop, &host, "c2", NEXT_EPOCH, &listed).await;
    let (_, closed, _) = next_marker(&mut client).await;
    assert_eq!(closed, ["kept"]);
}

#[tokio::test]
async fn an_older_desktop_keeps_an_incomplete_list_and_its_records() {
    let (_dir, host, url) = setup().await;
    host.screen_relay.set_environment("env".into());
    let mut desktop = connect(&url).await;
    attach(&mut desktop, &host, "a1", EPOCH, &["blocked_browser_hosts"]).await;
    show(&mut desktop, "one").await;
    // Answered after the event before it: the record is there.
    attach(&mut desktop, &host, "a2", EPOCH, &["blocked_browser_hosts"]).await;
    drop(desktop);
    let mut desktop = connect(&url).await;
    attach(&mut desktop, &host, "b1", EPOCH, &["blocked_browser_hosts"]).await;
    let mut client = watch(&url).await;
    let (named, _, marker) = next_marker(&mut client).await;
    assert_eq!(named, ["one"]);
    assert!(
        marker.get("tabsComplete").is_none(),
        "a client removes nothing: {marker}"
    );
}

#[tokio::test]
async fn a_headless_tab_is_in_the_replay_and_its_close_reaches_the_client() {
    let (_dir, host, url) = setup().await;
    host.screen_relay.set_environment("env".into());
    let tab = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: ThreadId::new("env:t"),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("headless").unwrap(),
        generation: 1,
    };
    host.screen_relay.headless_opened(&tab);
    let mut client = watch(&url).await;
    let (named, _, _) = next_marker(&mut client).await;
    assert_eq!(named, ["headless"]);
    host.screen_relay.tab_closed(&tab, false);
    let closed = read_until(&mut client, |f| f["type"] == "browser_tab_owner").await;
    assert_eq!(closed["closed"], true, "{closed}");
    assert_eq!(closed["tabId"], "headless");
}
