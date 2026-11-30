//! Codex native subagent state (src/subagents.rs) against v1's rules (CodexAdapterV2.ts
//! @916b5ccc1b2: registerSubagentThread :2240-2510, emitSubagentTaskUpdate :1922-1996,
//! updateSubagentStates :2588-2620, rememberSubagentTurnStarted :2165-2185).

use std::collections::BTreeMap;

use goat2_contracts::{ThreadId, TurnItemBody, TurnItemStatus};
use goat2_engine_codex::protocol::server::CollabAgentState;
use goat2_engine_codex::subagents::{Emit, Frame, Spawn, Subagents, TEXT_MAX_CHARS, TurnStart};

fn spawn<'a>(thread: &'a str, prompt: &'a str) -> Spawn<'a> {
    Spawn {
        thread,
        item_id: format!("call:{thread}"),
        origin_turn: "turn-1",
        ordinal: 3,
        started_ms: 1_795_953_000_000,
        prompt,
        title: None,
    }
}

fn states(thread: &str, status: &str, message: Option<&str>) -> BTreeMap<String, CollabAgentState> {
    BTreeMap::from([(
        thread.to_string(),
        CollabAgentState {
            status: status.into(),
            message: message.map(str::to_owned),
            agent_nickname: None,
        },
    )])
}

fn body(s: &Subagents, emit: &Emit) -> (TurnItemStatus, Option<String>, String) {
    let thread = ThreadId::new("goat-thread");
    let frame = Frame {
        thread_id: &thread,
        codex_thread: "parent",
        instance: "codex",
    };
    let p = s.project(emit, &frame, 1_795_953_001_000).unwrap();
    match p.item.body {
        TurnItemBody::Subagent { result, prompt, .. } => (p.item.status, result, prompt),
        other => panic!("{other:?}"),
    }
}

#[test]
fn collab_nickname_updates_a_spawned_agent() {
    let mut agents = Subagents::default();
    let initial = agents.register(spawn("child", "task")).unwrap();
    let thread = ThreadId::new("goat-thread");
    let frame = Frame {
        thread_id: &thread,
        codex_thread: "parent",
        instance: "codex",
    };
    assert_eq!(
        agents.project(&initial, &frame, 0).unwrap().item.title,
        None
    );
    let states: BTreeMap<String, CollabAgentState> = serde_json::from_value(
        serde_json::json!({"child": {"status": "running", "agentNickname": "Galileo"}}),
    )
    .unwrap();
    let update = agents.states(&states);
    assert_eq!(update, [Emit::Live("child".into())]);
    assert_eq!(
        agents
            .project(&update[0], &frame, 0)
            .unwrap()
            .item
            .title
            .as_deref(),
        Some("Galileo")
    );
}

#[test]
fn thread_started_nickname_before_spawn_and_missing_nickname() {
    use goat2_engine_codex::protocol::server::{Notification, parse_notification};
    let mut agents = Subagents::default();
    let notification = parse_notification(
        "thread/started",
        serde_json::json!({"thread": {"id": "child", "agent_nickname": "Averroes"}}),
    );
    let Notification::ThreadStarted {
        thread_id,
        agent_nickname: Some(nickname),
    } = notification
    else {
        panic!("nickname missing")
    };
    assert_eq!(agents.nickname(&thread_id, &nickname), None);
    let update = agents.register(spawn("child", "task")).unwrap();
    let thread = ThreadId::new("goat-thread");
    let frame = Frame {
        thread_id: &thread,
        codex_thread: "parent",
        instance: "codex",
    };
    assert_eq!(
        agents
            .project(&update, &frame, 0)
            .unwrap()
            .item
            .title
            .as_deref(),
        Some("Averroes")
    );
    assert!(agents.states(&states("child", "running", None)).is_empty());
    assert_eq!(
        agents
            .project(&update, &frame, 0)
            .unwrap()
            .item
            .title
            .as_deref(),
        Some("Averroes")
    );
}

