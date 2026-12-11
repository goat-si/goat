use crate::direct_cdp::test_support::*;
use serde_json::json;
use std::sync::Arc;

/// A result nested past the depth cap comes back cut, and says so with how many values were replaced; a whole
/// result carries no truncation fields.
#[tokio::test]
async fn evaluate_reports_values_cut_at_the_depth_cap() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            Vec::new(),
            "<html><body>deep</body></html>".to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let deep =
        "(() => { let v = 'leaf'; for (let i = 0; i < 30; i++) v = { next: v }; return v; })()";
    let (_, value) = ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": deep}),
        )
        .await,
    );
    let value = value.unwrap();
    assert_eq!(value["truncated"], json!(true), "{value}");
    assert_eq!(value["omittedValues"], json!(1), "{value}");
    let (_, whole) = ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": "({ a: [1, 2], b: 'x' })"}),
        )
        .await,
    );
    let whole = whole.unwrap();
    assert_eq!(whole, json!({"result": {"a": [1, 2], "b": "x"}}), "{whole}");
    port.shutdown().await;
}

#[tokio::test]
async fn evaluate_runs_in_the_page_and_redacts_secrets() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            vec![("Set-Cookie".to_owned(), "session=Zq81vXw2Lk9pRt5s; Path=/; HttpOnly".to_owned())],
            "<html><body><script>window.answer = 42; window.leak = 'token Zq81vXw2Lk9pRt5s here';</script></body></html>".to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let (_, value) = ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": "window.answer + 1"}),
        )
        .await,
    );
    assert_eq!(value.unwrap()["result"], 43);
    // The page copied an httpOnly cookie value into a global: the result never shows it.
    let (_, leaked) = ok_parts(
        send(
            &port,
            json!({"op": "evaluate", "tabRef": tab, "expression": "window.leak"}),
        )
        .await,
    );
    let leaked = leaked.unwrap().to_string();
    assert!(!leaked.contains("Zq81vXw2Lk9pRt5s"), "{leaked}");
    // Reading cookies is refused before anything runs.
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "evaluate", "tabRef": tab, "expression": "document.cookie"})
            )
            .await
        ),
        "redaction_refused"
    );
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "evaluate", "tabRef": tab, "expression": "window['cookieStore']"})
            )
            .await
        ),
        "redaction_refused"
    );
    port.shutdown().await;
}
