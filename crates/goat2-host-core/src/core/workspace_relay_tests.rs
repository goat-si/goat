use goat2_contracts::{ChildResultStatus, LogEvent, ThreadCursor};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

use super::*;
use crate::core::ChildOutcome;
use crate::core::actor::Msg;
use crate::core::actor::google_transfer_tests::{Rig, consent, rig, send, thread, until};
use crate::core::commands::ask;
use serde_json::json;

fn set(ids: &[&str]) -> WorkspaceSet {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

async fn message(r: &Rig, to: &ThreadId, from: &ThreadId, text: &str) -> Result<(), String> {
    let input = NewInput {
        sender_thread_id: Some(from.clone()),
        ..NewInput::system(text.to_owned(), text.to_owned())
    };
    ask(&r.host, to, |tx| Msg::Input(input, tx))
        .await
        .map(|_| ())
        .map_err(|refusal| refusal.message)
}

fn log(r: &Rig, id: &ThreadId) -> String {
    let lines = r.host.inner.store.read_after(id, 0).unwrap();
    serde_json::to_string(&lines).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_is_refused_before_it_is_written_or_marks_the_receiver() {
    let r = rig(None).await;
    let from = thread(&r.host, "thr_from", &["gmail"], None);
    let clean = thread(&r.host, "thr_clean", &[], None);
    let to = thread(&r.host, "thr_to", &[], None);
    assert!(message(&r, &to, &from, "words of a mail").await.is_err());
    assert!(!log(&r, &to).contains("words of a mail"));
    assert_eq!(r.host.workspace_data_of(&to), Ok(set(&[])));

    message(&r, &to, &clean, "plain words").await.unwrap();
    until("the plain message runs", || {
        r.fake.turn_texts(&to).len() == 1
    })
    .await;
    assert_eq!(r.host.workspace_data_of(&to), Ok(set(&[])));

    consent(&r.host, "gmail", true);
    message(&r, &to, &from, "words of a mail").await.unwrap();
    assert_eq!(r.host.workspace_data_of(&to), Ok(set(&["gmail"])));
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_hears_that_a_child_ended_without_words_it_may_not_have() {
    let r = rig(None).await;
    let child = thread(&r.host, "thr_child", &["google-drive"], None);
    let result = |parent: &ThreadId| {
        let outcome = ChildOutcome {
            child_thread_id: child.clone(),
            child_run_id: Some("run_child".into()),
            status: ChildResultStatus::Completed,
            summary: "words of a document".into(),
            cursor: ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 1,
            },
        };
        r.host.send(
            parent,
            Msg::ChildResult {
                outcome,
                only_if_running: false,
            },
        );
    };
    let reported = |parent: &ThreadId| {
        let lines = r.host.inner.store.read_after(parent, 0).unwrap();
        lines
            .iter()
            .any(|line| matches!(line.event, LogEvent::ChildReported(_)))
    };
    let parent = thread(&r.host, "thr_parent", &[], None);
    result(&parent);
    until("the result is recorded", || reported(&parent)).await;
    let text = log(&r, &parent);
    assert!(text.contains(WITHHELD) && !text.contains("words of a document"));
    assert_eq!(r.host.workspace_data_of(&parent), Ok(set(&[])));

    consent(&r.host, "google-drive", true);
    let allowed = thread(&r.host, "thr_allowed", &[], None);
    result(&allowed);
    until("the result is recorded", || reported(&allowed)).await;
    assert!(log(&r, &allowed).contains("words of a document"));
    assert_eq!(
        r.host.workspace_data_of(&allowed),
        Ok(set(&["google-drive"]))
    );
    assert_eq!(
        r.host
            .relayed_text(&parent, &child, "launched words".into()),
        "launched words"
    );
    consent(&r.host, "google-drive", false);
    let late = thread(&r.host, "thr_late", &[], None);
    assert_eq!(
        r.host.relayed_text(&late, &child, "launched words".into()),
        WITHHELD
    );
    r.host.shutdown().await;
}

fn page() -> Value {
    json!({
        "card": {"id": "thr_mail", "title": "Mail from Ann", "status": "idle"},
        "lines": [{"seq": 4, "text": "words of a mail"}], "hasMore": false
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_a_chat_asks_first_and_marks_only_a_reader_that_got_it() {
    let r = rig(None).await;
    thread(&r.host, "thr_mail", &["gmail"], None);
    thread(&r.host, "thr_code", &[], None);
    let id = thread(&r.host, "thr_reader", &[], None);
    let me = ResultReader::Thread(&id);
    let read = |value| {
        let args = json!({"threadId": "thr_mail"});
        let host = &r.host;
        async move {
            host.screen_tool_result(me, "thread.read", &args, value)
                .await
        }
    };
    send(&r.host, &id, "one", "followup").await;
    until("the turn runs", || r.fake.turn_texts(&id).len() == 1).await;
    let left = read(page()).await;
    assert_eq!(left["card"], json!({"id": "thr_mail", "status": "idle"}));
    assert_eq!(left["lines"], Value::Null);
    assert_eq!(
        left["withheld"]["code"],
        goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_REQUIRED
    );
    // A diff or a reply names its thread only in the call.
    let left = read(json!({"diff": "words of a mail"})).await;
    assert_eq!(left["diff"], Value::Null);
    assert_eq!(r.host.workspace_data_of(&id), Ok(set(&[])));

    let list = json!({"threads": [
        {"id": "thr_mail", "title": "Mail from Ann", "status": "idle"},
        {"id": "thr_code", "title": "Fix the build", "status": "idle"}
    ]});
    let none = json!({});
    consent(&r.host, "gmail", true);
    let shown = r
        .host
        .screen_tool_result(me, "thread.list", &none, list.clone())
        .await;
    assert_eq!(
        shown["threads"][0],
        json!({"id": "thr_mail", "status": "idle"})
    );
    assert_eq!(shown["threads"][1], list["threads"][1]);
    let many = json!({"threadIds": ["thr_mail", "thr_code"]});
    let rows = json!({"returned": 2, "failed": 0, "threads": [
        {"threadId": "thr_mail", "status": "idle", "lastExcerpt": "words of a mail"},
        {"threadId": "thr_code", "status": "idle", "lastExcerpt": "built"}
    ]});
    let batch = r
        .host
        .screen_tool_result(me, "thread.status", &many, rows.clone())
        .await;
    assert_eq!(
        batch["threads"],
        json!([{"threadId": "thr_mail", "status": "idle"}, rows["threads"][1]]),
        "one marked chat costs a batch only its own row"
    );
    let sent = json!({"threadId": "thr_mail", "status": "queued"});
    let args = json!({"threadId": "thr_mail", "text": "hello"});
    let answer = r
        .host
        .screen_tool_result(me, "thread.send", &args, sent.clone())
        .await;
    assert_eq!(answer, sent, "an answer without words stays as it is");
    assert_eq!(
        r.host.workspace_data_of(&id),
        Ok(set(&[])),
        "a list or a send marks nobody"
    );

    assert_eq!(read(page()).await, page());
    assert_eq!(r.host.workspace_data_of(&id), Ok(set(&["gmail"])));
    let again = r
        .host
        .screen_tool_result(me, "thread.list", &none, list.clone())
        .await;
    assert_eq!(again, list, "the reader holds this data already");

    let away = r
        .host
        .screen_tool_result(ResultReader::OtherMachine, "", &none, page())
        .await;
    assert!(!away.to_string().contains("Ann") && !away.to_string().contains("words"));
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_board_post_counts_as_its_authors_words() {
    let r = rig(None).await;
    let mail = thread(&r.host, "thr_mail", &["gmail"], None);
    let code = thread(&r.host, "thr_code", &[], None);
    let id = thread(&r.host, "thr_reader", &[], None);
    let members = BTreeMap::from([("bmb_1".to_owned(), mail), ("bmb_2".to_owned(), code)]);
    let events = json!({"events": [
        {"seq": 1, "author": {"kind": "member", "memberId": "bmb_1"}, "text": "words of a mail"},
        {"seq": 2, "author": {"kind": "member", "memberId": "bmb_2"}, "text": "the build is green"}
    ]});
    let shown = screen_result(
        &r.host,
        ResultReader::Thread(&id),
        "board.read",
        &json!({}),
        events.clone(),
        &members,
    );
    assert_eq!(shown["events"][0].get("text"), None);
    assert_eq!(shown["events"][1], events["events"][1]);
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marked_chat_writes_no_routine_for_another_chat() {
    let r = rig(None).await;
    let mail = thread(&r.host, "thr_mail", &["gmail"], None);
    let code = thread(&r.host, "thr_code", &[], None);
    assert!(r.host.routine_text_refusal(&mail).is_some());
    assert!(r.host.routine_text_refusal(&code).is_none());
    assert!(r.host.may_hold_workspace_data(&mail));
    assert!(!r.host.may_hold_workspace_data(&"mcp-client:x".into()));
    assert!(r.host.admit_server_data(&code, "gmail").is_err());
    assert_eq!(r.host.admit_server_data(&code, "notion"), Ok(()));
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn quoting_the_notice_of_left_out_text_does_not_pass_the_check() {
    let r = rig(None).await;
    let child = thread(&r.host, "thr_child", &["gmail"], None);
    let to = thread(&r.host, "thr_to", &[], None);
    let report = |id: &str| NewInput {
        from: InputSource::Child {
            thread_id: child.clone(),
        },
        ..NewInput::system(format!("{WITHHELD} words of a mail"), id.into())
    };
    let sent = ask(&r.host, &to, |tx| Msg::Input(report("one"), tx)).await;
    assert!(sent.is_err());
    // Another input's note is no pass either, and a note counts once.
    r.host.note_withheld(&to, "two");
    let sent = ask(&r.host, &to, |tx| Msg::Input(report("one"), tx)).await;
    assert!(sent.is_err());
    assert!(r.host.take_withheld(&to, "two") && !r.host.take_withheld(&to, "two"));
    assert!(!log(&r, &to).contains("words of a mail"));
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_consent_ends_the_run_and_hides_what_the_reader_held_too() {
    let r = rig(None).await;
    // Only a stop ends a turn here.
    r.fake.set_script(crate::engine::fake::FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    consent(&r.host, "gmail", true);
    thread(&r.host, "thr_mail", &["gmail"], None);
    let id = thread(&r.host, "thr_reader", &["gmail"], None);
    let plain = thread(&r.host, "thr_plain", &[], None);
    for id in [&id, &plain] {
        send(&r.host, id, id.as_str(), "followup").await;
        until("the turn runs", || r.fake.turn_texts(id).len() == 1).await;
    }
    let args = json!({"threadId": "thr_mail"});
    let me = ResultReader::Thread(&id);
    let read = || r.host.screen_tool_result(me, "thread.read", &args, page());
    assert_eq!(read().await, page());

    consent(&r.host, "gmail", false);
    let left = read().await;
    assert!(!left.to_string().contains("words of a mail"), "{left}");
    let running = |id: &ThreadId| {
        (r.host.runtime_of(id)).is_some_and(|rt| rt.active_run.is_some() && !rt.stopping)
    };
    until("the run is stopped", || !running(&id)).await;
    assert!(running(&plain), "an ordinary run goes on");
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_an_engine_reports_marks_a_new_thread() {
    let r = rig(None).await;
    let id = thread(&r.host, "thr_new", &[], None);
    let item = |tool: &str| -> goat2_contracts::TurnItem {
        serde_json::from_value(json!({
            "id": "item_1", "threadId": "thr_new", "runId": "run_1", "providerThreadId": null,
            "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 1,
            "status": "completed", "title": null, "startedAt": null, "completedAt": null,
            "updatedAt": "2026-12-23T00:00:00Z", "type": "dynamic_tool", "toolName": tool,
            "input": {}
        }))
        .unwrap()
    };
    r.host
        .note_workspace_item(&id, &item("mcp__golang-docs__search"));
    assert_eq!(r.host.workspace_data_of(&id), Ok(set(&[])));
    // The gateway answers for GOAT's own mounts, refused calls included.
    for refused in [
        "mcp__gmail_goat__search_threads",
        "gmail_goat.search_threads",
        "mcp_gmail_goat_search_threads",
        "mcp__goat__goat_call",
    ] {
        r.host.note_workspace_item(&id, &item(refused));
        assert_eq!(r.host.workspace_data_of(&id), Ok(set(&[])), "{refused}");
    }
    r.host
        .note_workspace_item(&id, &item("mcp__gmail__search_threads"));
    assert_eq!(r.host.workspace_data_of(&id), Ok(set(&["gmail"])));
    r.host.shutdown().await;
}

/// A wait that went on in the background answers in a new input, which names no source.
#[tokio::test(flavor = "multi_thread")]
async fn a_background_wait_brings_no_words_its_caller_may_not_have() {
    let r = rig(None).await;
    let mail = thread(&r.host, "thr_mail", &["gmail"], None);
    let caller = thread(&r.host, "thr_caller", &[], None);
    let result = || json!({"outcome": "replied", "replyText": "words of a mail"});
    r.host.wake_wait_completion(&caller, &mail, result()).await;
    let said = log(&r, &caller);
    assert!(said.contains(WITHHELD) && !said.contains("words of a mail"));
    assert_eq!(r.host.workspace_data_of(&caller), Ok(set(&[])));

    consent(&r.host, "gmail", true);
    r.host.wake_wait_completion(&caller, &mail, result()).await;
    assert!(log(&r, &caller).contains("words of a mail"));
    assert_eq!(r.host.workspace_data_of(&caller), Ok(set(&["gmail"])));
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workers_question_reaches_only_a_parent_that_may_have_it() {
    let r = rig(None).await;
    let parent = thread(&r.host, "thr_parent", &[], None);
    let worker = ThreadId::new("thr_worker");
    let mut record = crate::test_store::created();
    record.engine.provider_instance_id = "codex".into();
    record.engine.model_selection.instance_id = "codex".into();
    record.engine.cwd = "/tmp".into();
    record.parent =
        Some(serde_json::from_value(json!({"threadId": parent, "byItemId": "item_1"})).unwrap());
    record.google_workspace_connectors = Some(vec!["gmail".into()]);
    r.host.create(&worker, record).unwrap();
    let ask_parent = async |id: &str| {
        let request: goat2_contracts::RequestOpened = serde_json::from_value(json!({
            "requestId": id, "kind": "decision", "summary": "words of a mail"
        }))
        .unwrap();
        let opened = LogEvent::RequestOpened(request.clone());
        r.host.append(&worker, vec![opened]).unwrap();
        let item = crate::bot::decisions::item_id(&worker, &request);
        crate::bot::routing::opened(r.host.clone(), worker.clone(), request).await;
        crate::bot::routing::route(&r.host, &item).is_some()
    };
    assert!(!ask_parent("req-1").await, "the question is the person's");
    assert!(!log(&r, &parent).contains("words of a mail"));
    assert_eq!(r.host.workspace_data_of(&parent), Ok(set(&[])));

    consent(&r.host, "gmail", true);
    assert!(ask_parent("req-2").await);
    assert!(log(&r, &parent).contains("words of a mail"));
    assert_eq!(r.host.workspace_data_of(&parent), Ok(set(&["gmail"])));
    r.host.shutdown().await;
}

/// The host stopped after it recorded a left-out result and before it woke the parent.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_still_tells_the_parent_that_a_left_out_child_ended() {
    let r = rig(None).await;
    let parent = thread(&r.host, "thr_parent", &[], None);
    let child = ThreadId::new("thr_child");
    let mut record = crate::test_store::created();
    record.parent = Some(goat2_contracts::ParentRef::new(
        parent.clone(),
        goat2_contracts::ItemId::new("item"),
    ));
    record.google_workspace_connectors = Some(vec!["gmail".into()]);
    r.host.create(&child, record).unwrap();
    let lines = vec![
        serde_json::from_value(
            json!({"type": "run.started", "runId": "run_1", "inputIds": [], "generation": 1}),
        )
        .unwrap(),
        LogEvent::ChildReported(goat2_contracts::ChildReported {
            child_thread_id: child.clone(),
            child_run_id: Some("run_child".into()),
            status: ChildResultStatus::Completed,
            summary: WITHHELD.into(),
            child_cursor: ThreadCursor {
                epoch: goat2_contracts::Epoch::new("e"),
                seq: 1,
            },
        }),
    ];
    r.host.append(&parent, lines).unwrap();
    crate::core::settle::rewake_lost_wait_results(&r.host, &parent, false, u64::MAX).await;
    let lines = r.host.inner.store.read_after(&parent, 0).unwrap();
    let woken = lines.iter().any(|line| {
        matches!(&line.event, LogEvent::InputAccepted(input) if input.text.contains(WITHHELD))
    });
    assert!(woken, "the parent hears that the child ended");
    assert_eq!(r.host.workspace_data_of(&parent), Ok(set(&[])));
    r.host.shutdown().await;
}
