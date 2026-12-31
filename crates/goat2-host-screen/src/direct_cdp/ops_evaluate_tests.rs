use crate::direct_cdp::test_support::*;
use serde_json::json;
use std::sync::Arc;

/// A result nested past the depth cap comes back cut, and says so with how many values were replaced; a whole
/// result carries no truncation fields.
#[tokio::test]
async fn evaluate_reports_values_cut_at_the_depth_cap() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html("<html><body>deep</body></html>")).await;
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

/// What Chromium really answers: a parse error ran nothing; a throw, a rejected promise and a SyntaxError
/// raised by running code may have acted. The tab stays usable after each.
#[tokio::test]
async fn evaluate_failures_are_named_on_a_real_page() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html("<html><body>page</body></html>")).await;
    let tab = open(&port, &server.url("/")).await;
    let evaluate = |expression: &'static str| {
        let request = json!({"op": "evaluate", "tabRef": tab, "expression": expression});
        let port = &port;
        async move { serde_json::to_value(send(port, request).await).unwrap() }
    };
    let parse = evaluate("const x = ;").await;
    assert_eq!(parse["kind"], "refused", "{parse}");
    assert_eq!(parse["reason"], "evaluation_failed", "{parse}");
    for expression in [
        "document.title = 'acted'; null.x",
        "document.title = 'acted'; JSON.parse('{bad')",
        "(async () => { document.title = 'acted'; JSON.parse('{bad') })()",
        "(async () => { await null; document.title = 'acted'; throw new SyntaxError('late') })()",
        "document.title = 'acted'; throw new SyntaxError('mine')",
        "document.title = 'acted'; Promise.reject(new SyntaxError('mine'))",
    ] {
        let threw = evaluate(expression).await;
        assert_eq!(threw["kind"], "unknown", "{expression}: {threw}");
        assert_eq!(
            threw["reason"], "evaluation_failed",
            "{expression}: {threw}"
        );
    }
    let after = evaluate("document.title").await;
    assert_eq!(after["value"]["result"], "acted", "{after}");
    // Where the page hides the frames, a parse error and a throw look alike: neither is called unsent.
    for hide in [
        "Error.stackTraceLimit = 0",
        "Error.stackTraceLimit = '50'",
        "Error.stackTraceLimit = 10; Function.prototype.prepareStackTrace = () => 'none'; 1",
        "delete Function.prototype.prepareStackTrace; Error.stackTraceLimit = 10; Error.prepareStackTrace = () => 'none'; 1",
    ] {
        evaluate(hide).await;
        for expression in [
            "const y = ;",
            "document.title = 'again'; JSON.parse('{bad')",
        ] {
            let failed = evaluate(expression).await;
            assert_eq!(failed["kind"], "unknown", "{hide}: {expression}: {failed}");
        }
    }
    // Finding that out runs nothing of the page's: only the expression's own error is formatted, once.
    evaluate("asked = 0; Error.prepareStackTrace = () => { asked += 1; return 'none'; }; 1").await;
    evaluate("const y = ;").await;
    let asked = evaluate("asked").await;
    assert_eq!(asked["value"]["result"], json!(1), "{asked}");
    evaluate("asked = 0; Object.defineProperty(Error, 'prepareStackTrace', { configurable: true, get() { asked += 1; } }); 1").await;
    evaluate("const y = ;").await;
    let asked = evaluate("asked; delete Error.prepareStackTrace; asked").await;
    assert_eq!(asked["value"]["result"], json!(1), "{asked}");
    // A library that puts back what was there before leaves the name behind, and the frames are shown again.
    evaluate("Error.prepareStackTrace = undefined").await;
    assert_eq!(evaluate("const y = ;").await["kind"], "refused");
    // The answer is the same while the console is on.
    ok_parts(send(&port, json!({"op": "reload", "tabRef": tab})).await);
    ok_parts(send(&port, json!({"op": "logs", "tabRef": tab})).await);
    for (expression, kind) in [
        ("const z = ;", "refused"),
        ("JSON.parse('{bad')", "unknown"),
    ] {
        let failed = evaluate(expression).await;
        assert_eq!(failed["kind"], kind, "{expression}: {failed}");
    }
    port.shutdown().await;
}
