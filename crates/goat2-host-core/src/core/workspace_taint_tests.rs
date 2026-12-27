use std::sync::Arc;

use goat2_contracts::{GoogleWorkspaceData, LogEvent, RunId, RunStarted, ThreadCreated};

use super::*;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use crate::test_store::created;

fn test_host(dir: &std::path::Path) -> Host {
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "ui-token".into(),
        dir.display().to_string(),
    );
    Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

fn set(ids: &[&str]) -> WorkspaceSet {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn thread(host: &Host, id: &str, edit: impl FnOnce(&mut ThreadCreated)) -> ThreadId {
    let id = ThreadId::from(id);
    let mut record = created();
    edit(&mut record);
    host.create(&id, record).unwrap();
    id
}

/// One finished tool call, as an engine stored it before this feature.
fn tool_call(host: &Host, id: &ThreadId, tool: &str) {
    host.append(id, tool_events(id, tool)).unwrap();
}

fn tool_events(id: &ThreadId, tool: &str) -> Vec<LogEvent> {
    let run = format!("run_{}", id.as_str());
    let line: LogEvent = serde_json::from_value(serde_json::json!({
        "type": "item.completed", "runId": run,
        "item": {
            "id": "item_1", "threadId": id, "runId": run, "providerThreadId": null,
            "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 1,
            "status": "completed", "title": null, "startedAt": null, "completedAt": null,
            "updatedAt": "2026-12-23T00:00:00Z", "type": "dynamic_tool", "toolName": tool,
            "input": {}
        }
    }))
    .unwrap();
    vec![
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::from(run.as_str()),
            input_ids: Vec::new(),
            generation: 1,
            engine_ref: None,
        }),
        line,
    ]
}

fn lines(host: &Host, id: &ThreadId) -> usize {
    host.inner.store.read_after(id, 0).unwrap().len()
}

#[test]
fn an_older_thread_is_scanned_once_and_the_answer_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let old = thread(&host, "thr_old", |_| {});
    tool_call(&host, &old, "mcp__gmail_goat__search_threads");
    assert_eq!(host.workspace_data_of(&old), Ok(set(&["gmail"])));
    let after = lines(&host, &old);
    assert_eq!(host.workspace_data_of(&old), Ok(set(&["gmail"])));
    assert_eq!(lines(&host, &old), after, "no second scan result");

    let plain = thread(&host, "thr_plain", |_| {});
    tool_call(&host, &plain, "mcp__notion_goat__search");
    assert_eq!(host.workspace_data_of(&plain), Ok(set(&[])));
}

#[test]
fn a_note_on_an_older_thread_does_not_hide_its_earlier_data() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let old = thread(&host, "thr_old", |_| {});
    tool_call(&host, &old, "mcp__gmail_goat__search_threads");
    // Written as if the scan had never run.
    host.append(
        &old,
        vec![LogEvent::GoogleWorkspaceData(GoogleWorkspaceData {
            connectors: vec!["google-drive".into()],
            history_checked: false,
        })],
    )
    .unwrap();
    assert_eq!(
        host.workspace_data_of(&old),
        Ok(set(&["gmail", "google-drive"]))
    );
}

#[test]
fn a_new_thread_starts_empty_grows_and_survives_a_clear_and_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let id;
    {
        let host = test_host(dir.path());
        id = thread(&host, "thr_new", |c| {
            c.google_workspace_connectors = Some(vec![])
        });
        assert_eq!(host.workspace_data_of(&id), Ok(set(&[])));
        assert_eq!(lines(&host, &id), 1, "a new thread is never scanned");
        host.note_workspace_data(&id, &set(&["google-docs"]))
            .unwrap();
        host.note_workspace_data(&id, &set(&["gmail"])).unwrap();
        host.note_workspace_data(&id, &set(&["gmail"])).unwrap();
        assert_eq!(lines(&host, &id), 3, "a known connector writes nothing");
        host.append(
            &id,
            vec![serde_json::from_value(serde_json::json!({"type": "session.cleared"})).unwrap()],
        )
        .unwrap();
        assert_eq!(
            host.workspace_data_of(&id),
            Ok(set(&["gmail", "google-docs"]))
        );
    }
    let store = LaneAStore::open(dir.path()).unwrap().0;
    let fold = crate::store::ThreadStore::fold(&store, &id).unwrap();
    assert_eq!(
        fold.google_workspace_connectors,
        Some(vec!["gmail".to_owned(), "google-docs".to_owned()])
    );
}

