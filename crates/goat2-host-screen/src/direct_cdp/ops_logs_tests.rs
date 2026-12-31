//! logs: console messages, uncaught exceptions and failed requests of a headless tab
//! (tabHandle.ts wireManagedTabPageEvents + observation.ts finalizeLogs parity).

use super::test_support::*;
use serde_json::{Value, json};

const LOG_PAGE: &str = r#"<html><body>
<input type="password" id="pw" value="hunter2secret">
<script>
console.log("hello", 42);
console.warn("careful");
console.log("see https://user:pass@example.com/cb?code=abc123&state=x#frag:12:3 now");
console.log("pw:" + document.getElementById("pw").value);
fetch("/missing").catch(() => {});
queueMicrotask(() => { throw new Error("boom"); });
</script></body></html>"#;

fn entries(logs: &Value) -> Vec<Value> {
    logs["entries"].as_array().cloned().unwrap_or_default()
}

const CLEARED_PAGE: &str = r#"<html><body>
<input type="password" id="pw" value="hunter2secret">
<button id="b" style="position:absolute;left:10px;top:60px;width:100px;height:30px">go</button>
<script>
console.log("ready");
document.getElementById("b").onclick = function () {
  var pw = document.getElementById("pw");
  console.log("late:" + pw.value);
  pw.value = "";
};
</script></body></html>"#;

#[tokio::test]
async fn a_secret_cleared_after_it_was_logged_stays_masked() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(CLEARED_PAGE)).await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "go").await);
    ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    answered(
        &port,
        json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#b"}}),
    )
    .await;
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(50));
    let mut logs = Value::Null;
    for _ in 0..200 {
        tick.tick().await;
        let (_, read) = ok_parts(send(&port, json!({"op": "logs", "tabRef": tab})).await);
        logs = read.unwrap();
        if entries(&logs)
            .iter()
            .any(|e| e["text"].as_str().is_some_and(|t| t.starts_with("late:")))
        {
            break;
        }
    }
    let late = entries(&logs)
        .into_iter()
        .find(|e| e["text"].as_str().is_some_and(|t| t.starts_with("late:")))
        .unwrap_or_else(|| panic!("{logs}"));
    // The field is empty now, but the value the page held when it logged it is still masked.
    assert!(
        !late["text"].as_str().unwrap().contains("hunter2secret"),
        "{late}"
    );
    port.shutdown().await;
}

#[test]
fn log_text_is_scrubbed_like_the_helper() {
    use super::ops_logs::{scrub_log_url, scrub_text};
    assert_eq!(
        scrub_text("at https://a.example/app.js:10:5 then", None),
        "at https://a.example/app.js:10:5 then"
    );
    assert_eq!(
        scrub_text("img data:image/png;base64,AAAABBBB end", None),
        "img data:image/png,… end"
    );
    assert_eq!(scrub_text("raw data:,hello", None), "raw data:,…");
    assert_eq!(
        scrub_log_url("https://u:p@h.example/p?a=1&b=2#x", None),
        "https://h.example/p?a=&b="
    );
    assert_eq!(scrub_log_url("not a url", None), "");
    assert_eq!(scrub_text("go ftp:// now", None), "go ftp:// now");
}

#[test]
fn the_ring_drops_old_entries_and_reads_page_by_page() {
    use super::ops_logs::{LOG_BUFFER_LIMIT, LogBuffer, finalize_buffer};
    let mut buffer = LogBuffer::default();
    for i in 0..LOG_BUFFER_LIMIT + 5 {
        buffer.record(
            "Runtime.consoleAPICalled",
            &json!({"type": "log", "args": [{"type": "string", "value": format!("line {i}")}]}),
        );
    }
    let logs = finalize_buffer(&buffer, 0);
    assert_eq!(logs["dropped"], 5);
    assert_eq!(entries(&logs).len(), 100);
    assert_eq!(logs["omitted"], LOG_BUFFER_LIMIT - 100);
    assert_eq!(logs["truncated"], true);
    assert_eq!(entries(&logs)[0]["text"], "line 5");
    assert_eq!(logs["next"], 105);
    let rest = finalize_buffer(&buffer, (LOG_BUFFER_LIMIT + 5 - 2) as u64);
    assert_eq!(entries(&rest).len(), 2);
    assert_eq!(rest["truncated"], false);
}

