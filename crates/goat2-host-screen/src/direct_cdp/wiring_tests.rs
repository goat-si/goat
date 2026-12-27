//! The host's headless browser is the direct backend: it starts no browser until a tab opens, and the fallback
//! port routes headless tab calls, live frames and policy pushes through it.

use super::test_support::Server;
use crate::screen::headless_browser::{
    FallbackTabPort, HeadlessBrowser, HeadlessBrowserConfig, HeadlessReadiness,
};
use crate::screen::relay::{TabPort, TabRelay, TabSend};
use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{ScreenBrowserPolicy, ScreenTabOutcome, ScreenTabRequest};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

#[tokio::test]
async fn a_host_browser_starts_nothing_until_a_tab_opens_and_closes_for_good() {
    let data = std::env::temp_dir().join("goat2-direct-cdp-config-test");
    let config = HeadlessBrowserConfig::from_vars(None, None, None, &data).expect("on");
    assert!(config.chrome_headless_shell_dir.is_some());
    let client = HeadlessBrowser::new(config);
    assert!(!client.is_closed());
    client.shutdown().await;
    assert!(client.is_closed());
    assert_eq!(client.readiness(), HeadlessReadiness::Unavailable);
    let thread = goat2_contracts::screen_relay::ScreenRelayThreadKey::new("env:t1").unwrap();
    let open: ScreenTabRequest =
        serde_json::from_value(json!({"op": "open", "url": "https://example.com/"})).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    assert!(matches!(
        client.send(&thread, open, deadline).await,
        TabSend::Unavailable
    ));
}

#[tokio::test]
async fn the_fallback_port_routes_headless_calls_to_the_direct_backend() {
    if super::process::resolve_browser(None, None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    }
    let data = std::env::temp_dir().join("goat2-direct-cdp-wiring-test");
    let client = Arc::new(HeadlessBrowser::new(
        HeadlessBrowserConfig::from_vars(None, None, None, &data).expect("on"),
    ));
    let relay = TabRelay::new().disabled();
    relay.set_environment("env".to_owned());
    let port = FallbackTabPort::new(Arc::new(relay), Some(client.clone()));
    assert!(port.enabled());
    assert_eq!(client.readiness(), HeadlessReadiness::Ready);
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            "<html><head><title>Wired</title></head><body>hi</body></html>".to_owned(),
        )
    }))
    .await;
    let thread = ThreadId::new("t1");
    let deadline = Instant::now() + Duration::from_secs(30);
    let open: ScreenTabRequest =
        serde_json::from_value(json!({"op": "open", "url": server.url("/")})).unwrap();
    let TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(tab),
        value,
        ..
    }) = port.send(&thread, open, deadline).await
    else {
        panic!("open was not served");
    };
    assert_eq!(value.unwrap().as_value()["title"], "Wired");
    assert_eq!(tab.thread_id.as_str(), "env:t1");
    // The host's live view reaches the direct backend through the fallback port too.
    let frame: ScreenTabRequest =
        serde_json::from_value(json!({"op": "live_frame", "tabRef": tab, "maxWidth": 320}))
            .unwrap();
    let TabSend::Answered(ScreenTabOutcome::Ok {
        value: Some(frame), ..
    }) = port.send(&thread, frame, deadline).await
    else {
        panic!("live_frame was not served");
    };
    assert_eq!(frame.as_value()["mimeType"], "image/jpeg");
    assert_eq!(frame.as_value()["width"], 320);
    // A named-profile open and secret fills never reach the headless backend (the fallback refuses them).
    let named: ScreenTabRequest = serde_json::from_value(json!({"op": "open_with_profile", "url": server.url("/"), "profile": {"profileId": "work"}})).unwrap();
    assert!(matches!(
        port.send(&thread, named, deadline).await,
        TabSend::Answered(ScreenTabOutcome::Refused { .. })
    ));
    // Policy pushed through the fallback port reaches the direct backend and closes the blocked tab.
    client
        .set_browser_policy(ScreenBrowserPolicy {
            generation: 5,
            agent_access: true,
            blocked_browser_hosts: vec!["127.0.0.1".to_owned()],
            capture_redaction: None,
        })
        .await;
    let status: ScreenTabRequest =
        serde_json::from_value(json!({"op": "status", "tabRef": tab})).unwrap();
    let closed = port.send(&thread, status, deadline).await;
    assert!(
        matches!(closed, TabSend::Answered(ScreenTabOutcome::Refused { .. })),
        "{closed:?}"
    );
    port.shutdown().await;
    assert!(client.is_closed());
    assert_eq!(client.readiness(), HeadlessReadiness::Unavailable);
}
