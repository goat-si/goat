use super::*;
use goat2_contracts::{HostFrame, sealed_push::SealedPushPayload};
use serde_json::{Value, json};

fn golden() -> Value {
    serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/phone_alert_content_v1.json"
    ))
    .unwrap()
}

fn cases(name: &str) -> Vec<Value> {
    golden()[name].as_array().unwrap().clone()
}

fn text<'a>(case: &'a Value, member: &str) -> &'a str {
    case[member].as_str().unwrap()
}

#[test]
fn summaries_match_the_golden_file() {
    for case in cases("summaries") {
        assert_eq!(
            summary(text(&case, "text")).as_deref(),
            case["body"].as_str(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn request_text_matches_the_golden_file() {
    for case in cases("requests") {
        let (body, cut) = exact_text(text(&case, "text"));
        if let Some(expected) = case["body"].as_str() {
            assert_eq!(body.as_deref(), Some(expected), "{}", case["name"]);
        }
        assert_eq!(cut, case["bodyCut"], "{}", case["name"]);
    }
}

#[test]
fn causes_match_the_golden_file() {
    for case in cases("causes") {
        let failure = AlertContent::failure(case["reason"].as_str());
        assert_eq!(
            failure.detail.as_ref().map(|d| d.as_str()),
            case["detail"].as_str(),
            "{}",
            case["name"]
        );
        if let Some(body) = case["body"].as_str() {
            assert_eq!(failure.body.as_deref(), Some(body), "{}", case["name"]);
        }
    }
}

/// The phones read the same alerts: each one is a frame this host can send, and fits a sealed push.
#[test]
fn golden_alerts_are_frames_and_sealed_payloads() {
    for case in cases("alerts") {
        let frame: HostFrame = serde_json::from_value(case["frame"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&frame).unwrap(),
            case["frame"],
            "{}",
            case["name"]
        );
        let mut sealed = json!({
            "v": 1, "op": "alert", "structuralKey": "env:e/thr:thr_1", "environmentId": "e", "tsMs": 1, "ttlSec": 1
        });
        for (from, to) in [
            ("eventId", "eventId"),
            ("kind", "kind"),
            ("threadId", "threadId"),
            ("botId", "botId"),
            ("requestId", "requestId"),
            ("title", "title"),
            ("subtitle", "subtitle"),
            ("preview", "body"),
            ("detail", "detail"),
            ("bodyCut", "bodyCut"),
        ] {
            if let Some(value) = case["frame"].get(from) {
                sealed[to] = value.clone();
            }
        }
        let payload: SealedPushPayload = serde_json::from_value(sealed).unwrap();
        assert!(payload.is_valid(), "{}", case["name"]);
    }
}

/// What a person approves on the phone is the request, or the alert says it is not.
#[test]
fn request_text_is_the_request_or_marked_as_cut() {
    let pieces = [
        "rm -rf",
        " ",
        "  ",
        "\n",
        "\t",
        "~/old_build",
        "a_b",
        "*",
        "**",
        "__x__",
        "~~",
        "`c`",
        "한글",
        "👨‍👩‍👧",
        "\u{200b}",
        "\u{202e}",
        "\u{feff}",
        "\r\n",
        "\r",
        "\u{7}",
        "sk-ant-api03-",
        "[link](https://example.test)",
        "…",
        "\u{a0}",
        "e\u{301}",
    ];
    // A fixed linear congruential sequence: the same inputs every run.
    let mut seed: u32 = 7;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as usize % n
    };
    for _ in 0..5000 {
        let asked: String = (0..next(40)).map(|_| pieces[next(pieces.len())]).collect();
        let (body, cut) = exact_text(&asked);
        let shown = body.unwrap_or_default();
        assert!(shown.len() <= MAX_SEALED_PUSH_BODY_BYTES, "{asked:?}");
        if !cut {
            assert_eq!(shown, asked.trim(), "{asked:?}");
        }
    }
}

#[test]
fn a_secret_across_the_cut_never_shows_in_part() {
    let key = format!("sk-ant-api03-{}", "A1b2C3d4".repeat(12));
    for filler in [SCAN_BYTES - 60, SCAN_BYTES - 10, READ_BYTES - 60] {
        let reply = format!("{}\n{key} is the key.", "\n".repeat(filler));
        assert!(!readable(&reply).contains("sk-ant"), "{filler}");
    }
    let (body, cut) = exact_text(&format!("curl -H 'x-api-key: {key}'"));
    assert!(cut && !body.unwrap().contains("A1b2"));
    // Split by something that is taken out later.
    let (body, cut) = exact_text(&key.replace("ant-api03", "ant\u{200b}-api03"));
    assert!(cut && !body.unwrap().contains("A1b2"));
    let split = key.replace("ant-api03", "**ant**-api03");
    assert!(
        !summary(&format!("The key is {split} now."))
            .unwrap()
            .contains("A1b2")
    );
}

#[test]
fn joiners_and_carriage_returns_are_never_hidden() {
    for (asked, hidden) in [
        ("Ship 👨‍👩‍👧 build?", false),
        ("Ship ❤️ build?", false),
        ("Ship 👨\u{200d}\u{200d}\u{200d} build?", true),
        ("Ship ❤\u{fe0f}\u{fe0f} build?", true),
        ("rm a\r\nrm b", true),
    ] {
        assert_eq!(exact_text(asked).1, hidden, "{asked:?}");
    }
}

#[test]
fn a_summary_keeps_whole_characters_and_its_limits() {
    for unit in ["가", "👨‍👩‍👧", "🇰🇷", "e\u{301}", "漢"] {
        let shown = summary(&unit.repeat(300)).unwrap();
        assert!(shown.len() <= MAX_SEALED_PUSH_BODY_BYTES && columns(&shown) <= BODY_COLUMNS);
        assert_eq!(shown.trim_end_matches('…').replace(unit, ""), "", "{unit}");
    }
    assert_eq!(
        name(&"가".repeat(60)).unwrap(),
        format!("{}…", "가".repeat(19))
    );
    assert_eq!(name("  Fix\nthe  build "), Some("Fix the build".into()));
}

fn approval(change: impl FnOnce(&mut Value, &mut Value)) -> AlertContent {
    let mut body = json!({ "type": "approval_request", "requestId": "r", "requestKind": "command",
        "prompt": "rm -rf ~/old_build", "exact": true });
    let mut request = json!({ "requestId": "r", "runId": "run_1", "itemId": "i", "kind": "approval",
        "summary": "rm -rf ~/old_build" });
    change(&mut request, &mut body);
    let mut item = json!({ "id": "i", "threadId": "t", "runId": "run_1", "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 1, "status": "waiting",
        "title": null, "startedAt": null, "completedAt": null, "updatedAt": "2026-12-25T00:00:00Z" });
    item.as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    let line = json!({ "v": 1, "seq": 1, "at": "2026-12-25T00:00:00Z", "type": "item.completed", "runId": "run_1",
        "engineLocator": null, "item": item });
    // As the host writes it to the log.
    let mut line = serde_json::from_value(line).unwrap();
    goat2_host_kit::genui_sanitize::sanitize_log_line(&mut line);
    AlertContent::request(&serde_json::from_value(request).unwrap(), &[line])
}

#[test]
fn an_approval_is_whole_only_when_its_source_says_so() {
    let whole = approval(|_, _| {});
    assert_eq!(whole.body.as_deref(), Some("rm -rf ~/old_build"));
    assert!(!whole.body_cut);
    let reason = approval(|_, body| body["reason"] = json!("Free some space"));
    assert_eq!(
        reason.body.as_deref(),
        Some("rm -rf ~/old_build\nFree some space")
    );
    assert!(!reason.body_cut);
    let options = json!([{ "decision": "accept", "label": "Allow" }, { "decision": "decline", "label": "Deny" }]);
    assert!(!approval(|_, body| body["options"] = options).body_cut);
    type Change = fn(&mut Value, &mut Value);
    let not_whole: [(&str, Change); 9] = [
        ("a command that looks like a refused card", |_, body| {
            body["prompt"] = json!("echo ok\n```genui\nrm -rf x\n```")
        }),
        ("a fixed label", |_, body| {
            body["prompt"] = json!("OpenCode bash approval");
            body["exact"] = json!(false);
        }),
        ("no prompt", |_, body| body["prompt"] = json!(" ")),
        ("details elsewhere", |request, _| {
            request["context"] = json!("Deletes 3 folders")
        }),
        ("nothing to accept", |_, body| {
            body["options"] = json!([{ "decision": "decline", "label": "Decline" }])
        }),
        ("nothing to decline", |_, body| {
            body["options"] = json!([{ "decision": "accept", "label": "Allow" }])
        }),
        ("a warning", |_, body| {
            body["options"] = json!([{ "decision": "accept", "label": "Allow", "warning": "Runs outside the sandbox" },
                { "decision": "decline", "label": "Deny" }])
        }),
        ("a secret removed before the log", |_, body| {
            body["prompt"] = json!("curl -u [REDACTED] example.test")
        }),
        ("a long command", |_, body| {
            body["prompt"] = json!("echo a ".repeat(60))
        }),
    ];
    for (name, change) in not_whole {
        let content = approval(change);
        assert!(content.body_cut, "{name}");
        assert_eq!(content.detail, Some(PhoneAlertDetail::Approval));
    }
    assert!(
        approval(|request, _| request["itemId"] = json!("another")).body_cut,
        "no item"
    );
}

#[test]
fn an_agents_own_approval_is_whole_in_its_own_words() {
    let ask = |change: fn(&mut Value)| {
        let mut request = json!({ "requestId": "r", "runId": null, "itemId": null, "kind": "approval",
            "origin": "agent", "summary": "Post the release note?" });
        change(&mut request);
        AlertContent::request(&serde_json::from_value(request).unwrap(), &[]).body_cut
    };
    assert!(!ask(|_| {}));
    assert!(ask(|r| r["context"] = json!("It goes to every customer")));
    assert!(
        ask(|r| r["summary"] = json!("a".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS))),
        "cut without a mark"
    );
    assert!(ask(|r| r["origin"] = json!("engine")));
}

/// "Reply" is offered for a question whose text is whole (phone_alert_content_v1.json, alerts).
#[test]
fn a_question_takes_typed_words_only_when_they_reach_whoever_asked() {
    let ask = |origin: &str,
               item_id: Option<&str>,
               questions: usize,
               change: fn(&mut Value, &mut Value)| {
        let mut question =
            json!({ "id": "q", "header": "Branch", "question": "Which branch?", "options": [] });
        let mut item = json!({ "id": "i", "threadId": "t", "runId": "run_1", "providerThreadId": null, "providerTurnId": null,
            "nativeItemRef": null, "parentItemId": null, "ordinal": 1, "status": "waiting", "title": null, "startedAt": null,
            "completedAt": null, "updatedAt": "2026-12-25T00:00:00Z", "type": "user_input_request", "requestId": "r",
            "questions": [] });
        let mut request = json!({ "requestId": "r", "runId": "run_1", "itemId": item_id, "kind": "question", "origin": origin,
            "summary": "Which branch?" });
        change(&mut request, &mut question);
        item["questions"] = json!(vec![question; questions]);
        let line = json!({ "v": 1, "seq": 1, "at": "2026-12-25T00:00:00Z", "type": "item.completed", "runId": "run_1",
            "engineLocator": null, "item": item });
        let content = AlertContent::request(
            &serde_json::from_value(request).unwrap(),
            &[serde_json::from_value(line).unwrap()],
        );
        assert_eq!(content.body.as_deref(), Some("Which branch?"));
        assert_eq!(content.detail, Some(PhoneAlertDetail::Question));
        content.body_cut
    };
    let cut = |origin: &str, item_id: Option<&str>, questions: usize| {
        ask(origin, item_id, questions, |_, _| {})
    };
    assert!(!cut("agent", None, 1), "an agent's own words");
    assert!(
        !cut("agent", Some("i"), 1),
        "an agent's form of one question"
    );
    assert!(cut("agent", Some("i"), 2), "a form of two");
    assert!(cut("agent", Some("gone"), 1), "a form nobody can read");
    assert!(
        cut("engine", Some("i"), 1),
        "an engine needs the id of the question"
    );
    assert!(cut("engine", None, 1), "an engine without an item");
    let more = |change: fn(&mut Value, &mut Value)| ask("agent", Some("i"), 1, change);
    assert!(
        more(|r, _| r["context"] = json!("main is frozen")),
        "an explanation"
    );
    assert!(
        more(|_, q| q["question"] = json!("Which branch, and why?")),
        "other words in the form"
    );
    assert!(
        more(|_, q| q["options"] = json!([{ "label": "main", "description": "" }])),
        "choices that are not on screen"
    );
}
