use super::*;
use crate::engine::fake::assistant_item;
use crate::store::LaneAStore;
use goat2_contracts::{
    FollowUpMode, InputMode, ItemCompleted, ItemId, NeedsYou, RunId, ThreadCreated, ThreadKind,
    ThreadWorkspace,
};

const AT: &str = "2026-10-24T07:30:00.000Z";

fn card() -> ThreadCard {
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.title = "Release tarball".into();
    card
}

fn message(seq: u64, role: &'static str, text: impl Into<String>) -> Message {
    Message {
        seq,
        role,
        at: AT.into(),
        text: text.into(),
    }
}

fn input(text: &str) -> QueuedInput {
    QueuedInput {
        input_id: InputId::new("input"),
        text: text.into(),
        source: InputSource::User,
        mode: InputMode::Followup,
        attachments: Vec::new(),
    }
}

#[tokio::test]
async fn note_skips_slash_commands_and_ordinary_threads_and_survives_a_failed_read() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(store);
    let missing = ThreadId::new("missing");
    let continued = engine_inputs(&store, None, &[input("continue")]).await;
    assert_eq!(continued[0].text, "continue");
    let inputs = engine_inputs(
        &store,
        Some(&missing),
        &[input("status?"), input(" \u{feff}/compact")],
    )
    .await;
    assert_eq!(
        inputs[0].text,
        format!("{SIDE_CHAT_NOTE}\n\n{UNREADABLE_PARENT}\n\nstatus?")
    );
    assert_eq!(inputs[1].text, " \u{feff}/compact");
    let slash_only = engine_inputs(&store, Some(&missing), &[input("/compact")]).await;
    assert_eq!(slash_only[0].text, "/compact");
}

#[tokio::test]
async fn collected_turn_prefixes_only_the_first_eligible_input() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(store);
    let inputs = engine_inputs(
        &store,
        Some(&ThreadId::new("missing")),
        &[input("/compact"), input("status?"), input("and next?")],
    )
    .await;
    assert_eq!(inputs[0].text, "/compact");
    assert_eq!(
        inputs[1].text,
        format!("{SIDE_CHAT_NOTE}\n\n{UNREADABLE_PARENT}\n\nstatus?")
    );
    assert_eq!(inputs[2].text, "and next?");
}

#[tokio::test]
async fn side_chat_note_applies_to_non_user_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(store);
    let parent = ThreadId::new("missing");
    for source in [
        InputSource::System,
        InputSource::Child {
            thread_id: ThreadId::new("child"),
        },
    ] {
        let inputs = engine_inputs(
            &store,
            Some(&parent),
            &[QueuedInput {
                source,
                ..input("continued")
            }],
        )
        .await;
        assert_eq!(
            inputs[0].text,
            format!("{SIDE_CHAT_NOTE}\n\n{UNREADABLE_PARENT}\n\ncontinued")
        );
    }
}

fn create_parent(store: &LaneAStore, parent: &ThreadId) {
    let card = card();
    store
        .create(
            parent,
            ThreadCreated {
                kind: ThreadKind::User,
                title: card.title,
                project_id: None,
                bot_id: None,
                side_chat_of: None,
                parent: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
            },
        )
        .unwrap();
}

fn answer(parent: &ThreadId, id: &str, text: &str) -> LogEvent {
    LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: RunId::new("run"),
        item: assistant_item(parent, &ItemId::new(id), "turn", text),
        engine_locator: None,
        blob: None,
    }))
}

#[test]
fn sparse_parent_history_reads_only_a_bounded_tail() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let parent = ThreadId::new("parent");
    create_parent(&store, &parent);
    let mut events = vec![answer(&parent, "old", "Outside the recent log window")];
    events.extend((0..512).map(|_| LogEvent::ThreadChanged(Box::default())));
    events.push(answer(&parent, "new", "Inside the recent log window"));
    store.append(&parent, events).unwrap();

    let context = read_parent(&store, &parent).unwrap();
    assert!(context.contains("Inside the recent log window"));
    assert!(
        !context.contains("Outside the recent log window"),
        "the sparse parent must not read back to the start of its log"
    );
    assert!(context.contains("Parent history was limited to recent log entries."));
}

