use crate::direct_cdp::test_support::*;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// Serves `/<name>` as a page running the script of that name.
async fn pages(scripts: &'static [(&'static str, &'static str)]) -> Server {
    Server::start(Arc::new(|path| {
        let name = path.trim_start_matches('/');
        let script = scripts
            .iter()
            .find(|(known, _)| *known == name)
            .map_or("", |(_, script)| script);
        let body = format!("<p id=p>{name}</p><div id=host></div><script>{script}</script>");
        ("text/html".to_owned(), Vec::new(), body)
    }))
    .await
}

fn settled(outcome: goat2_contracts::screen_relay::ScreenTabOutcome) -> Value {
    ok_parts(outcome).1.unwrap()
}

const TICK: &str = "const p = document.getElementById('p'); let n = 0; const tick = setInterval(() => { p.textContent = 'n' + (++n); }, 15);";

#[tokio::test]
async fn a_burst_of_changes_settles_and_an_endless_one_is_noisy() {
    let Some(port) = port_or_skip() else { return };
    let server = pages(&[
        (
            "burst",
            // The click starts it, so the wait that follows sees it.
            "const p = document.getElementById('p'); p.addEventListener('click', () => { let n = 0; const tick = setInterval(() => { p.textContent = 'n' + (++n); if (n === 40) clearInterval(tick); }, 20); });",
        ),
        (
            "ticker",
            "const p = document.getElementById('p'); let n = 0; setInterval(() => { p.textContent = 'n' + (++n); }, 15);",
        ),
        (
            "shadow",
            "const root = document.getElementById('host').attachShadow({mode: 'open'}); root.innerHTML = '<b>x</b>'; let n = 0; setInterval(() => { root.firstChild.textContent = 'n' + (++n); }, 15);",
        ),
        (
            "iframe_noisy",
            "const f = document.createElement('iframe'); f.srcdoc = '<p id=in>0</p><script>let n=0;setInterval(()=>{document.getElementById(\"in\").textContent=\"f\"+(++n);},15);<\\/script>'; document.body.appendChild(f);",
        ),
        (
            "iframe_src_noisy",
            "const f = document.createElement('iframe'); f.src = '/ticker'; document.body.appendChild(f);",
        ),
        (
            "iframe_burst",
            "const f = document.createElement('iframe'); f.srcdoc = '<p id=in>0</p><script>let n=0;const t=setInterval(()=>{document.getElementById(\"in\").textContent=\"b\"+(++n);if(n===12)clearInterval(t);},20);<\\/script>'; document.body.appendChild(f);",
        ),
        (
            "watched",
            "window.seen = 0; new MutationObserver((r) => { window.seen += r.length; }).observe(document, {subtree: true, childList: true, attributes: true, characterData: true});",
        ),
    ])
    .await;

    let tab = open(&port, &server.url("/burst")).await;
    let click =
        json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#p"}});
    ok_parts(send(&port, click).await);
    let ask = json!({"op": "dom_settle", "tabRef": tab, "noisyCeilingMs": 5000, "timeoutMs": 8000});
    let burst = settled(send(&port, ask).await);
    assert_eq!(burst["status"], "settled", "{burst}");
    assert_eq!(burst["settled"], true, "{burst}");
    assert!(burst["mutations"].as_u64().unwrap() > 0, "{burst}");
    assert!(burst["elapsedMs"].as_u64().unwrap() >= 80, "{burst}");

    for page in ["/ticker", "/shadow", "/iframe_noisy", "/iframe_src_noisy"] {
        let tab = open(&port, &server.url(page)).await;
        let noisy = settled(
            send(
                &port,
                json!({"op": "dom_settle", "tabRef": tab, "noisyCeilingMs": 300}),
            )
            .await,
        );
        assert_eq!(noisy["status"], "noisy", "{page} {noisy}");
        assert_eq!(noisy["settled"], false, "{page} {noisy}");
        assert!(noisy["mutations"].as_u64().unwrap() > 2, "{page} {noisy}");
        assert!(
            noisy["elapsedMs"].as_u64().unwrap() >= 300,
            "{page} {noisy}"
        );
        assert!(
            noisy["elapsedMs"].as_u64().unwrap() < 1_500,
            "{page} {noisy}"
        );
    }

    // Same-origin iframe burst of mutations settles once the iframe becomes quiet.
    let tab = open(&port, &server.url("/iframe_burst")).await;
    let ask = json!({"op": "dom_settle", "tabRef": tab, "noisyCeilingMs": 5000, "timeoutMs": 8000});
    let iframe_burst = settled(send(&port, ask).await);
    assert_eq!(iframe_burst["status"], "settled", "{iframe_burst}");
    assert!(
        iframe_burst["mutations"].as_u64().unwrap() > 0,
        "{iframe_burst}"
    );

    // The check itself changes nothing the page can see.
    let tab = open(&port, &server.url("/watched")).await;
    let quiet = settled(send(&port, json!({"op": "dom_settle", "tabRef": tab})).await);
    assert_eq!(quiet["status"], "settled", "{quiet}");
    assert_eq!(quiet["mutations"], 0, "{quiet}");
    let seen = json!({"op": "wait_for_function", "tabRef": tab, "expression": "window.seen === 0", "timeoutMs": 500});
    assert_eq!(settled(send(&port, seen).await)["met"], true);
    port.shutdown().await;
}

