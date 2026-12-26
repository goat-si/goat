//! #7241: no single event can be too large for the log. Whatever an engine or the host puts on one
//! event, the line stays within the limit, the thread takes the next write, and an item that was
//! cut on its line is kept whole in its blobs.

mod common;

use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;
use serde_json::{Value, json};

/// Over 100 KB, with a distinct start and end and multi-byte characters all the way through.
fn big(tag: &str) -> String {
    format!("{tag}-START {} {tag}-END", "가x\n\"".repeat(20_000))
}

fn running_thread() -> (tempfile::TempDir, goat2_thread_store::Store, ThreadId) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("big", "/w"))
        .unwrap();
    store
        .append(&t, vec![input("i1", "q"), started("r1", &["i1"])])
        .unwrap();
    (dir, store, t)
}

fn raw_line(dir: &std::path::Path, id: &str) -> Value {
    log_text(dir, "t")
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|l| l["item"]["id"] == id)
        .unwrap()
}

fn blob_of(dir: &std::path::Path, reference: &Value) -> String {
    let path = reference["path"].as_str().expect("a blob reference");
    let bytes = std::fs::read(dir.join("threads/t").join(path)).unwrap();
    assert_eq!(bytes.len() as u64, reference["sizeBytes"].as_u64().unwrap());
    String::from_utf8(bytes).unwrap()
}

fn assert_lines_fit(dir: &std::path::Path) {
    for line in log_text(dir, "t").lines() {
        assert!(
            line.len() <= BLOB_THRESHOLD_BYTES,
            "a line is {} bytes: {}",
            line.len(),
            line.chars().take(120).collect::<String>()
        );
    }
}

