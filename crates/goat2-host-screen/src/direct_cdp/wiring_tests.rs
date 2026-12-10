//! The backend choice: real hosts build `BrowserHelperClient::new_direct` unless
//! `GOAT2_HEADLESS_CDP_DIRECT=0`, fake-engine hosts keep the Node helper path unless `=1`, and the
//! fallback port routes headless tab calls through the direct client to the direct backend (no Node child).

use super::HeadlessBackend::{DirectCdp, NodeHelper};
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
fn real_hosts_default_to_direct_and_zero_brings_back_the_node_helper() {
    use std::ffi::OsStr;
    let backend = super::headless_backend;
    // Real hosts: direct by default and for any value but "0".
    assert_eq!(backend(None, true), DirectCdp);
    for value in ["1", "", "true", "yes", "off"] {
        assert_eq!(backend(Some(OsStr::new(value)), true), DirectCdp, "{value}");
    }
    assert_eq!(backend(Some(OsStr::new("0")), true), NodeHelper);
    // Fake-engine test hosts: the Node helper path unless "1" opts them in.
    assert_eq!(backend(None, false), NodeHelper);
    for value in ["0", "", "true"] {
        assert_eq!(
            backend(Some(OsStr::new(value)), false),
            NodeHelper,
            "{value}"
        );
    }
    assert_eq!(backend(Some(OsStr::new("1")), false), DirectCdp);
}

#[test]
fn the_host_config_follows_the_backend_choice() {
    use std::ffi::OsStr;
    if std::env::var_os(crate::screen::browser_helper::ENV_BROWSER_HELPER).as_deref()
        == Some(OsStr::new("0"))
    {
        eprintln!("NOT RUN: GOAT2_BROWSER_HELPER=0 switches every headless backend off");
        return;
    }
    let data = std::env::temp_dir().join("goat2-direct-cdp-host-config-test");
    // A real host with the variable unset runs the direct backend: no Node child to start.
    let (config, direct) = BrowserHelperConfig::for_headless_host(true, &data, None).unwrap();
    assert!(direct);
    assert!(config.program.as_os_str().is_empty());
    assert!(BrowserHelperClient::new_direct(config).is_direct());
    // "0" never yields the direct backend: the Node helper when one is found, else nothing.
    let zero = BrowserHelperConfig::for_headless_host(true, &data, Some(OsStr::new("0")));
    if let Some((config, direct)) = zero {
        assert!(!direct);
        assert!(!config.program.as_os_str().is_empty());
        assert!(!BrowserHelperClient::new(config).is_direct());
    }
    // "1" opts a fake-engine host into the direct backend.
    let (_, direct) =
        BrowserHelperConfig::for_headless_host(false, &data, Some(OsStr::new("1"))).unwrap();
    assert!(direct);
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
