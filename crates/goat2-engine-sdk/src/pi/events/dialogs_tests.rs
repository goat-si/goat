//! Field-level cases of the dialogs an engine describes with fields.
use super::*;
use goat2_contracts::ThreadId;

fn translator(driver: &'static str) -> Translator {
    Translator::new(
        ThreadId::from("test"),
        "session".into(),
        driver,
        driver.into(),
    )
}

fn prompt(permission: &str, patterns: Value, extra: Value) -> Value {
    let mut event = json!({
        "type": "extension_ui_request",
        "id": "p",
        "method": "select",
        "title": format!("Permission required: {permission}\n\nPatterns:\n  - x"),
        "options": ["Allow once", "Allow always", "Deny", "Deny with feedback"],
        "toolCallId": "call",
        "permissionRequest": {"permission": permission, "patterns": patterns, "pendingRejectCount": 0},
    });
    for (name, value) in extra.as_object().unwrap() {
        event[name] = value.clone();
    }
    event
}

#[test]
fn a_structured_permission_is_an_approval_except_on_pi() {
    for driver in ["omo", "mhc"] {
        let read = translator(driver)
            .permission_prompt(&prompt("read", json!(["a.txt"]), json!({})))
            .unwrap();
        assert_eq!(read.kind, ProviderRequestKind::FileRead, "{driver}");
        assert_eq!(read.call.as_deref(), Some("call"));
    }
    let read = prompt("read", json!(["a.txt"]), json!({}));
    assert!(translator("pi").permission_prompt(&read).is_none());
    // The title alone is a permission prompt for mhc only, as before.
    let mut titled = prompt("edit", json!(["a"]), json!({}));
    titled.as_object_mut().unwrap().remove("permissionRequest");
    assert!(translator("omo").permission_prompt(&titled).is_none());
    assert!(translator("mhc").permission_prompt(&titled).is_some());
}

#[test]
fn a_permission_answer_uses_the_option_ids_and_never_allow_always() {
    let event = prompt(
        "edit",
        json!(["a"]),
        json!({"optionIds":["once","always","no","no-why"]}),
    );
    let found = translator("omo").permission_prompt(&event).unwrap();
    assert_eq!((found.allow.as_str(), found.deny.as_str()), ("once", "no"));
    // Without both answers it stays a plain choice, which a person can still answer.
    for options in [json!(["Yes", "Deny"]), json!(["Allow once"]), json!(null)] {
        let event = prompt("edit", json!(["a"]), json!({ "options": options }));
        assert!(translator("omo").permission_prompt(&event).is_none());
    }
}

#[test]
fn only_a_scope_the_card_shows_is_remembered() {
    let cacheable = |permission: &str, patterns: Value, preview: Option<&str>| {
        let mut event = prompt(permission, patterns, json!({}));
        if let Some(text) = preview {
            event["permissionRequest"]["preview"] = json!({"language":"x","text":text});
        }
        translator("omo")
            .permission_prompt(&event)
            .unwrap()
            .cacheable
    };
    assert!(cacheable("edit", json!(["src/a.rs"]), None));
    assert!(cacheable("read", json!(["src/*"]), None));
    assert!(cacheable("bash", json!(["git"]), Some("git status")));
    for (permission, patterns, preview) in [
        ("edit", json!(["*"]), None),
        ("edit", json!(["a", "**/*"]), None),
        ("edit", json!([]), None),
        ("bash", json!(["git"]), None),
        ("eval", json!(["js"]), Some("run()")),
        ("task", json!(["build"]), None),
        ("external_directory", json!(["/etc/*"]), None),
        ("mcp__goat__goat_screen_run", json!(["x"]), Some("x")),
    ] {
        assert!(
            !cacheable(permission, patterns.clone(), preview),
            "{permission} {patterns}"
        );
    }
}

#[test]
fn the_remembered_key_is_the_whole_request_but_not_the_queue_length() {
    let key = |text: &str, waiting: u32| {
        let mut event = prompt("bash", json!(["git"]), json!({}));
        event["permissionRequest"]["preview"] = json!({"language":"bash","text":text});
        event["permissionRequest"]["pendingRejectCount"] = json!(waiting);
        translator("omo").permission_prompt(&event).unwrap().key
    };
    assert_eq!(key("git status", 0), key("git status", 3));
    assert_ne!(key("git status", 0), key("git push", 0));
}

#[test]
fn a_reply_needs_an_answer_and_keeps_typed_words() {
    let asked = |count: usize| {
        let questions: Vec<Value> = (1..=count)
            .map(|n| json!({"id":format!("q{n}"),"question":"?","options":[{"label":"A"},{"label":"B"}]}))
            .collect();
        asked_questions(&json!({"method":"question","questions":questions})).unwrap()
    };
    let reply = |count, outcome, text: Option<&str>, answers: Value| {
        question_reply(
            &asked(count),
            &RequestAnswer {
                outcome,
                text: text.map(str::to_owned),
                answers: answers.as_object().cloned(),
            },
        )
    };
    let answered = || RequestOutcome::Answered;
    let cancelled = json!({"cancelled": true});
    assert_eq!(
        reply(2, answered(), None, json!({"q2":["B"]})),
        json!({"answers":{"q2":{"selected":["B"]}}})
    );
    // Text alone answers a single question, and is a comment on several.
    assert_eq!(
        reply(1, answered(), Some("A"), json!(null)),
        json!({"answers":{"q1":{"selected":["A"]}}})
    );
    assert_eq!(
        reply(1, answered(), Some("mine"), json!({"q1":"mine"})),
        json!({"answers":{"q1":{"selected":[],"text":"mine"}}})
    );
    assert_eq!(
        reply(2, answered(), Some("both"), json!(null)),
        json!({"answers":{},"comment":"both"})
    );
    assert_eq!(
        reply(2, answered(), Some("  "), json!({"q1":""})),
        cancelled
    );
    assert_eq!(
        reply(1, RequestOutcome::Cancel, None, json!({"q1":"A"})),
        cancelled
    );
}

#[test]
fn questions_that_cannot_be_answered_are_not_shown() {
    for questions in [
        json!(null),
        json!([]),
        json!([{"question":"no id"}]),
        json!([{"id":"q","question":" "}]),
        json!([{"id":"q","question":"a"},{"id":"q","question":"b"}]),
        json!([{"id":"q","question":"a","options":[{"description":"no label"}]}]),
    ] {
        let event = json!({"id":"x","method":"question","questions":questions});
        assert_eq!(asked_questions(&event), None, "{event}");
        let reply = unattended(&event, String::new).unwrap().reply;
        assert_eq!(reply.unwrap()["cancelled"], true, "{event}");
    }
}

#[test]
fn only_a_trailing_call_line_of_a_confirm_is_taken() {
    let confirm =
        |message: &str| json!({"method":"confirm","title":"Allow bash?","message":message});
    let mut record = confirm("run\n\nGOAT call: a\n\nGOAT call: b");
    assert_eq!(take_call_id(&mut record).as_deref(), Some("b"));
    assert_eq!(record["message"], "run\n\nGOAT call: a");
    for message in ["run", "run\n\nGOAT call: ", "run\n\nGOAT call: a\nmore"] {
        let mut record = confirm(message);
        assert_eq!(take_call_id(&mut record), None);
        assert_eq!(record["message"], message);
    }
    let mut other = confirm("run\n\nGOAT call: a");
    other["title"] = json!("Deploy now?");
    assert_eq!(take_call_id(&mut other), None, "not GOAT's question");
}
