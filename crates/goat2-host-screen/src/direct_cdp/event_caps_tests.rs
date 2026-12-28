//! Page-made text in console and exception events is cut before the event waits for its handler.

use super::stability::WsInstanceGuard;
use super::transport::CdpConnection;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

const CAP: usize = 64 * 1024;

/// The params of one event as they leave the connection's reader.
async fn received(method: &str, params: Value) -> Value {
    let (ours, mut browser) = tokio::io::duplex(1 << 20);
    let (from, to) = tokio::io::split(ours);
    let (_connection, mut events) =
        CdpConnection::over_pipe_guarded(from, to, WsInstanceGuard::new());
    let frame = format!("{}\0", json!({"method": method, "params": params}));
    let sent = tokio::spawn(async move {
        browser.write_all(frame.as_bytes()).await.unwrap();
        browser
    });
    let event = events.recv().await.unwrap();
    assert_eq!(event.method, method);
    sent.await.unwrap();
    event.params
}

fn strings(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) => vec![text],
        Value::Array(items) => items.iter().flat_map(strings).collect(),
        Value::Object(fields) => fields.values().flat_map(strings).collect(),
        _ => Vec::new(),
    }
}

#[tokio::test]
async fn every_string_of_a_console_event_is_capped() {
    let huge = "x".repeat(300_000);
    let params = json!({
        "type": "error", "executionContextId": 3, "timestamp": 1234.5,
        "args": [
            {"type": "string", "value": huge},
            {"type": "object", "subtype": "error", "className": "Error", "description": huge,
             "preview": {"type": "object", "subtype": "error", "description": huge,
                         "properties": [{"name": "message", "type": "string", "value": huge}]}},
            {"type": "object", "subtype": "map", "description": "Map(1)",
             "preview": {"entries": [{"key": {"description": huge}, "value": {"subtype": "regexp", "description": huge}}]}},
            {"type": "object", "subtype": "regexp", "description": huge},
        ],
        "stackTrace": {"callFrames": [{"functionName": huge, "url": huge, "lineNumber": 1}]},
    });
    let got = received("Runtime.consoleAPICalled", params).await;
    let lengths: Vec<usize> = strings(&got).iter().map(|s| s.len()).collect();
    assert_eq!(lengths.iter().max(), Some(&CAP));
    assert_eq!(lengths.iter().filter(|n| **n == CAP).count(), 9);
    assert_eq!(
        (&got["type"], &got["executionContextId"]),
        (&json!("error"), &json!(3))
    );
    assert_eq!(got["args"][2]["description"], "Map(1)");
}

#[tokio::test]
async fn exceptions_are_capped_and_other_events_are_not() {
    let huge = "x".repeat(300_000);
    let details = json!({"exceptionDetails": {"text": huge, "url": huge, "exception": {"className": "Error", "description": huge}}});
    let got = received("Runtime.exceptionThrown", details.clone()).await;
    let longest = strings(&got).iter().map(|s| s.len()).max();
    assert_eq!(longest, Some(CAP));
    assert_eq!(got["exceptionDetails"]["exception"]["className"], "Error");
    assert_eq!(
        received("Page.frameNavigated", details.clone()).await,
        details
    );
}

#[tokio::test]
async fn a_cut_never_splits_a_character() {
    for (lead, character) in [
        ("", "\u{1F600}"),
        ("a", "\u{1F600}"),
        ("", "한"),
        ("a", "é"),
    ] {
        let text = format!("{lead}{}", character.repeat(CAP));
        let params = json!({"type": "log", "args": [{"type": "string", "value": text}]});
        let got = received("Runtime.consoleAPICalled", params).await;
        let kept = got["args"][0]["value"].as_str().unwrap();
        let whole = (CAP - lead.len()) / character.len();
        assert_eq!(kept, format!("{lead}{}", character.repeat(whole)));
    }
}

#[tokio::test]
async fn one_event_stays_small_however_many_values_it_has() {
    for (count, length) in [(200, 100_000), (60_000, 1_000), (500_000, 1)] {
        let args = vec![json!({"type": "string", "value": "x".repeat(length)}); count];
        let params = json!({"args": args, "type": "warning", "executionContextId": 1});
        let got = received("Runtime.consoleAPICalled", params).await;
        assert_eq!(
            (&got["type"], &got["executionContextId"]),
            (&json!("warning"), &json!(1))
        );
        let size = got.to_string().len();
        assert!(size < 11 * 1024 * 1024 / 10, "{count} x {length}: {size}");
        // A string is there up to the cap or not at all: a shorter cut could show a part of a secret.
        let args = got["args"].as_array().unwrap().iter();
        let shown: Vec<&str> = args
            .filter_map(|a| a["value"].as_str())
            .filter(|v| v.starts_with('x'))
            .collect();
        assert!(
            !shown.is_empty() && shown.iter().all(|v| v.len() == length.min(CAP)),
            "{count} x {length}"
        );
    }
}