#[tokio::test]
async fn the_wait_ends_with_its_timeout_and_before_the_step_deadline() {
    let Some(port) = port_or_skip() else { return };
    let server = pages(&[("ticker", TICK)]).await;
    let tab = open(&port, &server.url("/ticker")).await;
    let ask = json!({"op": "dom_settle", "tabRef": tab, "noisyCeilingMs": 5000, "timeoutMs": 400});
    let short = settled(send(&port, ask).await);
    assert_eq!(short["status"], "timeout", "{short}");
    assert!(short["elapsedMs"].as_u64().unwrap() < 1_000, "{short}");

    let deadline = Instant::now() + Duration::from_millis(700);
    let ask =
        json!({"op": "dom_settle", "tabRef": tab, "noisyCeilingMs": 5000, "timeoutMs": 10000});
    let cut = settled(send_by(&port, ask, deadline).await);
    // The answer names its own time, so a slow test machine cannot fail this.
    assert!(
        cut["elapsedMs"].as_u64().unwrap() <= 700,
        "answered after the step deadline: {cut}"
    );
    assert_eq!(cut["settled"], false, "{cut}");
    port.shutdown().await;
}

#[tokio::test]
async fn a_dialog_refuses_the_wait_and_a_new_document_is_watched_in_turn() {
    let Some(port) = port_or_skip() else { return };
    let server = pages(&[
        (
            "asks",
            "const p = document.getElementById('p'); let n = 0; setInterval(() => { p.textContent = 'n' + (++n); if (n === 30) alert('stop'); }, 15);",
        ),
        (
            "leaves",
            "const p = document.getElementById('p'); let n = 0; setInterval(() => { p.textContent = 'n' + (++n); if (n === 20) location.href = '/still'; }, 15);",
        ),
    ])
    .await;
    let long = |tab: &Value| json!({"op": "dom_settle", "tabRef": tab, "noisyCeilingMs": 5000, "timeoutMs": 8000});

    let tab = open(&port, &server.url("/asks")).await;
    let asked = Instant::now();
    assert_eq!(refusal(send(&port, long(&tab)).await), "unavailable");
    assert!(
        asked.elapsed() < Duration::from_secs(5),
        "the dialog ends the wait"
    );
    let again = Instant::now();
    assert_eq!(refusal(send(&port, long(&tab)).await), "unavailable");
    assert!(
        again.elapsed() < Duration::from_secs(1),
        "an open dialog is refused at once"
    );
    send(
        &port,
        json!({"op": "dialog", "tabRef": tab, "accept": true}),
    )
    .await;

    let tab = open(&port, &server.url("/leaves")).await;
    let moved = settled(send(&port, long(&tab)).await);
    assert_eq!(moved["status"], "settled", "{moved}");
    assert!(server.hits().iter().any(|(path, _)| path == "/still"));
    port.shutdown().await;
}
