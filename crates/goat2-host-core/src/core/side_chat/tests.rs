use super::*;
use crate::engine::fake::assistant_item;
use crate::store::LaneAStore;
use goat2_contracts::{
    FollowUpMode, InputMode, ItemCompleted, ItemId, NeedsYou, RunId, RunStarted, ThreadCreated,
    ThreadKind, ThreadWorkspace,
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
        streaming: false,
    }
}

fn no_live(_: &ThreadId) -> Vec<LiveAnswer> {
    Vec::new()
}

fn input(text: &str) -> QueuedInput {
    QueuedInput {
        context_records: Vec::new(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: InputId::new("input"),
        text: text.into(),
        source: InputSource::User,
        mode: InputMode::Followup,
        attachments: Vec::new(),
        model_override: None,
    }
}

#[tokio::test]
async fn note_skips_slash_commands_and_ordinary_threads_and_survives_a_failed_read() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(store);
    let missing = ThreadId::new("missing");
    let continued = engine_inputs(&store, None, &[input("continue")], no_live).await;
    assert_eq!(continued[0].text, "continue");
    let inputs = engine_inputs(
        &store,
        Some(&missing),
        &[input("status?"), input(" \u{feff}/compact")],
        no_live,
    )
    .await;
    assert_eq!(
        inputs[0].text,
        format!("{SIDE_CHAT_NOTE}\n\n{UNREADABLE_PARENT}\n\nstatus?")
    );
    assert_eq!(inputs[1].text, " \u{feff}/compact");
    let slash_only = engine_inputs(&store, Some(&missing), &[input("/compact")], no_live).await;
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
        no_live,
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
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                source,
                ..input("continued")
            }],
            no_live,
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
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: card.title,
                project_id: None,
                bot_id: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                parent: None,
                launched_by: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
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

    let context = read_parent(&store, &parent, Vec::new()).unwrap();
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

    let context = read_parent(&store, &parent, Vec::new()).unwrap();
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
        request_id: None,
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

fn live(id: &str, after_seq: u64, text: &str) -> LiveAnswer {
    LiveAnswer {
        item_id: ItemId::new(id),
        after_seq,
        at: AT.into(),
        text: clip(text, MAX_MESSAGE_CHARS),
    }
}

fn start_run() -> LogEvent {
    LogEvent::RunStarted(RunStarted {
        run_id: RunId::new("run"),
        input_ids: Vec::new(),
        generation: 1,
        engine_ref: None,
    })
}

// v1 SideChatParentContext.ts:92-97 and its test (:43-63): the answer the parent is still
// writing is shown with "(still writing)" after its time, in its place before later steering.
#[test]
fn a_running_parent_shows_the_answer_it_is_still_writing_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let parent = ThreadId::new("parent");
    create_parent(&store, &parent);
    let head = store
        .append(
            &parent,
            vec![start_run(), answer(&parent, "first", "Ship the tarball")],
        )
        .unwrap()
        .card
        .applied_seq;
    store
        .append(&parent, vec![answer(&parent, "later", "계속")])
        .unwrap();
    let context = read_parent(
        &store,
        &parent,
        vec![
            live("writing", head, "  Publishing the tarball now  "),
            // Completed after the live read: the log has it, so it is not shown twice.
            live("later", head, "계속"),
        ],
    )
    .unwrap();
    let (_, transcript) = context
        .split_once("Recent conversation (oldest first):\n")
        .unwrap();
    let lines: Vec<_> = transcript.lines().collect();
    assert!(lines[0].ends_with("] Ship the tarball"), "{context}");
    assert_eq!(
        lines[1],
        format!("[assistant {AT} (still writing)] Publishing the tarball now")
    );
    assert!(lines[2].ends_with("Z] 계속"), "{context}");
    assert_eq!(lines[3], "</parent_thread>");
    assert_eq!(context.matches("계속").count(), 1);
    assert_eq!(context.matches(STILL_WRITING).count(), 1);
}

#[test]
fn an_unfinished_answer_is_dropped_once_the_parent_run_ended() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let parent = ThreadId::new("parent");
    create_parent(&store, &parent);
    store
        .append(&parent, vec![answer(&parent, "done", "Finished answer")])
        .unwrap();
    let context = read_parent(&store, &parent, vec![live("writing", 1, "Never finished")]).unwrap();
    assert!(context.contains("Finished answer"));
    assert!(!context.contains("Never finished"));
    assert!(!context.contains(STILL_WRITING));
}

#[test]
fn a_long_unfinished_answer_is_cut_where_its_whole_text_would_be() {
    let card = card();
    let fold = Fold::default();
    let long = format!("{}  tail", "😀".repeat(900));
    let streaming = |text: String| Message {
        streaming: true,
        ..message(1, "assistant", text)
    };
    for before in [0, 7_000] {
        let render = |last: Message| {
            let older = (before > 0).then(|| message(0, "user", "x".repeat(before)));
            let messages = older.into_iter().chain([last]).collect();
            parent_context(&card, &fold, None, &[], messages, false)
        };
        // The live copy is clipped under the lock; the rendered cut matches the full text's.
        let whole = render(streaming(long.clone()));
        let clipped = render(streaming(clip(&long, MAX_MESSAGE_CHARS)));
        assert_eq!(clipped, whole);
        assert!(whole.contains(&format!("{STILL_WRITING}] 😀")));
        assert!(whole.contains(TRUNCATED));
    }
}
