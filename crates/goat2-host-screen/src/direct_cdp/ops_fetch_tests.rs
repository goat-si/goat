//! fetch: a same-context GET from the tab, through the egress guard, rendered and redacted
//! (tabFetch.ts parity).

use super::test_support::*;
use serde_json::{Value, json};
use std::sync::Arc;

fn routes() -> Route {
    Arc::new(|path: &str| {
        match path {
        "/data" => (
            "text/html".to_owned(),
            Vec::new(),
            "<html><body><h1>Title</h1><p>Hello <a href=\"/x\">link</a> &amp; more</p><script>bad()</script></body></html>".to_owned(),
        ),
        "/plain" => ("text/plain".to_owned(), Vec::new(), "0123456789".to_owned()),
        "/missing" => (
            "text/plain".to_owned(),
            vec![(":status".to_owned(), "404 Not Found".to_owned())],
            "nope".to_owned(),
        ),
        _ => (
            "text/html".to_owned(),
            vec![("Set-Cookie".to_owned(), "sid=cookiesecret123; Path=/".to_owned())],
            "<html><body>home</body></html>".to_owned(),
        ),
    }
    })
}

async fn fetch(
    port: &super::DirectCdpTabPort,
    tab: &Value,
    extra: Value,
) -> goat2_contracts::screen_relay::ScreenTabOutcome {
    let mut request = json!({"op": "fetch", "tabRef": tab});
    for (key, value) in extra.as_object().unwrap() {
        request[key] = value.clone();
    }
    send(port, request).await
}

#[tokio::test]
async fn fetch_reads_same_context_pages_rendered_and_redacted() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(routes()).await;
    let tab = open(&port, &server.url("/")).await;

    let (_, page) = ok_parts(fetch(&port, &tab, json!({"url": server.url("/data")})).await);
    let page = page.unwrap();
    assert_eq!(
        (page["status"].as_u64(), page["ok"].as_bool()),
        (Some(200), Some(true))
    );
    assert_eq!(page["format"], "markdown");
    let text = page["text"].as_str().unwrap();
    assert!(
        text.contains("# Title") && text.contains("[link](/x)") && text.contains("& more"),
        "{text}"
    );
    assert!(!text.contains("bad()"), "{text}");
    assert!(
        page["contentType"]
            .as_str()
            .unwrap()
            .starts_with("text/html")
    );

    // The page's cookie never comes back, even when a response echoes it.
    let (_, echoed) = ok_parts(
        fetch(
            &port,
            &tab,
            json!({"url": server.url("/?echo=cookiesecret123"), "format": "text"}),
        )
        .await,
    );
    let echoed = echoed.unwrap();
    assert!(!echoed.to_string().contains("cookiesecret123"), "{echoed}");

    let (_, missing) = ok_parts(fetch(&port, &tab, json!({"url": server.url("/missing")})).await);
    let missing = missing.unwrap();
    assert_eq!(
        (missing["status"].as_u64(), missing["ok"].as_bool()),
        (Some(404), Some(false))
    );

    let (_, cut) = ok_parts(
        fetch(
            &port,
            &tab,
            json!({"url": server.url("/plain"), "maxChars": 4}),
        )
        .await,
    );
    let cut = cut.unwrap();
    assert_eq!(
        (cut["text"].as_str(), cut["truncated"].as_bool()),
        (Some("0123"), Some(true))
    );

    let before = server.hits().len();
    for bad in [
        json!({"url": "http://169.254.169.254/latest/meta-data"}),
        json!({"url": "http://10.0.0.1/"}),
        json!({"url": "file:///etc/hosts"}),
        json!({"url": server.url("/data"), "format": "html"}),
        json!({"url": server.url("/data"), "maxChars": 0}),
    ] {
        let outcome = match port
            .send(
                &thread(),
                serde_json::from_value({
                    let mut r = json!({"op": "fetch", "tabRef": tab});
                    for (k, v) in bad.as_object().unwrap() {
                        r[k] = v.clone();
                    }
                    r
                })
                .unwrap_or_else(|_| {
                    serde_json::from_value(json!({"op": "fetch_bad_params"})).unwrap()
                }),
                soon(),
                &[],
            )
            .await
        {
            crate::screen::relay::TabSend::Answered(outcome) => outcome,
            other => panic!("{other:?}"),
        };
        assert!(
            matches!(
                outcome,
                goat2_contracts::screen_relay::ScreenTabOutcome::Refused { .. }
            ),
            "{bad}: {outcome:?}"
        );
    }
    assert_eq!(server.hits().len(), before);
    port.shutdown().await;
}