/// Every item body, with each of its free-text fields and lists over the limit.
fn oversized_bodies() -> Vec<(&'static str, Value)> {
    let b = big;
    let many = |n: usize, f: &dyn Fn(usize) -> Value| (0..n).map(f).collect::<Vec<_>>();
    vec![
        (
            "command",
            json!({"type":"command_execution","input":b("cmd"),"output":"ok","exitCode":0}),
        ),
        (
            "command-no-output",
            json!({"type":"command_execution","input":b("cmd")}),
        ),
        (
            "command-actions",
            json!({"type":"command_execution","input":"rg","commandActions":
            many(3000, &|n| json!({"type":"search","query":format!("query {n}"),"path":"/w/src"}))}),
        ),
        (
            "tool-args",
            json!({"type":"dynamic_tool","toolName":"write","input":{"path":"/w/a","content":b("args")},"output":{"ok":true}}),
        ),
        (
            "tool-args-no-output",
            json!({"type":"dynamic_tool","toolName":"write","input":{"content":b("args")}}),
        ),
        (
            "tool-many-keys",
            json!({"type":"dynamic_tool","toolName":"write","input":
            (0..9000).map(|n| (format!("key{n}"), json!(n))).collect::<serde_json::Map<_,_>>()}),
        ),
        (
            "tool-summary",
            json!({"type":"dynamic_tool","toolName":"write","input":{},"toolSummary":b("sum")}),
        ),
        (
            "diff",
            json!({"type":"file_change","fileName":"a.rs","diffStr":b("diff")}),
        ),
        (
            "diff-and-patch",
            json!({"type":"file_change","fileName":"a.rs","diffStr":b("diff"),"patch":"--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b"}),
        ),
        (
            "changes",
            json!({"type":"file_change","fileName":"a.rs","changes":
            many(3000, &|n| json!({"operation":"update","path":format!("/w/src/file{n}.rs")}))}),
        ),
        (
            "user",
            json!({"type":"user_message","createdBy":"user","creationSource":"web","messageId":"m","inputIntent":"turn_start","text":b("user"),"attachments":[]}),
        ),
        (
            "assistant",
            json!({"type":"assistant_message","messageId":"m","text":b("answer"),"streaming":false}),
        ),
        (
            "reasoning",
            json!({"type":"reasoning","text":b("think"),"streaming":false}),
        ),
        (
            "plan",
            json!({"type":"proposed_plan","planId":"p","markdown":b("plan"),"streaming":false}),
        ),
        (
            "todo",
            json!({"type":"todo_list","planId":"p","steps":[{"id":"s","text":b("step"),"status":"completed"}],"explanation":b("why")}),
        ),
        (
            "todo-many",
            json!({"type":"todo_list","planId":"p","steps":
            many(3000, &|n| json!({"id":format!("s{n}"),"text":"a step","status":"completed"}))}),
        ),
        (
            "question",
            json!({"type":"user_input_request","requestId":"q","questions":[{"id":"q1","header":b("h"),"question":b("q"),
            "options":[{"label":"yes","description":b("d"),"preview":b("p")}]}]}),
        ),
        (
            "approval",
            json!({"type":"approval_request","requestId":"q","requestKind":"command","prompt":b("prompt"),"reason":b("reason")}),
        ),
        (
            "web-search",
            json!({"type":"web_search","patterns":[b("p")],"results":[{"title":b("t"),"url":"https://e.test","snippet":b("s")}]}),
        ),
        (
            "file-search",
            json!({"type":"file_search","pattern":b("p"),"results":
            many(3000, &|n| json!({"fileName":format!("f{n}"),"preview":"a match"}))}),
        ),
        (
            "checkpoint",
            json!({"type":"checkpoint","checkpointId":"c","scopeId":"s","files":
            many(3000, &|n| json!({"path":format!("/w/f{n}"),"kind":"modified","additions":1,"deletions":0}))}),
        ),
        (
            "compaction",
            json!({"type":"compaction","driver":"codex","summary":b("sum")}),
        ),
        (
            "notice",
            json!({"type":"system_notice","message":b("notice")}),
        ),
        (
            "error",
            json!({"type":"error","failure":{"class":"unknown","message":b("message"),"code":null,"retryable":null,"log":b("log")}}),
        ),
        (
            "subagent",
            json!({"type":"subagent","subagentId":"s","origin":"provider_native","driver":"codex","providerInstanceId":"codex",
            "childThreadId":null,"prompt":b("prompt"),"progress":b("progress"),"result":b("result")}),
        ),
    ]
}

#[test]
fn every_oversized_item_is_logged_within_the_limit_and_kept_whole() {
    let mut refused = Vec::new();
    for (name, body) in oversized_bodies() {
        let (dir, store, t) = running_thread();
        if let Err(e) = store.append(&t, vec![item("r1", name, body.clone())]) {
            refused.push(format!("{name}: {e}"));
            continue;
        }
        assert_lines_fit(dir.path());
        // The next write is taken and a reopened store reads the same thread.
        store
            .append(&t, vec![finished("r1", RunOutcome::Completed)])
            .unwrap();
        let line = raw_line(dir.path(), name);
        let mut whole = match &line["fullItem"] {
            Value::Null => line["item"].clone(),
            full => serde_json::from_str(&blob_of(dir.path(), full)).unwrap(),
        };
        // The one main text or output that has a blob of its own.
        if !line["blob"].is_null() {
            let text = blob_of(dir.path(), &line["blob"]);
            let (field, value) = match body["type"].as_str().unwrap() {
                "command_execution" => ("output", json!(text)),
                "dynamic_tool" => ("output", serde_json::from_str(&text).unwrap()),
                "file_change" if !body["patch"].is_null() => ("patch", json!(text)),
                "file_change" => ("diffStr", json!(text)),
                "proposed_plan" => ("markdown", json!(text)),
                "subagent" => ("result", json!(text)),
                "system_notice" => ("message", json!(text)),
                "compaction" => ("summary", json!(text)),
                _ => ("text", json!(text)),
            };
            whole[field] = value;
        }
        for (key, value) in body.as_object().unwrap() {
            assert_eq!(&whole[key], value, "{name}.{key} is not kept whole");
        }
        let epoch = store.card(&t).unwrap().unwrap().epoch;
        drop(store);
        let (reopened, report) = open(dir.path());
        assert!(report.corrupt.is_empty(), "{name}: {report:?}");
        assert_eq!(reopened.card(&t).unwrap().unwrap().epoch, epoch);
    }
    assert!(refused.is_empty(), "refused:\n{}", refused.join("\n"));
}

