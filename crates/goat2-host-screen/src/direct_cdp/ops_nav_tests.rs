//! Slow pages: a navigation answers by its deadline and never leaves the tab wedged.

use crate::direct_cdp::test_support::*;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

fn slow_site() -> Route {
    Arc::new(|path: &str| match path {
        // The document commits at once, but an image it asks for never answers: no load event.
        "/slow" => (
            "text/html".to_owned(),
            Vec::new(),
            "<html><body><h1>Dashboard</h1><img src=\"/stuck.png\"></body></html>".to_owned(),
        ),
        "/stuck.png" | "/never" => (
            "image/png".to_owned(),
            vec![(":hang".to_owned(), String::new())],
            String::new(),
        ),
        _ => (
            "text/html".to_owned(),
            Vec::new(),
            "<html><body>Home</body></html>".to_owned(),
        ),
    })
}

fn kind(outcome: &ScreenTabOutcome) -> &'static str {
    match outcome {
        ScreenTabOutcome::Ok { .. } => "ok",
        ScreenTabOutcome::Refused { .. } => "refused",
        _ => "unknown",
    }
}

async fn status(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) -> Value {
    ok_parts(send(port, json!({"op": "status", "tabRef": tab})).await)
        .1
        .unwrap()
}

/// A page nobody serves is a failed open, and its tab does not stay behind.
#[tokio::test]
async fn opening_a_closed_port_fails_and_leaves_no_tab() {
    let Some(port) = port_or_skip() else { return };
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let opened = send(
        &port,
        json!({"op": "open", "url": format!("http://{closed}/")}),
    )
    .await;
    assert_eq!(
        serde_json::to_value(&opened).unwrap(),
        json!({"kind": "unknown", "reason": "navigation_failed"})
    );
    let (_, listed) = ok_parts(send(&port, json!({"op": "list_tabs"})).await);
    assert_eq!(listed.unwrap()["tabs"], json!([]));
    port.shutdown().await;
}

/// A slow single-page app commits its document but never fires load: the navigation landed, so it answers ok by
/// its deadline, and the next navigation runs without an observe first.
#[tokio::test]
async fn committed_slow_page_answers_ok_by_the_deadline_and_the_tab_stays_usable() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(slow_site()).await;
    let tab = open(&port, &server.url("/")).await;
    let started = Instant::now();
    let slow = send_by(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/slow")}),
        Instant::now() + Duration::from_secs(3),
    )
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "answered by the deadline"
    );
    assert_eq!(kind(&slow), "ok", "{slow:?}");
    let back = send(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/")}),
    )
    .await;
    assert_eq!(kind(&back), "ok", "the tab is not wedged: {back:?}");
    port.shutdown().await;
}

/// A navigation whose document never arrives is stopped at its deadline: the answer is unknown (the request went
/// out), the tab is not left loading, and observe() then a new navigation recover it.
#[tokio::test]
async fn uncommitted_navigation_is_stopped_at_the_deadline_and_recoverable() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(slow_site()).await;
    let tab = open(&port, &server.url("/")).await;
    let never = send_by(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/never")}),
        Instant::now() + Duration::from_secs(3),
    )
    .await;
    assert_eq!(kind(&never), "unknown", "{never:?}");
    let (port_ref, tab_ref) = (&port, &tab);
    assert!(
        eventually(
            || async move { status(port_ref, tab_ref).await["navPhase"] != json!("loading") }
        )
        .await,
        "the stopped navigation does not stay loading: {}",
        status(&port, &tab).await
    );
    let observed = send(&port, json!({"op": "observe", "tabRef": tab})).await;
    assert_eq!(kind(&observed), "ok", "{observed:?}");
    let home = send(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/")}),
    )
    .await;
    assert_eq!(kind(&home), "ok", "{home:?}");
    port.shutdown().await;
}

/// Reloading a slow page commits a fresh document whose load event never comes: the reload landed, so it answers
/// ok by its deadline and the next navigation runs at once.
#[tokio::test]
async fn reload_of_a_slow_page_answers_ok_by_the_deadline() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(slow_site()).await;
    let tab = open(&port, &server.url("/")).await;
    let _ = send_by(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/slow")}),
        Instant::now() + Duration::from_secs(3),
    )
    .await;
    let reloaded = send_by(
        &port,
        json!({"op": "reload", "tabRef": tab}),
        Instant::now() + Duration::from_secs(3),
    )
    .await;
    assert_eq!(kind(&reloaded), "ok", "{reloaded:?}");
    let home = send(
        &port,
        json!({"op": "navigate", "tabRef": tab, "url": server.url("/")}),
    )
    .await;
    assert_eq!(kind(&home), "ok", "{home:?}");
    port.shutdown().await;
}
