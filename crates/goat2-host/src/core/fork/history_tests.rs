use goat2_contracts::{
    Actor, AssistantMessagePhase, BlobRef, CreationSource, EngineDriver, EngineRef, Epoch,
    FollowUpMode, ForkedFrom, ItemCompleted, ItemId, LogEvent, LogLine, MessageId, RunId,
    ThreadCard, ThreadCreated, ThreadId, ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
    UserMessageInputIntent,
};

use super::history::{portable_context, render_items};
use crate::store::{LaneAStore, ThreadStore};

fn item(seq: u64, body: TurnItemBody, blob: Option<BlobRef>) -> LogLine {
    LogLine::new(
        seq,
        "2026-01-01T00:00:00Z",
        LogEvent::ItemCompleted(Box::new(ItemCompleted {
            run_id: RunId::new("run"),
            item: TurnItem {
                id: ItemId::new("item"),
                thread_id: ThreadId::new("thread"),
                run_id: Some(RunId::new("run")),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 0,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: None,
                completed_at: None,
                updated_at: "2026-01-01T00:00:00Z".into(),
                body,
            },
            engine_locator: None,
            blob,
        })),
    )
}

fn user(text: &str) -> TurnItemBody {
    TurnItemBody::UserMessage {
        created_by: Actor::User,
        creation_source: CreationSource::Web,
        message_id: MessageId::new("message"),
        sender_thread_id: None,
        input_intent: UserMessageInputIntent::TurnStart,
        text: text.into(),
        attachments: vec![],
    }
}

fn assistant(text: &str, phase: Option<AssistantMessagePhase>) -> TurnItemBody {
    TurnItemBody::AssistantMessage {
        phase,
        delivery: None,
        message_id: MessageId::new("message"),
        text: text.into(),
        attachments: None,
        streaming: false,
    }
}

fn create_thread(
    store: &LaneAStore,
    id: &ThreadId,
    forked_from: Option<ForkedFrom>,
    engine_ref: Option<EngineRef>,
) {
    let card: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            id,
            ThreadCreated {
                kind: ThreadKind::User,
                title: card.title,
                project_id: None,
                bot_id: None,
                side_chat_of: None,
                forked_from,
                engine_ref,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                parent: None,
                launched_by: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
            },
        )
        .unwrap();
}

fn append_user(store: &LaneAStore, id: &ThreadId, text: &str) -> u64 {
    let appended = store
        .append(id, vec![item(0, user(text), None).event])
        .unwrap();
    appended.lines.last().unwrap().seq
}

fn source_context(store: &LaneAStore, id: &ThreadId) -> String {
    source_context_result(store, id).unwrap()
}

fn source_context_result(
    store: &LaneAStore,
    id: &ThreadId,
) -> Result<String, Box<crate::api::CommandError>> {
    let lines = store.read_after(id, 0).unwrap();
    let lineage = link(store, id, lines.last().unwrap().seq);
    portable_context(store, &lineage, &lines, None)
}

fn link(store: &LaneAStore, id: &ThreadId, seq: u64) -> ForkedFrom {
    ForkedFrom {
        thread_id: id.clone(),
        seq,
        run_id: Some(RunId::new("run")),
        epoch: Some(store.card(id).unwrap().epoch),
    }
}

#[test]
fn fork_history_filters_orders_compacts_and_excludes_later() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thread");
    create_thread(&store, &id, None, None);
    let lines = vec![
        item(4, user("later"), None),
        item(
            3,
            assistant("answer\n 😀", Some(AssistantMessagePhase::FinalAnswer)),
            None,
        ),
        item(2, user("  안녕\n world  "), None),
        item(
            1,
            assistant("hidden", Some(AssistantMessagePhase::Commentary)),
            None,
        ),
    ];
    let text = portable_context(&store, &link(&store, &id, 3), &lines, None).unwrap();
    assert!(text.contains("User: 안녕 world\nAssistant: answer 😀\n"));
    assert!(!text.contains("later"));
    assert!(!text.contains("hidden"));
    let empty = portable_context(&store, &link(&store, &id, 1), &lines, None).unwrap();
    assert!(empty.contains("[empty history]"));
}