/// The line of a cut item says so, and keeps the start and the end of the text.
#[test]
fn a_cut_command_keeps_its_start_and_end_around_a_marker() {
    let (dir, store, t) = running_thread();
    let command = big("cmd");
    store
        .append(
            &t,
            vec![item(
                "r1",
                "c1",
                json!({"type":"command_execution","input":command,"output":"done"}),
            )],
        )
        .unwrap();
    let line = raw_line(dir.path(), "c1");
    let shown = line["item"]["input"].as_str().unwrap();
    assert!(shown.starts_with("cmd-START"), "{}", &shown[..40]);
    assert!(shown.ends_with("cmd-END"));
    assert!(shown.contains("bytes left out"), "no marker");
    assert_eq!(blob_of(dir.path(), &line["blob"]), "done");
}

/// Text the host or an engine puts on any other event is cut, never refused.
#[test]
fn oversized_host_and_engine_events_are_cut_to_fit() {
    let mut refused = Vec::new();
    let mut request_event = match request("q1", Some("r1"), RequestKind::Question) {
        LogEvent::RequestOpened(r) => r,
        _ => unreachable!(),
    };
    request_event.context = Some(big("context"));
    let mut carried = request_event.clone();
    carried.context = None;
    let LogEvent::ItemCompleted(inner) = item(
        "r1",
        "inner",
        json!({"type":"command_execution","input":big("cmd")}),
    ) else {
        unreachable!()
    };
    carried.item = Some(Box::new(inner.item));
    let finish: LogEvent = serde_json::from_value(json!({
        "type":"run.finished","runId":"r1","outcome":"failed","reason":big("reason")
    }))
    .unwrap();
    let notified: LogEvent = serde_json::from_value(json!({
        "type":"user.notified","runId":"r1","kind":"notice","text":big("note")
    }))
    .unwrap();
    let started_child: LogEvent = serde_json::from_value(json!({
        "type":"child.started","childThreadId":"kid","task":big("task"),"byItemId":"tool-1"
    }))
    .unwrap();
    for (name, event) in [
        (
            "request.opened context",
            LogEvent::RequestOpened(request_event),
        ),
        ("request.opened item", LogEvent::RequestOpened(carried)),
        ("run.finished reason", finish),
        ("user.notified", notified),
        ("child.started", started_child),
    ] {
        let (dir, store, t) = running_thread();
        store
            .create_thread(Some(tid("kid")), child_created("kid", "t"))
            .unwrap();
        match store.append(&t, vec![event]) {
            Ok(_) => assert_lines_fit(dir.path()),
            Err(e) => refused.push(format!("{name}: {e}")),
        }
        store.append(&t, vec![input("i2", "next")]).unwrap();
    }
    assert!(refused.is_empty(), "refused:\n{}", refused.join("\n"));
}

/// A person's words are never cut behind their back: too large is refused, with nothing written.
#[test]
fn oversized_input_is_refused_and_the_thread_takes_the_next_write() {
    let (_dir, store, t) = running_thread();
    let before = store.card(&t).unwrap().unwrap().applied_seq;
    assert!(matches!(
        store.append(&t, vec![input("i2", &big("input"))]),
        Err(StoreError::PayloadTooLarge(_))
    ));
    assert_eq!(store.card(&t).unwrap().unwrap().applied_seq, before);
    store.append(&t, vec![input("i2", "short")]).unwrap();
}

