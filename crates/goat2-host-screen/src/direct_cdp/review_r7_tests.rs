//! Regression tests for review round 7: dialog text, screenshot text echoing a secret, and titles
//! never carry a sensitive field value.

use super::test_support::*;
use base64::Engine as _;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::json;
use std::sync::Arc;

const SECRET: &str = "Ech0edPassw0rdX";

fn page(path: &str) -> (String, Vec<(String, String)>, String) {
    let body = match path {
        "/dialog" => format!(
            r#"<html><body><input id="pw" type="password" value="{SECRET}"><button id="b" style="width:200px;height:50px" onclick="alert('your password is ' + document.getElementById('pw').value)">Go</button></body></html>"#
        ),
        "/echo" => format!(
            r#"<html><body style="margin:0;background:#fff"><input type="password" value="{SECRET}" style="position:absolute;left:-9999px"><p style="position:absolute;left:20px;top:300px;font-size:40px;margin:0">{SECRET}</p></body></html>"#
        ),
        _ => format!(
            r#"<html><head><title>-</title></head><body><input id="pw" type="password" value="{SECRET}"><script>document.title = 'pw ' + document.getElementById('pw').value;</script></body></html>"#
        ),
    };
    ("text/html".to_owned(), Vec::new(), body)
}

#[tokio::test]
async fn dialog_messages_are_withheld() {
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
    let observation = observation.unwrap();
    assert_eq!(observation["dialog"]["type"], "alert");
    assert!(!observation.to_string().contains(SECRET), "{observation}");
    port.shutdown().await;
}

#[tokio::test]
async fn screenshots_mask_text_that_echoes_a_field_value() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(page)).await;
    let tab = open(&port, &server.url("/echo")).await;
    let (_, shot) = ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let png = base64::engine::general_purpose::STANDARD
        .decode(shot.unwrap()["base64"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    // The echoed text run starts at (20, 300): its first glyphs are under the mask.
    assert_eq!(image.get_pixel(30, 320).0, [128, 128, 128, 255]);
    port.shutdown().await;
}

#[tokio::test]
async fn titles_never_show_a_field_value() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(page)).await;
    let (tab, opened) =
        ok_parts(send(&port, json!({"op": "open", "url": server.url("/title")})).await);
    let tab = tab.unwrap();
    assert!(!opened.unwrap().to_string().contains(SECRET));
    let titled = eventually(|| async {
        match send(&port, json!({"op": "status", "tabRef": tab})).await {
            ScreenTabOutcome::Ok { value: Some(v), .. } => v.as_value()["title"]
                .as_str()
                .is_some_and(|t| t.starts_with("pw ")),
            _ => false,
        }
    })
    .await;
    assert!(titled);
    let (_, status) = ok_parts(send(&port, json!({"op": "status", "tabRef": tab})).await);
    assert!(!status.unwrap().to_string().contains(SECRET));
    let (_, tabs) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
    assert!(!tabs.unwrap().to_string().contains(SECRET));
    let (_, waited) = ok_parts(
        send(
            &port,
            json!({"op": "verify_state", "tabRef": tab, "condition": {"urlIncludes": "/title"}}),
        )
        .await,
    );
    assert!(!waited.unwrap().to_string().contains(SECRET));
    port.shutdown().await;
}

#[tokio::test]
async fn urls_never_show_a_field_value() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            format!(r#"<html><head><title>u</title></head><body><input id="pw" type="password" value="{SECRET}"><script>const v = document.getElementById('pw').value; history.replaceState(null, '', '/page?note=' + v + '#' + v); document.title = 'moved';</script></body></html>"#),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/start")).await;
    let moved = eventually(|| async {
        matches!(send(&port, json!({"op": "status", "tabRef": tab})).await,
            ScreenTabOutcome::Ok { value: Some(v), .. } if v.as_value()["title"] == "moved")
    })
    .await;
    assert!(moved);
    let (_, status) = ok_parts(send(&port, json!({"op": "status", "tabRef": tab})).await);
    let status = status.unwrap();
    assert!(
        status["url"].as_str().unwrap().contains("/page"),
        "{status}"
    );
    assert!(!status.to_string().contains(SECRET), "{status}");
    let (_, tabs) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
    assert!(!tabs.unwrap().to_string().contains(SECRET));
    let (_, selected) =
        ok_parts(send(&port, json!({"op": "select_tab", "tabId": tab["tabId"]})).await);
    assert!(!selected.unwrap().to_string().contains(SECRET));
    let (_, verified) = ok_parts(
        send(
            &port,
            json!({"op": "verify_state", "tabRef": tab, "condition": {"urlIncludes": "/page"}}),
        )
        .await,
    );
    let verified = verified.unwrap();
    assert_eq!(verified["met"], true);
    assert!(!verified.to_string().contains(SECRET), "{verified}");
    port.shutdown().await;
}