#[test]
fn empty_messages_take_their_place_in_the_last_twelve() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let parent = ThreadId::new("parent");
    create_parent(&store, &parent);
    let events = std::iter::once(answer(&parent, "old", "Message before the last twelve"))
        .chain((0..11).map(|i| answer(&parent, &format!("blank-{i}"), " \u{feff} ")))
        .chain(std::iter::once(answer(&parent, "new", "Newest answer")))
        .collect();
    store.append(&parent, events).unwrap();

    let context = read_parent(&store, &parent).unwrap();
    assert!(context.contains("Newest answer"));
    assert!(!context.contains("Message before the last twelve"));
    assert_eq!(context.matches("[assistant ").count(), 1);
}

#[test]
fn parent_context_renders_a_running_parent_with_workspace_plan_and_steering() {
    let mut card = card();
    card.workspace = Some(ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Local,
        root: "/work".into(),
        worktree_path: Some("/work/release".into()),
        branch: Some("goat/release".into()),
        base_ref: None,
        managed: false,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    });
    let fold = Fold {
        active_run_id: Some(RunId::new("run")),
        active_run_reached_engine: true,
        ..Default::default()
    };
    let context = parent_context(
        &card,
        &fold,
        None,
        &[
            "Task list (1/2 done):".into(),
            "- [x] Prepare the tarball".into(),
            "- [>] Verify checks".into(),
        ],
        vec![
            message(1, "user", "Ship the tarball"),
            message(2, "assistant", "Preparing the tarball now"),
            message(3, "user", "계속"),
        ],
        false,
    );
    assert!(context.contains("Title: Release tarball\nStatus: running a turn right now"));
    assert!(context.contains("Workspace: branch goat/release, checkout /work/release"));
    assert!(
        context.contains("Task list (1/2 done):\n- [x] Prepare the tarball\n- [>] Verify checks")
    );
    assert!(context.find("Ship the tarball").unwrap() < context.find("계속").unwrap());
    assert!(context.ends_with("계속\n</parent_thread>"));
}

#[test]
fn parent_status_covers_idle_interrupted_and_pending_human_requests() {
    let mut card = card();
    let mut fold = Fold::default();
    assert_eq!(run_status(&card, &fold, None), "idle, no turn has run yet");
    fold.last_run_outcome = Some(RunOutcome::Interrupted);
    let context = parent_context(&card, &fold, None, &[], Vec::new(), false);
    assert!(context.contains("Status: idle, its latest turn was interrupted by the user"));
    assert!(context.contains("Recent conversation: none yet."));
    card.needs_you = Some(NeedsYou {
        kind: RequestKind::Approval,
        summary: "Approve this command".into(),
    });
    assert_eq!(
        run_status(&card, &fold, None),
        "waiting for the user to approve a request"
    );
    card.needs_you.as_mut().unwrap().kind = RequestKind::Question;
    assert_eq!(
        run_status(&card, &fold, None),
        "waiting for the user to answer a question"
    );
}

#[test]
fn transcript_keeps_the_last_twelve_and_limits_utf16_units() {
    let card = card();
    let fold = Fold::default();
    let short_messages = (0..30)
        .map(|i| message(i, "user", format!("turn {i}")))
        .collect();
    let short_context = parent_context(&card, &fold, None, &[], short_messages, false);
    assert!(short_context.contains("turn 18\n"));
    assert!(!short_context.contains("turn 17\n"));

    let long_messages = (0..30)
        .map(|i| message(i, "assistant", format!("turn {i} {}", "😀".repeat(2_000))))
        .collect();
    let long_context = parent_context(&card, &fold, None, &[], long_messages, false);
    let (_, transcript) = long_context
        .split_once("Recent conversation (oldest first):\n")
        .unwrap();
    let (transcript, _) = transcript.split_once("</parent_thread>").unwrap();
    assert!(transcript.contains("turn 29 "));
    assert!(!transcript.contains("turn 17 "));
    assert!(utf16_len(transcript) <= MAX_TRANSCRIPT_CHARS);
    assert_eq!(
        utf16_len(&clip(&"😀".repeat(700), MAX_MESSAGE_CHARS)),
        MAX_MESSAGE_CHARS + utf16_len(TRUNCATED)
    );
    assert_eq!(clip("x😀", 2), format!("x{TRUNCATED}"));
}
