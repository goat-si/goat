//! Regression tests for review round 9: dialog-time URLs, and secrets split across text nodes in
//! screenshots and PDFs.

use super::test_support::*;
use base64::Engine as _;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::json;
use std::sync::Arc;

const SECRET: &str = "Spl1tSecretValue";

fn page(path: &str) -> (String, Vec<(String, String)>, String) {
    let body = match path {
        // The value is moved into the URL, then a dialog opens.
        "/dialog" => format!(
            r#"<html><body><input id="pw" type="password" value="{SECRET}"><button id="b" style="width:200px;height:50px" onclick="history.replaceState(null, '', '/x?n=' + document.getElementById('pw').value); alert('hi')">Go</button></body></html>"#
        ),
        // The value is shown split across two spans (and the field holding it is offscreen).
        _ => format!(
            r#"<html><body style="margin:0;background:#fff"><input type="password" value="{SECRET}" style="position:absolute;left:-9999px"><p style="position:absolute;left:20px;top:300px;font-size:40px;margin:0"><span>{}</span><span>{}</span></p></body></html>"#,
            &SECRET[..6],
            &SECRET[6..]
        ),
    };
    ("text/html".to_owned(), Vec::new(), body)
}

#[tokio::test]
async fn dialog_observations_withhold_the_url() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(page)).await;
    let tab = open(&port, &server.url("/dialog")).await;
    let clicked = send(
        &port,
        json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#b"}}),
    )
    .await;
    assert!(
        matches!(clicked, ScreenTabOutcome::Ok { .. }),
        "{clicked:?}"
    );
    let dialog = eventually(|| async {
        match send(&port, json!({"op": "observe", "tabRef": tab})).await {
            ScreenTabOutcome::Ok { value: Some(v), .. } => v.as_value().get("dialog").is_some(),
            _ => false,
        }
    })
    .await;
    assert!(dialog);
    let (_, observation) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    assert!(!observation.unwrap().to_string().contains(SECRET));
    port.shutdown().await;
}

#[tokio::test]
async fn split_secrets_are_masked_in_screenshots_and_refused_in_pdfs() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(page)).await;
    let tab = open(&port, &server.url("/split")).await;
    let (_, shot) = ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let png = base64::engine::general_purpose::STANDARD
        .decode(shot.unwrap()["base64"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    // Both halves sit under masks (the first span starts at x=20, the second follows it).
    assert_eq!(image.get_pixel(30, 320).0, [128, 128, 128, 255]);
    let gray = (20..900)
        .filter(|x| image.get_pixel(*x, 320).0 == [128, 128, 128, 255])
        .count();
    assert!(gray > 200, "masked width {gray}");
    assert_eq!(
        refusal(send(&port, json!({"op": "pdf", "tabRef": tab, "pdf": {}})).await),
        "redaction_refused"
    );
    port.shutdown().await;
}

fn reordered(path: &str) -> (String, Vec<(String, String)>, String) {
    let (a, b) = (&SECRET[..6], &SECRET[6..]);
    let body = match path {
        // A title attribute on the second span sits between the halves in DOM order.
        // The secret is an httpOnly cookie: it is in no DOM string, only in what prints.
        "/attr" => {
            return (
                "text/html".to_owned(),
                vec![(
                    "Set-Cookie".to_owned(),
                    format!("sid={SECRET}; Path=/; HttpOnly"),
                )],
                format!(
                    r#"<html><body><p><span>{a}</span><span title="note">{b}</span></p></body></html>"#
                ),
            );
        }
        // The halves render side by side; an unrelated paragraph sits between them in the DOM.
        _ => format!(
            r#"<html><body style="margin:0;background:#fff"><input type="password" value="{SECRET}" style="position:absolute;left:-9999px">
<span id="a" style="position:absolute;left:20px;top:300px;font:40px monospace">{a}</span>
<p style="position:absolute;left:20px;top:700px;margin:0">unrelated footer</p>
<span id="b" style="position:absolute;top:300px;font:40px monospace">{b}</span>
<script>const r = document.getElementById('a').getBoundingClientRect(); document.getElementById('b').style.left = r.right + 'px'; document.title = 'placed';</script></body></html>"#
        ),
    };
    ("text/html".to_owned(), Vec::new(), body)
}

#[tokio::test]
async fn pdf_refuses_secrets_split_around_an_attribute() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(reordered)).await;
    let tab = open(&port, &server.url("/attr")).await;
    assert_eq!(
        refusal(send(&port, json!({"op": "pdf", "tabRef": tab, "pdf": {}})).await),
        "redaction_refused"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn screenshots_mask_fragments_adjacent_on_screen_but_apart_in_the_dom() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(reordered)).await;
    let tab = open(&port, &server.url("/visual")).await;
    assert!(
        eventually(|| async {
            matches!(send(&port, json!({"op": "status", "tabRef": tab})).await,
                ScreenTabOutcome::Ok { value: Some(v), .. } if v.as_value()["title"] == "placed")
        })
        .await
    );
    let (_, shot) = ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let png = base64::engine::general_purpose::STANDARD
        .decode(shot.unwrap()["base64"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(image.get_pixel(30, 320).0, [128, 128, 128, 255]);
    port.shutdown().await;
}
