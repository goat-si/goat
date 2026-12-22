//! Wave 21-R R4: visible reply text, tool payloads and the usage limit card on a thread page.

use super::wire_project_thread_page_json;
use serde_json::{Value, json};

const ECHO: &str = "NO_REPLY\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST>\nThe result is ready.";
const ANSWER: &str = "The result is ready.";

fn project(page: Value, options: Value) -> Value {
    let out = wire_project_thread_page_json(page.to_string(), Some(options.to_string()))
        .expect("page projects");
    serde_json::from_str(&out).expect("valid JSON")
}

fn texts(page: &Value) -> Vec<&str> {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["text"].as_str())
        .collect()
}

fn assistant(seq: u64, text: &str) -> Value {
    json!({"seq": seq, "type": "item.completed", "runId": "r1", "item": {
        "type": "assistant_message", "id": format!("a{seq}"), "messageId": format!("a{seq}"), "text": text}})
}

fn notified(seq: u64, text: &str) -> Value {
    json!({"seq": seq, "type": "user.notified", "runId": "r1", "kind": "result", "source": "session", "text": text})
}

#[test]
fn mobile_wire_page_shows_the_answer_after_an_echo_once() {
    let page = project(
        json!({"lines": [assistant(1, ECHO), notified(2, ANSWER)]}),
        json!({}),
    );
    assert_eq!(texts(&page), [ANSWER]);
    assert_eq!(
        page["items"][0]["projectedEvent"]["item"]["text"],
        json!(ECHO)
    );

    let page = project(json!({"lines": [notified(1, ECHO)]}), json!({}));
    assert_eq!(texts(&page), [ANSWER]);

    let legacy = json!({"lines": [{"seq": 1, "type": "assistant", "id": "l", "text": ECHO}]});
    assert_eq!(texts(&project(legacy, json!({}))), [ANSWER]);
}

#[test]
fn mobile_wire_page_drops_an_envelope_only_reply_but_keeps_the_notification() {
    let envelope = "<remote_reports>\nThread a (completed): ok\n</remote_reports>";
    let page = project(
        json!({"lines": [assistant(1, envelope), notified(2, "Deploy finished.")]}),
        json!({}),
    );
    assert_eq!(texts(&page), ["Deploy finished."]);
    let page = project(json!({"lines": [notified(1, envelope)]}), json!({}));
    assert_eq!(texts(&page), Vec::<&str>::new());
}

#[test]
fn mobile_wire_page_keeps_attachments_of_a_silent_reply_without_its_marker() {
    let mut line = assistant(1, "NO_REPLY");
    line["item"]["attachments"] = json!([{"id": "att-1", "mimeType": "image/png"}]);
    let page = project(json!({"lines": [line]}), json!({}));
    assert_eq!(texts(&page), [""]);
    assert_eq!(
        page["items"][0]["attachments"].as_array().map(Vec::len),
        Some(1)
    );
}

#[test]
fn mobile_wire_page_keeps_raw_text_when_placeholders_are_not_suppressed() {
    let options = json!({"suppressPlaceholders": false});
    let page = project(json!({"lines": [assistant(1, ECHO)]}), options.clone());
    assert_eq!(texts(&page), [ECHO]);
    let page = project(
        json!({"lines": [assistant(1, "NO_REPLY"), notified(2, "NO_REPLY")]}),
        options,
    );
    assert_eq!(texts(&page), ["NO_REPLY"]);
}

#[test]
fn mobile_wire_page_sanitizes_the_streaming_tail() {
    let running = |lines: Vec<Value>, live: &str| {
        let mut all = vec![json!({"seq": 1, "type": "run.started", "runId": "r1"})];
        all.extend(lines);
        project(
            json!({"lines": all}),
            json!({"activeMarkdownOverride": live}),
        )
    };
    assert_eq!(texts(&running(vec![], ECHO)), [ANSWER]);
    assert_eq!(texts(&running(vec![], "Done.\nuser\n<USER_RE")), ["Done."]);
    let held = running(vec![], "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watch");
    assert_eq!(texts(&held), Vec::<&str>::new());
    // The completed answer already shows this text, so no second bubble appears.
    assert_eq!(texts(&running(vec![assistant(2, ECHO)], ECHO)), [ANSWER]);
}

#[test]
fn mobile_wire_page_items_carry_tool_input_and_output() {
    let page = project(
        json!({"lines": [{"seq": 1, "type": "item.completed", "runId": "r1", "item": {
            "type": "dynamic_tool", "id": "t", "toolName": "read", "input": {"path": "/a"}, "output": "ok"}}]}),
        json!({}),
    );
    let item = &page["items"][0]["projectedEvent"]["item"];
    assert_eq!(item["input"], json!({"path": "/a"}));
    assert_eq!(item["output"], json!("ok"));
}

#[test]
fn mobile_wire_page_carries_the_usage_limit_card_of_its_own_lines() {
    let lines = json!([
        {"seq": 1, "type": "request.opened", "requestId": "usage_limit:1:r1", "kind": "usage_limit",
         "summary": "Limited", "expiresAt": "2026-12-02T00:00:00Z"},
        {"seq": 2, "type": "run.finished", "runId": "r1", "outcome": "failed"},
    ]);
    let page = project(json!({"lines": lines}), json!({}));
    let card = &page["metadata"]["usageLimitRecovery"];
    assert_eq!(card["requestId"], json!("usage_limit:1:r1"));
    assert_eq!(card["runId"], json!("r1"));
    assert_eq!(card["canSchedule"], json!(true));
    assert_eq!(card["guidanceOnly"], json!(false));

    let fork = project(
        json!({"lines": [], "inheritedHistory": {"status": "ready", "segments": [{"lines": lines}]}}),
        json!({}),
    );
    assert!(fork["metadata"]["inheritedLineCount"].as_u64() > Some(0));
    assert_eq!(fork["metadata"]["usageLimitRecovery"], Value::Null);
}

#[test]
fn mobile_wire_page_keeps_a_notification_that_says_more_than_the_reply() {
    let page = project(
        json!({"lines": [assistant(1, "OK"), notified(2, "OK, but the deploy FAILED")]}),
        json!({}),
    );
    assert_eq!(texts(&page), ["OK", "OK, but the deploy FAILED"]);
}

#[test]
fn mobile_wire_page_drops_a_notification_only_when_replies_cover_it() {
    let shown = |lines: Value| {
        let page = project(json!({"lines": lines}), json!({}));
        texts(&page)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let failed = "Done.\nBut the deploy FAILED.";
    assert_eq!(
        shown(json!([assistant(1, "Done."), notified(2, failed)])),
        ["Done.", failed]
    );
    assert_eq!(
        shown(json!([
            assistant(1, "First."),
            assistant(2, "Second."),
            notified(3, "First.\n\nSecond.")
        ])),
        ["First.", "Second."]
    );
}
