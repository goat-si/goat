//! The flag's wiring: `GOAT2_HEADLESS_CDP_DIRECT=1` hosts build `BrowserHelperClient::new_direct`, and the
//! fallback port routes headless tab calls through it to the direct backend (no Node child).

use super::test_support::Server;
use crate::screen::browser_helper::{
    BrowserHelperClient, BrowserHelperConfig, BrowserHelperReadiness, FallbackTabPort,
};
use crate::screen::relay::{TabPort, TabRelay, TabSend};
use goat2_contracts::ThreadId;
use goat2_contracts::screen_relay::{ScreenBrowserPolicy, ScreenTabOutcome, ScreenTabRequest};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

#[test]
fn the_flag_is_on_only_for_one() {
    use std::ffi::OsStr;
    assert!(super::direct_enabled(Some(OsStr::new("1"))));
    for off in ["0", "", "true", "yes"] {
        assert!(!super::direct_enabled(Some(OsStr::new(off))), "{off}");
    }
    assert!(!super::direct_enabled(None));
}

#[test]
fn the_direct_config_starts_no_helper_child() {
    let data = std::env::temp_dir().join("goat2-direct-cdp-config-test");
    let config = BrowserHelperConfig::for_direct_cdp(&data).unwrap();
    assert!(config.program.as_os_str().is_empty());
    assert!(config.args.is_empty());
    assert!(config.chrome_headless_shell_dir.is_some());
    let client = BrowserHelperClient::new_direct(config);
    assert!(client.is_direct());
}

#[tokio::test]
async fn the_fallback_port_routes_headless_calls_to_the_direct_backend() {
    if super::process::resolve_browser(None, None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    }
    let data = std::env::temp_dir().join("goat2-direct-cdp-wiring-test");
    let client = Arc::new(BrowserHelperClient::new_direct(
        BrowserHelperConfig::for_direct_cdp(&data).unwrap(),
    ));
    let relay = TabRelay::new().disabled();
    relay.set_environment("env".to_owned());
    let port = FallbackTabPort::new(Arc::new(relay), Some(client.clone()));
    assert!(port.enabled());
    assert_eq!(client.readiness(), BrowserHelperReadiness::Ready);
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
    assert_eq!(
        client.readiness(),
        BrowserHelperReadiness::HelperUnavailable
    );
}