/// A secret in a text that is cut is redacted before the cut, on the line and in the whole copy.
#[test]
fn a_cut_never_leaves_part_of_a_secret() {
    let (dir, store, t) = running_thread();
    let secret = "Authorization: Bearer abcdefgh12345678ijkl";
    let args = format!("{}{secret}\n{}", "x".repeat(10_900), "y".repeat(100_000));
    store
        .append(
            &t,
            vec![item(
                "r1",
                "d1",
                json!({"type":"dynamic_tool","toolName":"w","input":{"text":args}}),
            )],
        )
        .unwrap();
    let line = raw_line(dir.path(), "d1");
    let whole = blob_of(dir.path(), &line["fullItem"]);
    for text in [line.to_string(), whole] {
        assert!(!text.contains("abcdefgh"), "a secret was kept");
    }
}

/// The same holds for an event that is not an item.
#[test]
fn a_cut_event_never_keeps_part_of_a_secret() {
    let (dir, store, t) = running_thread();
    let secret = "Authorization: Bearer abcdefgh12345678ijkl";
    // Some of these put the first cut inside the secret.
    for kept in (10_880..10_930).chain(16_340..16_390) {
        let text = format!("{}{secret}\n{}", "x".repeat(kept), "y".repeat(100_000));
        let event = json!({"type":"user.notified","runId":"r1","kind":"notice","text":text});
        store
            .append(&t, vec![serde_json::from_value(event).unwrap()])
            .unwrap();
    }
    assert!(!log_text(dir.path(), "t").contains("abcdefgh"));
}

/// An item written with blobs that are already in place keeps its references.
#[test]
fn an_item_keeps_the_blobs_it_came_with() {
    let (dir, store, t) = running_thread();
    let LogEvent::ItemCompleted(mut item) = item(
        "r1",
        "a1",
        json!({"type":"assistant_message","messageId":"m1","text":"start","streaming":false}),
    ) else {
        unreachable!()
    };
    let given = |path: &str| BlobRef {
        path: path.into(),
        size_bytes: 9,
    };
    item.blob = Some(given("blobs/text"));
    item.full_item = Some(given("blobs/whole"));
    store
        .append(&t, vec![LogEvent::ItemCompleted(item)])
        .unwrap();
    let line = raw_line(dir.path(), "a1");
    assert_eq!(line["blob"]["path"], "blobs/text");
    assert_eq!(line["fullItem"]["path"], "blobs/whole");
}

/// The whole copy goes into the thread's cold pack with the other text blobs and is read from it.
#[test]
fn a_whole_item_is_packed_and_read_back() {
    let (dir, store, t) = running_thread();
    let command = big("cmd");
    let out = store
        .append(
            &t,
            vec![
                item(
                    "r1",
                    "c1",
                    json!({"type":"command_execution","input":command}),
                ),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let LogEvent::ItemCompleted(done) = &out.lines[0].event else {
        panic!()
    };
    let full = done.full_item.clone().expect("the item was cut");
    store.flush().unwrap();
    let now = goat2_thread_store::ColdPolicy {
        min_idle: std::time::Duration::ZERO,
        archived_min_idle: std::time::Duration::ZERO,
        seal_min_log_bytes: 1024,
    };
    let report = store.compact_cold_thread(&t, &now).unwrap();
    assert_eq!(report.blobs_packed, 1, "{report:?}");
    assert!(!dir.path().join("threads/t").join(&full.path).exists());
    let kept: TurnItem = serde_json::from_slice(&store.read_blob(&t, &full).unwrap()).unwrap();
    assert!(matches!(kept.body, TurnItemBody::CommandExecution { input, .. } if input == command));
}

/// An approval of a script's call whose card has as much text as it may, in Korean, and all 128 completed steps.
fn blocked_call(args: &str, words: usize, steps: usize) -> LogEvent {
    let LogEvent::RequestOpened(mut asked) = request("q1", Some("r1"), RequestKind::Approval)
    else {
        unreachable!()
    };
    let context = "가".repeat(words);
    let steps: Vec<Value> = (0..steps)
        .map(|n| {
            json!({"stepIndex":n,"path":"environment.settings_update","status":"completed",
                "key":format!("codecell:lin_{}:step:{n}", "0".repeat(32))})
        })
        .collect();
    asked.code_cell_approval = Some(
        serde_json::from_value(json!({
            "cellId":"cell","lineageId":"lin","blockedStep":steps.len(),"blockedPath":"schedule.create",
            "blockedArgsSummary":args,"completedSteps":steps,
        }))
        .unwrap(),
    );
    let LogEvent::ItemCompleted(inner) = item(
        "r1",
        "inner",
        json!({"type":"approval_request","requestId":"q1","requestKind":"permission",
            "prompt":"Allow?","reason":context}),
    ) else {
        unreachable!()
    };
    asked.item = Some(Box::new(inner.item));
    asked.context = Some(context);
    LogEvent::RequestOpened(asked)
}

fn logged_request(store: &goat2_thread_store::Store, t: &ThreadId) -> RequestOpened {
    let lines = store.read_after(t, 0).unwrap();
    lines
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestOpened(r) => Some(r),
            _ => None,
        })
        .unwrap()
}