#[test]
fn a_finished_subagent_keeps_its_status_until_a_real_turn_reopens_it() {
    // v1: settled && !reopen keeps the prior status; a child turn reopens it with no result.
    let mut s = Subagents::default();
    assert_eq!(s.register(spawn("c", "task")), Some(Emit::Live("c".into())));
    let done = s.states(&states("c", "completed", Some("all done")));
    assert_eq!(done, [Emit::Final("c".into())]);
    assert_eq!(body(&s, &done[0]).0, TurnItemStatus::Completed);
    assert_eq!(body(&s, &done[0]).1.as_deref(), Some("all done"));
    // A later state saying running does not reopen it; the same end is not stored twice.
    assert!(s.states(&states("c", "running", None)).is_empty());
    assert!(
        s.states(&states("c", "completed", Some("all done")))
            .is_empty()
    );
    assert!(!s.any_active());
    // A real child turn does, with the old result cleared.
    let TurnStart::Show(live) = s.turn_started("c", "t2") else {
        panic!("reopened")
    };
    assert_eq!(
        body(&s, &live),
        (TurnItemStatus::Running, None, "task".into())
    );
    assert!(s.any_active());
    let end = s.turn_completed("c", "t2", TurnItemStatus::Failed).unwrap();
    assert_eq!(body(&s, &end).0, TurnItemStatus::Failed);
}

#[test]
fn a_child_turn_seen_before_its_spawn_counts_once_the_spawn_registers() {
    let mut s = Subagents::default();
    assert_eq!(s.turn_started("c", "t1"), TurnStart::Nothing);
    s.register(spawn("c", "task"));
    // Its turn is known: its end ends the subagent.
    let end = s
        .turn_completed("c", "t1", TurnItemStatus::Completed)
        .unwrap();
    assert_eq!(body(&s, &end).0, TurnItemStatus::Completed);
    // A turn completion of a thread no spawn named is nothing.
    assert_eq!(s.turn_completed("x", "t9", TurnItemStatus::Completed), None);
}

#[test]
fn a_result_after_the_end_writes_the_item_again_and_long_texts_are_cut() {
    let mut s = Subagents::default();
    let long = "p".repeat(TEXT_MAX_CHARS + 10);
    s.register(spawn("c", &long));
    s.turn_started("c", "t1");
    let end = s
        .turn_completed("c", "t1", TurnItemStatus::Completed)
        .unwrap();
    let (_, result, prompt) = body(&s, &end);
    assert_eq!(result, None);
    assert_eq!(prompt.chars().count(), TEXT_MAX_CHARS);
    assert!(prompt.ends_with('…'));
    let again = s.result("c", "the answer").unwrap();
    assert_eq!(again, Emit::Final("c".into()));
    assert_eq!(body(&s, &again).1.as_deref(), Some("the answer"));
    assert_eq!(s.result("c", "the answer"), None);
}

#[test]
fn stop_interrupts_running_child_turns_and_sweeps_the_idle_ones() {
    let mut s = Subagents::default();
    s.register(spawn("a", "one"));
    s.register(spawn("b", "two"));
    s.turn_started("a", "ta");
    assert_eq!(s.stop("turn-1"), [("a".to_string(), "ta".to_string())]);
    // Only b runs no turn: it ends with the stopped turn; a ends when its turn reports.
    assert_eq!(s.sweep("turn-1"), [Emit::Final("b".into())]);
    assert_eq!(
        s.turn_completed("a", "ta", TurnItemStatus::Interrupted),
        Some(Emit::Final("a".into()))
    );
    // Work started late after the Stop is interrupted, not shown; new input clears that.
    s.register(spawn("c", "three"));
    s.stop("turn-1");
    assert_eq!(s.turn_started("c", "tc"), TurnStart::Interrupt);
    s.resume(&["c".to_string()]);
    assert!(matches!(
        s.turn_started("c", "tc2"),
        TurnStart::Nothing | TurnStart::Show(_)
    ));
}