#[test]
fn fork_history_redacts_secrets_in_delivered_context() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thread");
    create_thread(&store, &id, None, None);
    let lines = vec![item(2, user("Authorization: Bearer abc.def.ghi"), None)];
    let text = portable_context(&store, &link(&store, &id, 2), &lines, None).unwrap();
    assert!(!text.contains("abc.def.ghi"));
    assert!(text.len() <= super::history::PORTABLE_CONTEXT_MAX_BYTES);
}

#[test]
fn fork_history_exact_and_over_budget_are_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thread");
    let lines = vec![item(2, user(&"한😀".repeat(30)), None)];
    let full = render_items(&store, &id, &lines, 1000).unwrap();
    assert_eq!(render_items(&store, &id, &lines, full.len()).unwrap(), full);
    for budget in 0..full.len() {
        let rendered = render_items(&store, &id, &lines, budget).unwrap();
        assert!(rendered.len() <= budget);
        if budget >= 20 {
            assert!(rendered.contains("[history truncated]"));
        }
    }
}

#[test]
fn fork_history_blob_resolution_omission_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thread");
    create_thread(&store, &id, None, None);
    let blobs = dir.path().join("threads/thread/blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::write(blobs.join("valid.txt"), "한국 😀").unwrap();
    std::fs::write(blobs.join("invalid.txt"), [0xff]).unwrap();
    std::fs::write(blobs.join("large.txt"), "😀".repeat(100)).unwrap();
    let reference = |path: &str, size_bytes| BlobRef {
        path: path.into(),
        size_bytes,
    };
    let valid = item(
        2,
        user("head"),
        Some(reference("blobs/valid.txt", "한국 😀".len() as u64)),
    );
    assert!(
        render_items(&store, &id, &[valid], 200)
            .unwrap()
            .contains("한국 😀")
    );
    let oversized = item(2, user("head"), Some(reference("../invalid", 1000)));
    let result = render_items(&store, &id, &[oversized], 100).unwrap();
    assert!(result.contains("[full message omitted: 1000 bytes]"));
    for blob in [
        reference("blobs/missing.txt", 1),
        reference("blobs/invalid.txt", 1),
        reference("blobs/valid.txt", 1),
        reference("blobs/large.txt", 1),
    ] {
        assert!(render_items(&store, &id, &[item(2, user("head"), Some(blob))], 200).is_err());
    }
}

#[test]
fn fork_history_preserves_oversized_blob_marker_after_full_history() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thread");
    let marker = "[full message omitted: 1000 bytes]";
    let lines = vec![
        item(2, user(&"앞😀".repeat(30)), None),
        item(
            3,
            user("head"),
            Some(BlobRef {
                path: "blobs/missing.txt".into(),
                size_bytes: 1000,
            }),
        ),
    ];
    let rendered = render_items(&store, &id, &lines, 80).unwrap();
    assert!(rendered.len() <= 80);
    assert!(rendered.contains(marker));
    assert!(rendered.contains("[history truncated]"));
    assert!(render_items(&store, &id, &lines, marker.len() - 1).is_err());
    let exact = render_items(&store, &id, &lines, marker.len()).unwrap();
    assert_eq!(exact, marker);
}

#[test]
fn fork_history_portable_oversized_blob_hides_host_path() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thread");
    create_thread(&store, &id, None, None);
    let blob_path = dir.path().join("private-data/unique-blob-name.txt");
    let lines = vec![item(
        2,
        user("head"),
        Some(BlobRef {
            path: blob_path.to_string_lossy().into_owned(),
            size_bytes: 100_000,
        }),
    )];
    let context = portable_context(&store, &link(&store, &id, 2), &lines, None).unwrap();
    assert!(context.contains("[full message omitted: 100000 bytes]"));
    assert!(!context.contains(dir.path().to_str().unwrap()));
    assert!(!context.contains("unique-blob-name.txt"));
}

