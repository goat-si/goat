//! Regression tests for review round 5: a truncated secret sweep never counts as complete, and only
//! the browser's own "no layout" answer lets a closed-root node go unmasked.

use super::test_support::*;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn evaluate_refuses_when_the_secret_sweep_is_incomplete() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let body = if path == "/many" {
            // 257 distinct password values: one more than the sweep keeps.
            let fields: String = (0..257)
                .map(|i| format!("<input type=\"password\" value=\"Pw{i:04}secret\">"))
                .collect();
            format!("<html><body>{fields}</body></html>")
        } else {
            "<html><body><input type=\"password\" value=\"OnlyOneSecret\"></body></html>".to_owned()
        };
        ("text/html".to_owned(), Vec::new(), body)
    }))
    .await;
    let one = open(&port, &server.url("/one")).await;
    let (_, value) = ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": one, "expression": "1 + 1"}),
        )
        .await,
    );
    assert_eq!(value.unwrap()["result"], 2);
    let many = open(&port, &server.url("/many")).await;
    let expression = "document.querySelectorAll('input')[256].value";
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "evaluate", "tabRef": many, "expression": expression})
            )
            .await
        ),
        "unavailable"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn closed_root_nodes_without_layout_do_not_block_screenshots() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            r#"<html><body><div id="h"></div><script>const r = document.getElementById('h').attachShadow({mode: 'closed'}); r.innerHTML = '<span style="display:none">hidden</span><b>shown</b>'; document.title = 'built';</script></body></html>"#.to_owned(),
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
    // The display:none span has no layout: the browser's answer for it must be the exact NO_LAYOUT
    // message, or the shot would be refused here.
    let shot = send(&port, json!({"op": "screenshot", "tabRef": tab})).await;
    assert!(matches!(shot, ScreenTabOutcome::Ok { .. }), "{shot:?}");
    port.shutdown().await;
}