#[tokio::test]
async fn logs_carry_console_exceptions_and_failed_requests_redacted() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(std::sync::Arc::new(|path: &str| match path {
        "/missing" => (
            "text/plain".to_owned(),
            vec![(":status".to_owned(), "404 Not Found".to_owned())],
            String::new(),
        ),
        _ => html_reply(LOG_PAGE),
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let read = || async {
        let (_, logs) = ok_parts(send(&port, json!({"op": "logs", "tabRef": tab})).await);
        logs.unwrap()
    };
    let complete = |logs: &Value| {
        let all = entries(logs);
        all.iter().any(|e| e["kind"] == "exception")
            && all.iter().any(|e| e["kind"] == "network_failed")
    };
    // Bounded poll (10 s) until the asynchronous entries (exception, failed request) arrived.
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(50));
    let mut logs = Value::Null;
    for _ in 0..200 {
        tick.tick().await;
        logs = read().await;
        if complete(&logs) {
            break;
        }
    }
    assert!(complete(&logs), "{logs}");
    assert_eq!(logs["version"], 1);
    assert_eq!(logs["ref"], tab);
    let all = entries(&logs);
    let text_of = |kind: &str, needle: &str| {
        all.iter()
            .find(|e| e["kind"] == kind && e["text"].as_str().unwrap().contains(needle))
            .unwrap_or_else(|| panic!("no {kind} with {needle}: {logs}"))
            .clone()
    };
    assert_eq!(text_of("console.log", "hello")["text"], "hello 42");
    text_of("console.warn", "careful");
    // URLs keep their query keys only, never credentials or fragments (a line:col after a query or
    // fragment goes with it, as in the helper).
    let url = text_of("console.log", "see ")["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(url, "see https://example.com/cb?code=&state= now");
    assert!(
        !url.contains("abc123") && !url.contains("pass") && !url.contains("frag"),
        "{url}"
    );
    // The page's own password value never comes back, even when the page logs it.
    let pw = text_of("console.log", "pw:")["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!pw.contains("hunter2secret"), "{pw}");
    assert!(
        text_of("exception", "boom")["text"]
            .as_str()
            .unwrap()
            .contains("boom")
    );
    let failed = all.iter().find(|e| e["kind"] == "network_failed").unwrap();
    assert_eq!(failed["network"]["method"], "GET");
    assert_eq!(failed["network"]["status"], 404);
    assert!(
        failed["network"]["url"]
            .as_str()
            .unwrap()
            .ends_with("/missing")
    );
    assert_eq!(failed["text"], "HTTP 404");
    // Sequence numbers rise; since=next answers nothing new.
    let seqs: Vec<u64> = all.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    assert_eq!(logs["next"].as_u64(), seqs.last().copied());
    let (_, later) = answered(
        &port,
        json!({"op": "logs", "tabRef": tab, "since": logs["next"]}),
    )
    .await;
    let later = later.unwrap();
    assert!(entries(&later).is_empty(), "{later}");
    assert_eq!(later["next"], logs["next"]);
    assert_eq!(
        (later["dropped"].as_u64(), later["truncated"].as_bool()),
        (Some(0), Some(false))
    );
    port.shutdown().await;
}

/// Past the cap the request tracked longest is forgotten; every newer one still names its failure.
#[test]
fn tracked_requests_are_dropped_oldest_first() {
    use super::ops_logs::{LogBuffer, finalize_buffer};
    let mut buffer = LogBuffer::default();
    let start = |buffer: &mut LogBuffer, id: &str| {
        let url = format!("https://a.example/{id}");
        buffer.record(
            "Network.requestWillBeSent",
            &json!({"requestId": id, "request": {"method": "GET", "url": url}}),
        );
    };
    for i in 0..1024 {
        start(&mut buffer, &format!("r{i}"));
    }
    // A redirect reuses its request id: it is tracked anew, not twice.
    start(&mut buffer, "r0");
    start(&mut buffer, "r1024");
    for id in ["r0", "r1", "r2", "r1024"] {
        buffer.record(
            "Network.loadingFailed",
            &json!({"requestId": id, "errorText": "net::ERR_FAILED"}),
        );
    }
    let urls: Vec<Value> = entries(&finalize_buffer(&buffer, 0))
        .iter()
        .map(|e| e["network"]["url"].clone())
        .collect();
    assert_eq!(
        urls,
        [
            "https://a.example/r0",
            "https://a.example/r2",
            "https://a.example/r1024"
        ]
    );
}

#[test]
fn console_kinds_are_the_desktops_and_a_canceled_request_is_no_failure() {
    use super::ops_logs::{LogBuffer, finalize_buffer};
    let mut buffer = LogBuffer::default();
    let types = [
        "log", "info", "warning", "warn", "error", "assert", "debug", "trace", "table",
    ];
    for kind in types {
        let args = json!([{"type": "string", "value": kind}]);
        buffer.record(
            "Runtime.consoleAPICalled",
            &json!({"type": kind, "args": args}),
        );
    }
    for (id, canceled) in [("1", json!(true)), ("2", json!(false)), ("3", Value::Null)] {
        let request = json!({"method": "GET", "url": format!("https://a.example/{id}")});
        buffer.record(
            "Network.requestWillBeSent",
            &json!({"requestId": id, "request": request}),
        );
        let failure =
            json!({"requestId": id, "errorText": "net::ERR_ABORTED", "canceled": canceled});
        buffer.record("Network.loadingFailed", &failure);
        // Its end was seen either way: a second one names no known request.
        buffer.record("Network.loadingFailed", &json!({"requestId": id}));
    }
    let logs = finalize_buffer(&buffer, 0);
    let kinds: Vec<Value> = entries(&logs).iter().map(|e| e["kind"].clone()).collect();
    let expected = [
        "console.log",
        "console.info",
        "console.warn",
        "console.warn",
        "console.error",
        "console.error",
        "console.debug",
        "console.debug",
        "console.log",
        "network_failed",
        "network_failed",
    ];
    assert_eq!(kinds, expected);
    let urls: Vec<Value> = entries(&logs)
        .iter()
        .filter_map(|e| e.pointer("/network/url").cloned())
        .collect();
    assert_eq!(urls, ["https://a.example/2", "https://a.example/3"]);
}

/// Three console lines of the tab in a scripted browser, logged at these times.
async fn logged_at(times: &[f64]) -> super::ops::observe_tests::Fixture {
    let fixture = super::ops::observe_tests::scripted("https://app.example/", |_, _| None).await;
    fixture.handle.with_tab(|t| {
        for at in times {
            let args = json!([{"type": "string", "value": format!("at {at}")}]);
            let line = json!({"type": "log", "timestamp": at, "args": args});
            t.logs.record("Runtime.consoleAPICalled", &line);
        }
    });
    fixture
}

#[tokio::test]
async fn logs_can_start_at_a_time() {
    let fixture = logged_at(&[1000.0, 2000.0, 3000.0]).await;
    let read = |request: Value| {
        let handle = fixture.handle.clone();
        async move { super::ops_logs::run(&handle, request.as_object().unwrap()).await }
    };
    let seqs = |outcome: &Value| -> Vec<u64> {
        let all = entries(&outcome["value"]);
        all.iter().map(|e| e["seq"].as_u64().unwrap()).collect()
    };
    for (request, expected) in [
        (json!({}), vec![1, 2, 3]),
        (json!({"sinceTimestampMs": 2000}), vec![2, 3]),
        (json!({"sinceTimestampMs": 2001}), vec![3]),
        (json!({"sinceTimestampMs": 1000, "since": 2}), vec![3]),
        (json!({"sinceTimestampMs": null}), vec![1, 2, 3]),
        (json!({"sinceTimestampMs": 9000}), vec![]),
    ] {
        assert_eq!(seqs(&read(request.clone()).await), expected, "{request}");
    }
    for bad in [json!("2000"), json!(-1), json!(1.5), json!(1u64 << 60)] {
        let outcome = read(json!({"sinceTimestampMs": bad})).await;
        assert_eq!(outcome["reason"], "params_not_allowed", "{bad}");
    }
}

/// Turning the console on is visible to the page, so a person's own Chrome tab never gets it: the answer says that
/// its console is missing instead of looking like a page that logged nothing.
#[tokio::test]
async fn an_attached_chrome_tab_says_its_console_is_unavailable() {
    let mut fixture = logged_at(&[]).await;
    let request = serde_json::Map::new();
    let headless = super::ops_logs::run(&fixture.handle, &request).await;
    assert_eq!(headless["value"].get("consoleUnavailable"), None);
    let analysis = super::ops_network::run(&fixture.handle, "analyze", &request).await;
    assert_eq!(analysis["value"].get("consoleUnavailable"), None);
    let asked = fixture.transport.sent("Runtime.enable");
    fixture.handle.external_tab_id = Some(7);
    fixture.handle.with_tab(|t| t.external_tab_id = Some(7));
    let attached = super::ops_logs::run(&fixture.handle, &request).await;
    assert_eq!(attached["value"]["consoleUnavailable"], true, "{attached}");
    let analysis = super::ops_network::run(&fixture.handle, "analyze", &request).await;
    assert_eq!(analysis["value"]["consoleUnavailable"], true, "{analysis}");
    assert_eq!(fixture.transport.sent("Runtime.enable"), asked);
    // What the browser itself says about the page is there, and nothing about a frame of another site.
    for told in [
        json!({"timestamp": 5, "level": "error", "text": "Told."}),
        json!({"timestamp": 6, "level": "warning", "text": "Told."}),
        json!({"timestamp": 7}),
    ] {
        let told = json!({"entry": told});
        let record = |t: &mut _| super::ops_logs::record_browser_message(t, &told);
        fixture.handle.with_tab(record);
    }
    let logs = super::ops_logs::run(&fixture.handle, &request).await["value"].clone();
    let kinds: Vec<_> = entries(&logs).iter().map(|e| e["kind"].clone()).collect();
    assert_eq!(kinds, ["console.error", "console.warn"], "{logs}");
    assert_eq!(logs["dropped"], 1);
}