#[test]
fn fork_history_portable_redacts_source_message() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thread");
    create_thread(&store, &id, None, None);
    let secret = "sk-proj-ABCDEFGHIJKLMNOP1234";
    append_user(&store, &id, &format!("key={secret}"));
    let context = source_context(&store, &id);
    assert!(!context.contains(secret));
    assert!(context.contains("key=[REDACTED]"));
    let lines = store.read_after(&id, 0).unwrap();
    let lineage = link(&store, &id, lines.last().unwrap().seq);
    for budget in 0..context.len() + 5 {
        let limited = portable_context(&store, &lineage, &lines, Some(budget)).unwrap();
        assert!(limited.len() <= budget);
        assert!(!limited.contains(secret));
    }
}

#[test]
fn fork_history_inherits_portable_and_native_source_context() {
    for engine_ref in [
        None,
        Some(EngineRef {
            driver: EngineDriver::Codex,
            id: "native-source".into(),
        }),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let parent = ThreadId::new("parent");
        let child = ThreadId::new("child");
        create_thread(&store, &parent, None, engine_ref);
        append_user(&store, &parent, "original");
        let fork_seq = append_user(&store, &parent, "parent own");
        append_user(&store, &parent, "after boundary");
        create_thread(&store, &child, Some(link(&store, &parent, fork_seq)), None);
        append_user(&store, &child, "child own");
        let context = source_context(&store, &child);
        let original = context.find("User: original").unwrap();
        let parent_own = context.find("User: parent own").unwrap();
        let child_own = context.find("User: child own").unwrap();
        assert!(original < parent_own && parent_own < child_own);
        assert!(!context.contains("after boundary"));
    }
}

#[test]
fn fork_history_missing_ancestor_fails() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let child = ThreadId::new("child");
    create_thread(
        &store,
        &child,
        Some(ForkedFrom {
            thread_id: ThreadId::new("missing"),
            seq: 2,
            run_id: Some(RunId::new("run")),
            epoch: Some(Epoch::new("missing-epoch")),
        }),
        None,
    );
    let error = source_context_result(&store, &child).unwrap_err();
    assert!(error.message.contains("ancestor missing is missing"));
}

#[test]
fn fork_history_ancestor_without_boundary_fails() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let parent = ThreadId::new("parent");
    let child = ThreadId::new("child");
    create_thread(&store, &parent, None, None);
    create_thread(
        &store,
        &child,
        Some(ForkedFrom {
            seq: 2,
            ..link(&store, &parent, 1)
        }),
        None,
    );
    let error = source_context_result(&store, &child).unwrap_err();
    assert!(error.message.contains("lacks boundary seq 2"));
}

#[test]
fn fork_history_tiny_budget_stays_bounded_with_empty_history() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("thread");
    create_thread(&store, &id, None, None);
    for budget in 0..128 {
        let lines = store.read_after(&id, 0).unwrap();
        let context =
            portable_context(&store, &link(&store, &id, 1), &lines, Some(budget)).unwrap();
        assert!(context.len() <= budget);
    }
}

#[test]
fn fork_history_refuses_absent_or_wrong_immediate_epoch() {
    for (epoch, expected) in [
        (None, "unknown epoch"),
        (Some(Epoch::new("wrong")), "epoch does not match"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let id = ThreadId::new("thread");
        create_thread(&store, &id, None, None);
        let mut lineage = link(&store, &id, 1);
        lineage.epoch = epoch;
        let error = portable_context(&store, &lineage, &store.read_after(&id, 0).unwrap(), None)
            .unwrap_err();
        assert!(error.message.contains(expected));
    }
}

#[test]
fn fork_history_refuses_absent_or_wrong_ancestor_epoch() {
    for (epoch, expected) in [
        (None, "unknown epoch"),
        (Some(Epoch::new("wrong")), "epoch does not match"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let parent = ThreadId::new("parent");
        let child = ThreadId::new("child");
        create_thread(&store, &parent, None, None);
        let mut lineage = link(&store, &parent, 1);
        lineage.epoch = epoch;
        create_thread(&store, &child, Some(lineage), None);
        let error = source_context_result(&store, &child).unwrap_err();
        assert!(error.message.contains(expected));
    }
}