#[test]
fn legacy_delivery_only_carries_data_available_to_the_sender_then() {
    let dir = tempfile::tempdir().unwrap();
    let store = LaneAStore::open(dir.path()).unwrap().0;
    let log = store.raw_store();
    let at = |second: u8| format!("2026-12-23T00:00:{second:02}Z");
    let make = |name: &str| {
        let id = ThreadId::from(name);
        log.create_thread_at(Some(id.clone()), created(), &at(0))
            .unwrap();
        id
    };
    let deliver = |from: &ThreadId, to: &ThreadId, second: u8| {
        let key = format!("in_{second}");
        let event: LogEvent = serde_json::from_value(serde_json::json!({
            "type": "input.accepted", "inputId": key, "clientRequestId": key,
            "from": {"kind": "system"}, "mode": "followup", "text": "ready",
            "senderThreadId": from, "createdBy": "agent", "creationSource": "mcp"
        }))
        .unwrap();
        log.append_at(to, vec![event], &at(second)).unwrap();
    };
    let scan = |id| scan_workspace_data(&store, &KnownServers::default(), None, id);
    let drive = set(&["google-drive"]);
    let call = |id| tool_events(id, "mcp__google-drive_goat__get_file_metadata");
    let a = make("thr_a");
    let b = make("thr_b");
    let c = make("thr_c");
    let d = make("thr_d");
    deliver(&a, &b, 1);
    deliver(&b, &c, 2);
    log.append_at(&a, call(&a), &at(3)).unwrap();
    assert_eq!(scan(&c), Ok(set(&[])));
    assert_eq!(scan(&a), Ok(drive.clone()));
    log.append_at(&a, vec![workspace_data_event(&drive, true)], &at(4))
        .unwrap();
    assert_eq!(scan(&c), Ok(set(&[])), "sender scanned first");
    deliver(&a, &b, 5);
    deliver(&b, &d, 6);
    assert_eq!(scan(&c), Ok(set(&[])), "later input at an intermediate hop");
    assert_eq!(scan(&d), Ok(drive.clone()), "widest of two deliveries");
    assert_eq!(scan(&a), Ok(drive.clone()), "sender cache untouched");

    let early = make("thr_early");
    let receiver = make("thr_receiver");
    let mut events = call(&early);
    let completed = events.pop().unwrap();
    log.append_at(&early, events, &at(1)).unwrap();
    deliver(&early, &receiver, 2);
    log.append_at(&early, vec![completed], &at(3)).unwrap();
    assert_eq!(scan(&receiver), Ok(drive.clone()), "run spans delivery");
    let tied = make("thr_tied");
    deliver(&a, &tied, 3);
    assert_eq!(scan(&tied), Ok(drive.clone()), "equal time is ambiguous");
    log.append_at(&a, vec![workspace_data_event(&drive, false)], &at(7))
        .unwrap();
    assert_eq!(scan(&c), Ok(drive), "explicit marker is authoritative");
}

#[test]
fn content_from_another_thread_brings_its_set() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let source = thread(&host, "thr_source", |_| {});
    tool_call(&host, &source, "mcp__google-calendar_goat__list_events");
    // Older threads made from it, with no recorded set of their own.
    let side = thread(&host, "thr_side", |c| c.side_chat_of = Some(source.clone()));
    assert_eq!(host.workspace_data_of(&side), Ok(set(&["google-calendar"])));
    assert_eq!(
        host.inherited_workspace_data([&source]),
        Ok(vec!["google-calendar".to_owned()])
    );
    assert_eq!(host.inherited_workspace_data([]), Ok(vec![]));
    let gone = ThreadId::from("thr_gone");
    assert_eq!(host.workspace_data_of(&gone), Err(TaintUnavailable));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_thread_starts_with_its_parents_set() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let parent = thread(&host, "thr_parent", |c| {
        c.google_workspace_connectors = Some(vec!["gmail".into()]);
    });
    let new = |parent: Option<ThreadId>| crate::core::commands::NewThread {
        kind: goat2_contracts::ThreadKind::Worker,
        title: "child".into(),
        bot_id: None,
        parent: parent.map(|id| goat2_contracts::ParentRef::new(id, "item".into())),
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        engine: created().engine,
        project_id: None,
    };
    let child = crate::core::commands::create_thread(&host, None, new(Some(parent))).unwrap();
    assert_eq!(host.workspace_data_of(&child.id), Ok(set(&["gmail"])));
    let alone = crate::core::commands::create_thread(&host, None, new(None)).unwrap();
    assert_eq!(host.workspace_data_of(&alone.id), Ok(set(&[])));
    assert_eq!(lines(&host, &alone.id), 1);
}
