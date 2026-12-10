//! Regression tests for review round 2: same-origin frame secrets in evaluate, animations during
//! capture, and closed shadow roots in PDFs.

use super::test_support::*;
use base64::Engine as _;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn evaluate_redacts_passwords_in_same_origin_frames() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><body><iframe srcdoc="<input type='password' value='Fr4meSecretPw7'>"></iframe></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let expression =
        "document.querySelector('iframe').contentDocument.querySelector('input').value";
    let ready = eventually(|| async {
        matches!(send(&port, json!({"op": "evaluate", "tabRef": tab, "expression": expression})).await,
            ScreenTabOutcome::Ok { value: Some(v), .. } if v.as_value()["result"].is_string())
    })
    .await;
    assert!(ready);
    let (_, value) = ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": expression}),
        )
        .await,
    );
    let value = value.unwrap().to_string();
    assert!(!value.contains("Fr4meSecretPw7"), "{value}");
    port.shutdown().await;
}

#[tokio::test]
async fn screenshots_pause_css_animations_and_still_mask() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><head><style>
@keyframes slide { from { left: 20px; } to { left: 600px; } }
#pw { position: absolute; top: 40px; left: 20px; width: 300px; height: 40px; border: 0; background: #fff; animation: slide 0.4s linear infinite alternate; }
</style></head><body style="margin:0;background:#fff"><input id="pw" type="password" value="An1matedSecret"></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    // A field that moves on every frame captures (animations are paused) and is masked where it is.
    let (_, shot) = ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let shot = shot.unwrap();
    let png = base64::engine::general_purpose::STANDARD
        .decode(shot["base64"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    let gray = (0..image.width())
        .filter(|x| image.get_pixel(*x, 60).0 == [128, 128, 128, 255])
        .count();
    assert!(gray >= 300, "masked width {gray}");
    port.shutdown().await;
}

#[tokio::test]
async fn pdf_refuses_secrets_inside_closed_shadow_roots() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><body><div id="host"></div><script>const r = document.getElementById('host').attachShadow({mode: 'closed'}); const p = document.createElement('p'); p.textContent = 'card ' + ['4111', '1111', '1111', '1111'].join(' '); r.appendChild(p); document.title = 'built';</script></body></html>"#.to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(
        eventually(|| async {
            matches!(send(&port, json!({"op": "status", "tabRef": tab})).await,
                ScreenTabOutcome::Ok { value: Some(v), .. } if v.as_value()["title"] == "built")
        })
        .await
    );
    assert_eq!(
        refusal(send(&port, json!({"op": "pdf", "tabRef": tab, "pdf": {}})).await),
        "redaction_refused"
    );
    port.shutdown().await;
}