/// What a person allows is not shortened while there is room, and says so where it is: the arguments end with the mark the
/// apps look for, and the card's own words stay whole.
#[test]
fn a_blocked_calls_arguments_give_way_with_their_mark_and_the_card_stays_whole() {
    // JSON in a JSON line at its worst: nearly every character gains a backslash.
    let args = format!("{{\"a\":\"{}\"}}", "\\\"".repeat(8 * 1024 - 8));
    assert!((16 * 1024 - 16..=16 * 1024).contains(&args.len()));

    let (dir, store, t) = running_thread();
    store
        .append(&t, vec![blocked_call(&args, 1000, 16)])
        .unwrap();
    assert_lines_fit(dir.path());
    let whole = logged_request(&store, &t).code_cell_approval.unwrap();
    assert_eq!(whole.blocked_args_summary.as_deref(), Some(args.as_str()));

    let (dir, store, t) = running_thread();
    store
        .append(&t, vec![blocked_call(&args, 4000, 128)])
        .unwrap();
    assert_lines_fit(dir.path());
    let asked = logged_request(&store, &t);
    assert_eq!(asked.context, Some("가".repeat(4000)));
    let TurnItemBody::ApprovalRequest { reason, .. } = asked.item.unwrap().body else {
        unreachable!()
    };
    assert_eq!(reason, Some("가".repeat(4000)));
    let cell = asked.code_cell_approval.unwrap();
    assert_eq!(cell.completed_steps.len(), 128);
    let cut = cell.blocked_args_summary.unwrap();
    let kept = cut.strip_suffix("… (truncated)").expect("the mark");
    assert!(
        args.starts_with(kept) && kept.len() > 4 * 1024,
        "{}",
        kept.len()
    );
}

/// The mark also ends arguments that arrive too long, cut between Korean characters, with their secrets removed first.
#[test]
fn a_blocked_calls_oversized_arguments_keep_no_part_of_a_secret() {
    let secret = "Authorization: Bearer abcdefgh12345678ijkl";
    for before in 9_990..10_010 {
        let (dir, store, t) = running_thread();
        let args = format!("{}\n{secret}\n{}", "가".repeat(before), "나".repeat(40_000));
        store.append(&t, vec![blocked_call(&args, 10, 1)]).unwrap();
        assert_lines_fit(dir.path());
        assert!(!log_text(dir.path(), "t").contains("abcdefgh"));
        let cell = logged_request(&store, &t).code_cell_approval.unwrap();
        assert!(
            cell.blocked_args_summary
                .unwrap()
                .ends_with("… (truncated)")
        );
    }
}
