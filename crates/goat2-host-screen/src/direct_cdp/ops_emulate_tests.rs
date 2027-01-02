use super::*;
use crate::direct_cdp::test_support::*;
use base64::Engine as _;
use std::sync::Arc;

#[test]
fn emulation_requests_are_checked_and_only_changes_are_sent() {
    assert!(parse_emulation(Some(&json!({}))).is_err());
    assert!(parse_emulation(Some(&json!({"reset": true, "offline": true}))).is_err());
    assert!(parse_emulation(Some(&json!({"viewport": {"width": 50, "height": 500}}))).is_err());
    assert!(parse_emulation(Some(&json!({"colorScheme": "purple"}))).is_err());
    assert!(parse_emulation(Some(&json!({"latencyMs": 10_001}))).is_err());
    assert_eq!(parse_emulation(Some(&json!({"reset": true}))), Ok(None));
    let dark = parse_emulation(Some(&json!({"colorScheme": "dark"}))).unwrap();
    let steps = emulation_steps(None, dark.as_ref());
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].0, "Emulation.setEmulatedMedia");
    // Same state again: nothing to send. Reset from a viewport + touch + network state: all undone.
    assert!(emulation_steps(dark.as_ref(), dark.as_ref()).is_empty());
    let busy = parse_emulation(Some(
        &json!({"viewport": {"width": 400, "height": 800, "hasTouch": true}, "offline": true}),
    ))
    .unwrap();
    let undo_steps = emulation_steps(busy.as_ref(), None);
    let undo: Vec<&str> = undo_steps.iter().map(|s| s.0).collect();
    assert_eq!(
        undo,
        [
            "Emulation.setDeviceMetricsOverride",
            "Emulation.setTouchEmulationEnabled",
            "Network.emulateNetworkConditions"
        ]
    );
    assert_eq!(undo_steps[0].1["deviceScaleFactor"], json!(0));
    let setup = crate::direct_cdp::browser::page_setup_for(false);
    let metrics = setup
        .iter()
        .find(|(m, _, _)| *m == "Emulation.setDeviceMetricsOverride")
        .unwrap();
    assert_eq!(metrics.1["deviceScaleFactor"], json!(0));
    let headed_setup = crate::direct_cdp::browser::page_setup_for(true);
    assert!(
        headed_setup
            .iter()
            .any(|(m, p, _)| { *m == "Input.setInterceptDrags" && p["enabled"] == json!(true) })
    );
}

#[test]
fn foreign_frames_and_secrets_block_printing() {
    let tree = json!({"frame": {"securityOrigin": "https://a.example", "url": "https://a.example/"}, "childFrames": [
        {"frame": {"securityOrigin": "https://a.example", "url": "https://a.example/inner"}},
        {"frame": {"securityOrigin": "://", "url": "about:blank"}},
    ]});
    assert!(!has_foreign_frame(&tree));
    let foreign = json!({"frame": {"securityOrigin": "https://a.example"}, "childFrames": [
        {"frame": {"securityOrigin": "https://ads.example", "url": "https://ads.example/x"}},
    ]});
    assert!(has_foreign_frame(&foreign));
    let fields = |values: &[&str]| PrintSecrets::new(DynamicSecrets::of_values(values));
    assert!(holds_secret("card 4111 1111 1111 1111", &fields(&[])));
    assert!(holds_secret("session abcdef123", &fields(&["abcdef123"])));
    assert!(holds_secret("code 12\n34 sent", &fields(&["1234"])));
    assert!(!holds_secret("a plain page", &fields(&["abc"])));
}

#[test]
fn prints_are_not_refused_for_preference_cookies() {
    let cookies = PrintSecrets::new(DynamicSecrets::of_cookies(&[
        ("theme", "dark"),
        ("lang", "english"),
        ("seen", "yes"),
        ("sid", "zebra42/horse"),
    ]));
    assert!(!holds_secret("yes, a dark english page", &cookies));
    assert!(holds_secret("zebra42/horse", &cookies));
    assert!(holds_secret("zebra42%2fhorse", &cookies));
    assert!(holds_secret("zebra42/\nhorse", &cookies));
}

const PAGE: &str = r#"<html><body><p id="m">-</p><script>
const q = matchMedia('(prefers-color-scheme: dark)');
const show = () => { document.getElementById('m').textContent = 'scheme:' + (q.matches ? 'dark' : 'light') + ' width:' + innerWidth; };
q.addEventListener('change', show); addEventListener('resize', show); show();
</script></body></html>"#;

