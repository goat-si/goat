use crate::direct_cdp::test_support::*;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn evaluate_runs_in_the_page_and_redacts_secrets() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_| {
        (
            "text/html".to_owned(),
            vec![("Set-Cookie".to_owned(), "session=Zq81vXw2Lk9pRt5s; Path=/; HttpOnly".to_owned())],
            "<html><body><script>window.answer = 42; window.leak = 'token Zq81vXw2Lk9pRt5s here';</script><li style='display:contents'><b>Bearer</b> <b>opaqueTokenValue12345678</b></li><li><script>document.write('word '.repeat(1100) + '<br>Cookie: a=b<br>Bearer <b></b><b>opaqueTokenValue12345678</b> ' + 'word '.repeat(500))</script></li><input type=password value='cafe&#x301; horse battery'><li aria-labelledby='q w'>cafe&#x301; horse battery</li><p id=q>Request</p><p id=w>Cookie: c=d</p><a href='/b#c'>B</a><a href='/x'><svg><title>Delete</title></svg></a><a href='/c'>C</a><div style='margin-top:3000px;height:50px;overflow:auto'><p style='height:90px'><p id=low style='height:80px'>Low</p></div></body></html>".to_owned(),
        )
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let value_of = async |expression: &str| {
        let read = json!({"op": "evaluate", "tabRef": tab, "expression": expression});
        ok_parts(send(&port, read).await).1.unwrap()
    };
    let result = async |expression: &str| value_of(expression).await["result"].take();
    // A result nested past the depth cap comes back cut, and says how many values were replaced. A whole one says nothing.
    let deep =
        "(() => { let v = 'leaf'; for (let i = 0; i < 30; i++) v = { next: v }; return v; })()";
    let value = value_of(deep).await;
    assert_eq!(value["truncated"], json!(true), "{value}");
    assert_eq!(value["omittedValues"], json!(1), "{value}");
    let whole = value_of("({ a: [1, 2], b: 'x' })").await;
    assert_eq!(whole, json!({"result": {"a": [1, 2], "b": "x"}}), "{whole}");
    assert_eq!(result("window.answer + 1").await, 43);
    // The page copied an httpOnly cookie value into a global: the result never shows it.
    let leaked = result("window.leak").await.to_string();
    assert!(!leaked.contains("Zq81vXw2Lk9pRt5s"), "{leaked}");
    let page_fn = |script: &'static str| &script[script.find("(function").unwrap()..];
    // A locator's text and the names of several matches are masked as the page has them.
    let locate = page_fn(include_str!(
        "../../../goat2-screen-cell/src/locator_page.js"
    ));
    let steps = |index: usize| json!({"mode": "text", "steps": [{"kind": "css", "selector": "li"}, {"kind": "nth", "index": index}]});
    let text = &result(&format!("{locate}({}, null)", steps(1))).await["text"][0];
    assert!(
        text.as_str().unwrap().contains("\nCookie: [REDACTED]\n"),
        "{text}"
    );
    let several = json!({"mode": "text", "steps": [{"kind": "css", "selector": "li"}]});
    let several = result(&format!("{locate}({several}, null)")).await;
    assert_eq!(
        several["candidates"][2]["name"][0], "Request\nCookie: [REDACTED]",
        "{several}"
    );
    // The place of an element for its screenshot: below the window, and too tall for the list it scrolls in.
    let place = include_str!("../../../goat2-screen-cell/src/element_box.js");
    let place = &place[place.find("async (").unwrap()..place.rfind(';').unwrap()];
    let low = json!({"mode": "box", "steps": [{"kind": "css", "selector": "#low"}]});
    let low = result(&format!("{locate}({low}, null, {place})")).await["box"].take();
    assert_eq!(low["height"], 50, "{low}");
    assert_eq!(low["whole"], false, "{low}");
    assert_ne!(result("scrollY").await, 0);
    // The rows of tab.extract come with the masked text around them, a row without a box included.
    let extract = page_fn(include_str!(
        "../../../goat2-screen-cell/src/extract_page.js"
    ));
    let spec = json!({"rows": "li", "maxRows": 9, "maxChars": 9000, "fields": [{"get": "text"}, {"selector": "b + b", "get": "text"}]});
    let rows = result(&format!("{extract}({spec})")).await;
    let (rows, token) = (&rows[3], "opaqueTokenValue12345678");
    assert_eq!(rows[0][0], json!(["Bearer [REDACTED]"]), "{rows}");
    assert_eq!(rows[0][1][1], token, "{rows}");
    let long = rows[1][0].as_array().unwrap();
    let has = |text: &str| long.iter().any(|piece| piece.to_string().contains(text));
    assert!(!has(token) && has("Cookie: [REDACTED]"), "{rows}");
    // A known secret is hidden as the page writes it.
    assert_eq!(rows[2][1][0], "[REDACTED]", "{rows}");
    let list = json!({"rows": "li", "maxRows": 2, "maxChars": 9000, "fields": [], "list": {"known": 0, "print": "", "before": null, "expected": [], "waitMs": 500}});
    assert_eq!(result(&format!("{extract}({list})")).await[1], true);
    // The links of tab.crawl: one that acts is named, and those over the limit are counted.
    let crawl = page_fn(include_str!("../../../goat2-screen-cell/src/crawl_page.js"));
    let spec = json!({"links": "a", "waitMs": 0, "maxLinks": 2});
    let links = result(&format!("{crawl}({spec})")).await;
    let wanted = json!([
        [server.url("/b"), ""],
        [server.url("/x"), "looks_like_action"]
    ]);
    assert_eq!((&links[3], &links[4]), (&wanted, &json!(1)), "{links}");
    // Reading cookies is refused before anything runs.
    for cookies in ["document.cookie", "window['cookieStore']"] {
        let read = json!({"op": "evaluate", "tabRef": tab, "expression": cookies});
        assert_eq!(refusal(send(&port, read).await), "redaction_refused");
    }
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
