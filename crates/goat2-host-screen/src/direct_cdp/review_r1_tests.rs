//! Regression tests for review round 1: offscreen secrets in evaluate, cookie values in dialog
//! observations, and the screenshot capture freeze.

use super::test_support::*;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn short_password_and_secure_text_are_redacted_in_evaluate_and_observe() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><body><input type="password" value="ab"><input style="-webkit-text-security:disc" value="x"><p>PIN ab x about</p></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let (_, value) = ok_parts(
        send(
            &port,
            json!({"op":"evaluate", "tabRef":tab, "expression":"'PIN ab x about'"}),
        )
        .await,
    );
    assert_eq!(value.unwrap()["result"], "PIN [REDACTED] [REDACTED] about");
    let (_, value) = ok_parts(send(&port, json!({"op":"observe", "tabRef":tab})).await);
    let text = value.unwrap().to_string();
    assert!(text.contains("PIN [REDACTED] [REDACTED] about"), "{text}");
    port.shutdown().await;
}

#[tokio::test]
async fn evaluate_redacts_offscreen_password_values() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><body><input id="pw" type="password" value="Hx7offscreenPw9" style="position:absolute;top:-5000px"></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let (_, value) = ok_parts(send(&port, json!({"op": "evaluate", "tabRef": tab, "expression": "document.getElementById('pw').value"})).await);
    let value = value.unwrap().to_string();
    assert!(!value.contains("Hx7offscreenPw9"), "{value}");
    port.shutdown().await;
}

#[tokio::test]
async fn dialog_observations_never_show_cookie_values() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            vec![("Set-Cookie".to_owned(), "sid=Qm4kZt8xWp2r; Path=/; HttpOnly".to_owned())],
            r#"<html><body><button id="b" style="width:200px;height:50px" onclick="alert('your session Qm4kZt8xWp2r')">Go</button></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let clicked = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#b"}}),
    )
    .await;
    assert!(
        matches!(clicked, ScreenTabOutcome::Ok { .. }),
        "{clicked:?}"
    );
    let dialog_seen = eventually(|| async {
        match send(&port, json!({"op": "observe", "tabRef": tab})).await {
            ScreenTabOutcome::Ok { value: Some(v), .. } => v.as_value().get("dialog").is_some(),
            _ => false,
        }
    })
    .await;
    assert!(dialog_seen);
    let (_, observation) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    let observation = observation.unwrap();
    assert_eq!(observation["dialog"]["type"], "alert");
    assert!(
        !observation.to_string().contains("Qm4kZt8xWp2r"),
        "{observation}"
    );
    let answered = send(
        &port,
        json!({"op": "dialog", "tabRef": tab, "accept": true}),
    )
    .await;
    assert!(
        matches!(answered, ScreenTabOutcome::Ok { .. }),
        "{answered:?}"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn screenshots_freeze_page_scripts_and_restore_them() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><body><p id="f">frame:0</p><button id="b" style="width:200px;height:50px" onclick="document.getElementById('f').textContent='handler ran'">Go</button><script>let n = 0; const tick = () => { n++; document.getElementById('f').textContent = 'frame:' + n; requestAnimationFrame(tick); }; requestAnimationFrame(tick);</script></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    // A page that mutates on every frame still captures: its scripts are off during the capture.
    let shot = send(&port, json!({"op": "screenshot", "tabRef": tab})).await;
    assert!(matches!(shot, ScreenTabOutcome::Ok { .. }), "{shot:?}");
    // And they run again afterwards (an animation frame due during the freeze is skipped, as in the
    // helper, so a page handler proves it).
    let clicked = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#b"}}),
    )
    .await;
    assert!(
        matches!(clicked, ScreenTabOutcome::Ok { .. }),
        "{clicked:?}"
    );
    assert!(
        read_until(&port, &tab, "handler ran").await,
        "page scripts stayed frozen after the screenshot"
    );
    port.shutdown().await;
}