async fn page_text(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) -> String {
    let (_, page) = ok_parts(send(port, json!({"op": "read_page", "tabRef": tab})).await);
    page.unwrap().to_string()
}

async fn shot_size(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) -> (u64, u64) {
    let (_, shot) = ok_parts(send(port, json!({"op": "screenshot", "tabRef": tab})).await);
    let shot = shot.unwrap();
    (
        shot["width"].as_u64().unwrap(),
        shot["height"].as_u64().unwrap(),
    )
}

#[tokio::test]
async fn emulate_applies_and_resets_on_a_real_page() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(PAGE)).await;
    let tab = open(&port, &server.url("/")).await;
    assert!(
        page_text(&port, &tab)
            .await
            .contains("scheme:light width:1440")
    );
    let applied = send(&port, json!({"op": "emulate", "tabRef": tab, "emulation": {"viewport": {"width": 800, "height": 600}, "colorScheme": "dark"}})).await;
    assert!(
        matches!(
            applied,
            goat2_contracts::screen_relay::ScreenTabOutcome::Ok { .. }
        ),
        "{applied:?}"
    );
    assert!(read_until(&port, &tab, "scheme:dark width:800").await);
    assert_eq!(shot_size(&port, &tab).await, (800, 600));
    let reset = send(
        &port,
        json!({"op": "emulate", "tabRef": tab, "emulation": {"reset": true}}),
    )
    .await;
    assert!(
        matches!(
            reset,
            goat2_contracts::screen_relay::ScreenTabOutcome::Ok { .. }
        ),
        "{reset:?}"
    );
    assert!(read_until(&port, &tab, "scheme:light width:1440").await);
    assert_eq!(shot_size(&port, &tab).await, (1440, 900));
    // The print-media check of a PDF puts the default media back, never the host's theme.
    let (_, printed) = ok_parts(send(&port, json!({"op": "pdf", "tabRef": tab, "pdf": {}})).await);
    assert!(printed.is_some());
    let reloaded = send(&port, json!({"op": "reload", "tabRef": tab})).await;
    assert!(
        matches!(
            reloaded,
            goat2_contracts::screen_relay::ScreenTabOutcome::Ok { .. }
        ),
        "{reloaded:?}"
    );
    assert!(
        page_text(&port, &tab)
            .await
            .contains("scheme:light width:1440")
    );
    port.shutdown().await;
}

#[tokio::test]
async fn pdf_prints_plain_pages_and_refuses_pages_with_secrets() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/card" {
            "<html><body><p>Pay with 4111 1111 1111 1111</p></body></html>"
        } else if path == "/generated" {
            "<html><head><link rel=stylesheet href=/print.css></head><body><p>Plain</p></body></html>"
        } else if path == "/print.css" {
            let css = "@media print { p::after { content: 'printed-only-9d31e7' } }";
            return ("text/css".to_owned(), Vec::new(), css.to_owned());
        } else {
            "<html><body><h1>Report</h1><p>Plain words only.</p></body></html>"
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let (_, printed) = answered(
        &port,
        json!({"op": "pdf", "tabRef": tab, "pdf": {"paper": "a4"}}),
    )
    .await;
    let printed = printed.unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(printed["base64"].as_str().unwrap())
        .unwrap();
    assert!(bytes.starts_with(b"%PDF"));
    assert_eq!(printed["pages"], 1);
    assert_eq!(printed["bytes"].as_u64().unwrap() as usize, bytes.len());
    let card = open(&port, &server.url("/card")).await;
    assert_eq!(
        refusal(send(&port, json!({"op": "pdf", "tabRef": card, "pdf": {}})).await),
        "redaction_refused"
    );
    let mut policy = port.browser_policy();
    policy.generation += 1;
    policy.capture_redaction =
        Some(goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction::SkipLocalhost);
    port.set_browser_policy(policy).await;
    let printed = ok_parts(send(&port, json!({"op": "pdf", "tabRef": card, "pdf": {}})).await).1;
    assert_eq!(
        printed.unwrap()["pages"],
        1,
        "a local page, left out by the person"
    );
    // A secret in use that only the print shows, from a stylesheet.
    let generated = open(&port, &server.url("/generated")).await;
    let print = || send(&port, json!({"op": "pdf", "tabRef": generated, "pdf": {}}));
    assert_eq!(ok_parts(print().await).1.unwrap()["pages"], 1);
    let held =
        crate::secrets::redact::register_live_secret_variants("printed-only-9d31e7").unwrap();
    assert_eq!(refusal(print().await), "redaction_refused");
    drop(held);
    port.shutdown().await;
}
