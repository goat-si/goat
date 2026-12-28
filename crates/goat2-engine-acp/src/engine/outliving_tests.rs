//! The background command hold and the commands that outlive their run, against the engine's
//! state: a flavor whose child records the test controls makes every look the hold takes
//! deterministic (no race between a writer and the hold's timer).

use std::sync::atomic::AtomicU64;
use std::sync::mpsc as std_mpsc;
use std::time::Instant;

use super::test_support::*;
use super::*;

const CHILD_A: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
const CHILD_B: &str = "b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e";

/// A flavor whose native subagents' records grow on demand: while `growing`, every look finds
/// a longer record; `looks` counts the looks; `gate` holds the next look until released.
#[derive(Default)]
struct ChildRecords {
    growing: AtomicBool,
    len: AtomicU64,
    looks: AtomicU64,
    gate: Mutex<Option<(std_mpsc::Sender<()>, std_mpsc::Receiver<()>)>>,
}

impl AcpFlavor for ChildRecords {
    fn driver(&self) -> &str {
        "antigravity"
    }
    fn engine_driver(&self) -> goat2_contracts::EngineDriver {
        goat2_contracts::EngineDriver::Antigravity
    }
    fn launch(&self, _: &SessionSpec) -> Result<crate::LaunchCommand, EngineError> {
        Err(EngineError::Unsupported("test flavor".into()))
    }
    fn extract_subagent(
        &self,
        tool: &crate::items::ToolState,
    ) -> Option<crate::flavor::SubagentUpdate> {
        crate::agents::antigravity_subagent::subagent_update(tool)
    }
    /// As Antigravity: a completed run completes the subagents it left running.
    fn subagents_complete_on_turn_completion(&self) -> bool {
        true
    }
    fn subagent_child_record_len(&self, _child: &str) -> Option<u64> {
        let gate = self.gate.lock().unwrap().take();
        if let Some((started, release)) = gate {
            started.send(()).unwrap();
            release
                .recv_timeout(Duration::from_secs(10))
                .expect("the test releases the look");
        }
        self.looks.fetch_add(1, Ordering::SeqCst);
        Some(if self.growing.load(Ordering::SeqCst) {
            self.len.fetch_add(1, Ordering::SeqCst) + 1
        } else {
            self.len.load(Ordering::SeqCst)
        })
    }
}

fn shared_with(
    flavor: Arc<dyn AcpFlavor>,
    hold: Duration,
) -> (Arc<Shared>, mpsc::UnboundedReceiver<EngineEvent>) {
    let (mut shared, rx) = test_shared();
    let fields = Arc::get_mut(&mut shared).expect("not shared yet");
    fields.flavor = flavor;
    fields.background_command_hold = hold;
    (shared, rx)
}

/// Install run `turn_id` / `prompt_seq` whose prompt answered `end_turn` and that is held for a
/// named native background command, with a running native subagent on child session `child`
/// whose record measured 0 when the hold starts.
fn hold_run_with_child(shared: &Arc<Shared>, turn_id: &str, prompt_seq: u64, child: &str) {
    let mut guard = shared.state.lock().unwrap();
    let state = &mut *guard;
    let mut turn = active_turn(1, "go");
    turn.turn_id = turn_id.to_owned();
    turn.prompt_seq = prompt_seq;
    let mut out = Vec::new();
    {
        let mut turn_ref = Some(crate::subagents::TurnRef {
            turn_id,
            projector: &mut turn.projector,
        });
        let call = format!("call_inv_{turn_id}");
        for update in [
            json!({"sessionUpdate": "tool_call", "toolCallId": call, "title": "Run invoke_subagent", "kind": "other",
                "status": "in_progress", "rawInput": {"Role": "runner", "Prompt": "Run the suite"}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": call, "status": "completed",
                "rawOutput": {"conversationId": child}}),
        ] {
            state.subagents.root_tool(
                shared.flavor.as_ref(),
                false,
                &update,
                &mut turn_ref,
                &mut out,
            );
        }
    }
    assert_eq!(
        state.subagents.running_children(turn_id),
        vec![child.to_owned()]
    );
    assert!(
        !state
            .subagents
            .note_child_record_lengths(turn_id, &[(child.to_owned(), Some(0))]),
        "a first measure is a baseline"
    );
    turn.prompt_settled = Some(Ok(json!({"stopReason": "end_turn"})));
    turn.background_only_deferral = true;
    turn.background_hold_armed = true;
    turn.background_command_tasks.insert("task-1".into());
    turn.last_deferred_update = Instant::now();
    state.turn = Some(turn);
}

fn finished(rx: &mut mpsc::UnboundedReceiver<EngineEvent>) -> Vec<String> {
    let mut turns = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let EngineEvent::TurnFinished { turn_id, .. } = event {
            turns.push(turn_id);
        }
    }
    turns
}

fn follow_up() -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "follow-up".into(),
        text: "also update the docs".into(),
        attachments: vec![],
    }]
}

/// Wait (bounded) until `ready` holds.
async fn wait_for(what: &str, ready: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ready() {
            // discipline-allow: test-fixed-sleep poll step of a wait bounded by the timeout above
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

/// A run held for a background command stays open while its native subagent's record grows, and
/// the hold ends it once the record stops growing. The record is measured off the state lock, on
/// the blocking pool; every look here finds it longer, so however late a look runs it refreshes
/// the hold before it checks it.
#[tokio::test]
async fn a_held_run_stays_open_while_its_child_record_grows() {
    let records = Arc::new(ChildRecords::default());
    let (shared, mut rx) = shared_with(records.clone(), Duration::from_millis(400));
    hold_run_with_child(&shared, "turn-1", 1, CHILD_A);
    records.growing.store(true, Ordering::SeqCst);
    shared.arm_background_hold("turn-1".into(), 1);

    // Twelve looks, a quarter of the hold apart: three holds long.
    wait_for("the hold keeps looking at the record", || {
        records.looks.load(Ordering::SeqCst) >= 12
    })
    .await;
    assert!(
        finished(&mut rx).is_empty(),
        "the run ended while its subagent's record grew"
    );

    records.growing.store(false, Ordering::SeqCst);
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(EngineEvent::TurnFinished { turn_id, outcome }) = rx.recv().await {
                return (turn_id, outcome);
            }
        }
    })
    .await
    .expect("the hold ends the run once the record stopped growing");
    assert_eq!(ended, ("turn-1".to_owned(), TurnOutcome::Done));
}

/// A look in flight when its run ends is dropped: it never refreshes or ends the run that
/// follows, and the hold of the ended run stops.
#[tokio::test]
async fn a_look_taken_while_its_run_ended_is_dropped() {
    let records = Arc::new(ChildRecords::default());
    let (started_tx, started_rx) = std_mpsc::channel();
    let (release_tx, release_rx) = std_mpsc::channel();
    *records.gate.lock().unwrap() = Some((started_tx, release_rx));
    records.growing.store(true, Ordering::SeqCst);
    let (shared, mut rx) = shared_with(records.clone(), Duration::from_secs(60));
    hold_run_with_child(&shared, "turn-1", 1, CHILD_A);
    let idle_count = Arc::strong_count(&shared);
    shared.arm_background_hold("turn-1".into(), 1);

    // The hold's look is in flight, off the lock: the run ends and the next run is held.
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .expect("the hold's look started");
    assert!(shared.finalize("turn-1", 1, Ok(json!({"stopReason": "end_turn"}))));
    assert_eq!(finished(&mut rx), ["turn-1"]);
    hold_run_with_child(&shared, "turn-2", 2, CHILD_B);
    let held_since = shared
        .state
        .lock()
        .unwrap()
        .turn
        .as_ref()
        .map(|turn| turn.last_deferred_update);

    release_tx.send(()).unwrap();
    // The ended run's hold lets go of the session once it dropped the stale look.
    wait_for("the ended run's hold stops", || {
        Arc::strong_count(&shared) == idle_count
    })
    .await;
    assert_eq!(records.looks.load(Ordering::SeqCst), 1);
    let state = shared.state.lock().unwrap();
    let turn = state.turn.as_ref().expect("the next run is still open");
    assert_eq!(turn.turn_id, "turn-2");
    assert_eq!(Some(turn.last_deferred_update), held_since);
    drop(state);
    assert!(finished(&mut rx).is_empty());
}

/// The tracker applies a measure only to a child still running in the measured turn.
#[test]
fn a_measure_for_a_finished_child_or_another_turn_is_ignored() {
    let records = Arc::new(ChildRecords::default());
    let (shared, _rx) = shared_with(records, Duration::from_secs(60));
    hold_run_with_child(&shared, "turn-1", 1, CHILD_A);
    let mut state = shared.state.lock().unwrap();
    let grown = |len| vec![(CHILD_A.to_owned(), Some(len))];
    assert!(
        !state
            .subagents
            .note_child_record_lengths("turn-2", &grown(5))
    );
    assert!(
        !state
            .subagents
            .note_child_record_lengths("turn-1", &[(CHILD_A.to_owned(), None)])
    );
    assert!(
        state
            .subagents
            .note_child_record_lengths("turn-1", &grown(5))
    );
    assert!(
        !state
            .subagents
            .note_child_record_lengths("turn-1", &grown(5))
    );
    let mut out = Vec::new();
    state
        .subagents
        .turn_settled(&ChildRecords::default(), "turn-1", false, false, &mut out);
    assert!(state.subagents.running_children("turn-1").is_empty());
    assert!(
        !state
            .subagents
            .note_child_record_lengths("turn-1", &grown(9))
    );
}

/// Expired commands never take the room of a live one, and at the cap the oldest makes room.
#[test]
fn outliving_commands_prune_before_the_cap_and_evict_the_oldest() {
    let hold = Duration::from_secs(60);
    let start = Instant::now();
    let mut kept = outliving::OutlivingCommands::default();
    for n in 0..256 {
        kept.keep(&format!("old-{n}"), start, hold);
    }
    let later = start + hold * 2;
    kept.keep("live", later, hold);
    assert!(kept.any_live(later + Duration::from_secs(1), hold));
    kept.forget("live");
    assert!(!kept.any_live(later + Duration::from_secs(1), hold));

    let mut full = outliving::OutlivingCommands::default();
    for n in 0..256u64 {
        full.keep(&format!("cmd-{n}"), start + Duration::from_millis(n), hold);
    }
    let newest = start + Duration::from_secs(1);
    full.keep("newest", newest, hold);
    // The oldest made room; the newest and the next oldest are kept.
    full.forget("newest");
    full.forget("cmd-1");
    for n in 2..256 {
        full.forget(&format!("cmd-{n}"));
    }
    assert!(
        !full.any_live(newest, hold),
        "cmd-0 was the one evicted, so nothing is left"
    );
}

/// 256 commands kept by earlier runs expire while a run is open (the session reports work for
/// the open run, so nothing prunes them then). The command that run leaves running is still kept
/// when it ends, and keeps the agent process.
#[test]
fn expired_commands_never_crowd_out_a_live_one() {
    let hold = Duration::from_secs(1);
    let (shared, _rx) = shared_with(Arc::new(crate::agents::grok::Grok::default()), hold);
    let ended_long_ago = Instant::now()
        .checked_sub(hold * 3)
        .expect("this process has run longer than the hold");
    {
        let mut state = shared.state.lock().unwrap();
        for n in 0..256 {
            state
                .outliving_commands
                .keep(&format!("old-{n}"), ended_long_ago, hold);
        }
        let mut turn = active_turn(1, "go");
        turn.background_command_tasks.insert("live".into());
        turn.unnamed_background_command_tasks.insert("live".into());
        state.turn = Some(turn);
    }
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    assert!(shared.finalize("turn-1", 1, Ok(json!({"stopReason": "end_turn"}))));
    assert!(
        session.has_pending_background_work(),
        "the command the run left running keeps the process"
    );
}

/// A follow-up never ends a held run while a native subagent it started still runs: the run's
/// end would mark that subagent completed while it works. Once the subagent ended, a follow-up
/// ends the held run.
#[tokio::test]
async fn a_follow_up_keeps_the_hold_while_a_subagent_of_the_run_still_runs() {
    let records = Arc::new(ChildRecords::default());
    let (shared, mut rx) = shared_with(records, Duration::from_secs(60));
    hold_run_with_child(&shared, "turn-1", 1, CHILD_A);
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };

    let steered = session.steer("turn-1", follow_up()).await;
    assert!(
        matches!(steered, SteerResult::Declined { .. }),
        "{steered:?}"
    );
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    assert!(
        !events.iter().any(|event| matches!(
            event,
            EngineEvent::TurnFinished { .. } | EngineEvent::ItemCompleted { .. }
        )),
        "the follow-up ended the run under a running subagent: {events:#?}"
    );
    {
        let state = shared.state.lock().unwrap();
        let turn = state.turn.as_ref().expect("the run is still held");
        assert_eq!(turn.turn_id, "turn-1");
        assert!(turn.prompt_settled.is_some());
        assert_eq!(state.subagents.running_children("turn-1"), [CHILD_A]);
    }

    {
        let mut guard = shared.state.lock().unwrap();
        let state = &mut *guard;
        let turn = state.turn.as_mut().expect("held run");
        let mut turn_ref = Some(crate::subagents::TurnRef {
            turn_id: &turn.turn_id,
            projector: &mut turn.projector,
        });
        let mut out = Vec::new();
        state.subagents.finish(
            shared.flavor.as_ref(),
            CHILD_A,
            TurnItemStatus::Completed,
            Some("Suite passed.".into()),
            &mut turn_ref,
            &mut out,
        );
        assert!(state.subagents.running_children("turn-1").is_empty());
    }
    let steered = session.steer("turn-1", follow_up()).await;
    assert!(
        matches!(steered, SteerResult::Declined { .. }),
        "{steered:?}"
    );
    assert_eq!(finished(&mut rx), ["turn-1"]);
}

/// The agent process ending ends the commands that outlived their runs with it, so a session
/// handle kept after the exit no longer reports work for them.
#[test]
fn the_process_ending_releases_the_commands_that_outlived_their_run() {
    let hold = Duration::from_secs(60);
    let (shared, _rx) = shared_with(Arc::new(crate::agents::grok::Grok::default()), hold);
    shared
        .state
        .lock()
        .unwrap()
        .outliving_commands
        .keep("task-1", Instant::now(), hold);
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    assert!(session.has_pending_background_work());
    shared.on_exit("the agent exited (exit status: 1)".into());
    assert!(!session.has_pending_background_work());
}

#[tokio::test]
async fn has_pending_background_work_covers_starting_pending_requests_and_mcp_in_flight() {
    let (shared, _rx) = test_shared();
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    assert!(!session.has_pending_background_work());

    // 1. Turn start in flight (`state.starting`)
    shared.state.lock().unwrap().starting = true;
    assert!(
        session.has_pending_background_work(),
        "in-flight turn start must block idle reclaim"
    );
    shared.state.lock().unwrap().starting = false;
    assert!(!session.has_pending_background_work());

    // 2. Open pending request (`state.pending`)
    let (responder, _out) = test_responder("session/request_permission", json!({})).await;
    shared.state.lock().unwrap().pending.insert(
        "req-1".into(),
        Pending::Elicitation {
            responder: responder.into(),
            form: None,
            url_attempt: None,
            nested: false,
        },
    );
    assert!(
        session.has_pending_background_work(),
        "open pending ACP request must block idle reclaim"
    );
    shared.state.lock().unwrap().pending.clear();
    assert!(!session.has_pending_background_work());
}

#[test]
fn v2_echo_suppression_consumes_multi_block_user_message_chunks() {
    let init = InitializeInfo {
        protocol_version: 2,
        ..Default::default()
    };
    let blocks = vec![
        ContentBlock::Text(TextContent::new("[GOAT runtime note: idle resume]")),
        ContentBlock::Text(TextContent::new("continue please")),
    ];
    let mut turn = active_turn(2, "continue please");
    turn.set_outgoing_prompt(outgoing_v2_prompt(Some(&init), &blocks));

    assert!(
        turn.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "[GOAT runtime note: idle resume]"}})
        ),
        "first echoed block of multi-block prompt must be consumed"
    );
    assert!(
        turn.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "continue please"}})
        ),
        "second echoed block of multi-block prompt must be consumed"
    );
    assert!(
        !turn.consumes_echoed_prompt(
            "user_message_chunk",
            &json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "injected later"}})
        ),
        "subsequent injected user chunk after echo must not be consumed"
    );
}

#[tokio::test]
async fn stop_for_idle_reclaim_records_only_when_clean_and_crash_clears_marker() {
    // 1. Clean idle reclaim records marker and is idempotent on repeat calls.
    let (shared, _rx) = test_shared();
    shared.stop_for_idle_reclaim().await;
    shared.stop_for_idle_reclaim().await;
    assert!(
        shared.idle_reclaimed.take("test", "sess-1"),
        "clean idle reclaim must record marker and preserve it across idempotent calls"
    );

    // 2. Concurrent crash (`on_exit`) before idle reclaim leaves no marker and clears stale ones.
    let (shared2, _rx2) = test_shared();
    shared2.idle_reclaimed.record("test", "sess-1");
    shared2.on_exit("the agent exited (exit status: 1)".into());
    assert!(
        !shared2.idle_reclaimed.take("test", "sess-1"),
        "unexpected exit must clear any stale idle-reclaim marker"
    );

    // 3. Session already marked `closing` (e.g. restart-after-error) refuses idle-reclaim marker.
    let (shared3, _rx3) = test_shared();
    shared3.closing.store(true, Ordering::SeqCst);
    shared3.stop_for_idle_reclaim().await;
    assert!(
        !shared3.idle_reclaimed.take("test", "sess-1"),
        "closing session must not record planned idle-reclaim marker"
    );

    // 4. `force_stop` after/racing `stop_for_idle_reclaim` clears the recorded marker.
    let (shared4, _rx4) = test_shared();
    shared4.stop_for_idle_reclaim().await;
    shared4.force_stop("force-stop".into()).await;
    assert!(
        !shared4.idle_reclaimed.take("test", "sess-1"),
        "force_stop losing `stopping` to stop_for_idle_reclaim must still clear the marker"
    );
}

#[test]
fn outliving_capacity_eviction_marks_had_expired() {
    let mut kept = super::outliving::OutlivingCommands::default();
    let t0 = Instant::now();
    for i in 0..=super::outliving::MAX_OUTLIVING_COMMANDS {
        kept.keep(
            &format!("task-{i}"),
            t0 + Duration::from_millis(i as u64),
            Duration::from_secs(600),
        );
    }
    assert!(
        kept.had_expired(),
        "capacity eviction of an unreported outliving command must trip had_expired"
    );
}

#[tokio::test]
async fn swarm_inboxes_staggered_keep_parent_live_until_both_finish() {
    swarm_inboxes(SwarmCase::Staggered).await;
}

#[tokio::test]
async fn swarm_inboxes_simultaneous_keep_parent_live_until_both_finish() {
    swarm_inboxes(SwarmCase::Simultaneous).await;
}

#[tokio::test]
async fn swarm_inboxes_identical_unnamed_workers_release_parent() {
    swarm_inboxes(SwarmCase::Identical).await;
}

#[tokio::test]
async fn swarm_inboxes_late_batch_input_and_replay_keep_worker_identity() {
    swarm_inboxes(SwarmCase::LateInput).await;
}

#[tokio::test]
async fn swarm_inbox_only_identical_prompts_bind_both_workers() {
    swarm_inboxes(SwarmCase::InboxOnly).await;
}

#[tokio::test]
async fn swarm_inbox_roster_keeps_working_sibling_live_until_parked() {
    swarm_inboxes(SwarmCase::Roster).await;
}

#[derive(PartialEq)]
enum SwarmCase {
    InboxOnly,
    Roster,
    Staggered,
    Simultaneous,
    Identical,
    LateInput,
}

// Exercise the real session notification, disk watch, and prompt settlement paths. No mock
// process or timer-based ordering: the second worker finishes only after the first item arrives.
async fn swarm_inboxes(case: SwarmCase) {
    let staggered = matches!(case, SwarmCase::Staggered | SwarmCase::LateInput);
    let identical = matches!(case, SwarmCase::Identical | SwarmCase::InboxOnly);
    use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
    use crate::agents::antigravity_auth::AntigravityProfile;
    const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let (mut shared, mut rx) = test_shared_with(None, Some(InitializeInfo::default()));
    let fields = Arc::get_mut(&mut shared).unwrap();
    fields.flavor = Arc::new(Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "agy".into(),
                harness_path: None,
                version: Some("1.5.28".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(dir.path(), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(HashMap::new()),
        }),
        ..Default::default()
    });
    fields.session_id = OnceLock::from(PARENT.to_owned());
    fields.subagent_idle_watch = Some(SubagentIdleWatch {
        poll_interval: Duration::from_millis(10),
        quiet: Duration::ZERO,
    });
    fields.deferred_finalize = Duration::ZERO;
    let state = fields.state.get_mut().unwrap();
    state
        .subagents
        .configure("thread-1".into(), "antigravity", "antigravity");
    state.subagents.set_session(PARENT);
    state.turn = Some(active_turn(1, "audit"));

    let brain = |id: &str| {
        dir.path()
            .join(format!("antigravity-acp/brain/{id}/.system_generated"))
    };
    let write = |path: PathBuf, body: Value| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{body}\n")).unwrap();
    };
    let launch = |id: &str| {
        write(
            brain(id).join("messages/launch.json"),
            json!({
                "sender": PARENT, "recipient": id, "content": (case == SwarmCase::InboxOnly).then_some("audit"),
                "sourceMetadata":{"tool":{
                    "conversationId": PARENT, "toolCall":{"name":"swarm","id":"batch"}
                }}
            }),
        )
    };
    let prompt = json!({"step_index":0,"type":"USER_INPUT","content":"audit"});
    let done = |id: &str, answer: &str| {
        let response = json!({
            "step_index":1, "type":"PLANNER_RESPONSE","status":"DONE","content":answer,"tool_calls":[]
        });
        if case == SwarmCase::Identical {
            std::fs::write(
                brain(id).join("logs/transcript.jsonl"),
                format!("{prompt}\n{response}\n"),
            )
            .unwrap();
        } else {
            write(brain(id).join("logs/transcript.jsonl"), response);
        }
    };
    let (roles, titles) = if identical {
        (["red", "blue"], ["Swarm worker 1", "Swarm worker 2"])
    } else {
        (["audit-1", "audit-2"], ["@audit-1", "@audit-2"])
    };
    for (index, id) in [CHILD_A, CHILD_B].into_iter().enumerate() {
        if case == SwarmCase::Identical {
            write(brain(id).join("logs/transcript.jsonl"), prompt.clone());
        }
        let role = roles[index];
        write(
            brain(PARENT).join(format!("subagents/{id}.json")),
            json!({
                "conversationId":id, "spawnStepIndex":index,
                "subagentDescriptor":{"role":format!("Swarm Worker ({role})")}
            }),
        );
    }
    let roster = |mode: &str| {
        write(
            brain(PARENT).join("swarm/members.json"),
            json!({"members": {
                "audit-1":{"conversation_id":CHILD_A,"role":"worker","wake_mode":mode},
                "audit-2":{"conversation_id":CHILD_B,"role":"worker","wake_mode":"mentions"}
            }}),
        );
    };
    if case == SwarmCase::Roster {
        done(CHILD_A, "first answer");
        roster("working");
        assert!(
            shared
                .flavor
                .subagent_child_idle(PARENT, CHILD_A, &str::to_owned)
                .is_none(),
            "a working member's DONE step does not finish the worker"
        );
    }
    let notify = |update: Value| {
        shared.on_notification(
            "session/update",
            json!({"sessionId":PARENT,"update":update}),
        );
    };
    let partial = json!({"sessionUpdate":"tool_call","toolCallId":"batch","title":"Run swarm",
        "kind":"other","status":"in_progress","rawInput":{"action":"add","name":"audit"}});
    if case == SwarmCase::LateInput {
        notify(partial.clone());
    }
    // Worker 2 wins the race despite sorting second by descriptor.
    launch(CHILD_B);
    if !staggered {
        launch(CHILD_A);
    }
    done(CHILD_B, "second answer");
    if case == SwarmCase::LateInput {
        // Run a discovery pass synchronously before the task list arrives.
        let mut guard = shared.state.lock().unwrap();
        let tracker = &mut guard.subagents;
        if let Some(due) = tracker.idle_watch_due("turn-1", i64::MAX, 0) {
            for (task, child) in shared.flavor.resolve_subagent_children(
                PARENT,
                &due.unbound,
                &due.excluded_children,
            ) {
                tracker.bind_discovered_child(
                    shared.flavor.as_ref(),
                    "turn-1",
                    &task,
                    &child,
                    &mut None,
                    &mut Vec::new(),
                );
            }
        }
    }
    let input = if identical {
        json!({"action":"add","n":2,"brief":"audit"})
    } else {
        json!({"action":"add","name":"audit","tasks":["first","second"]})
    };
    let full = if case == SwarmCase::LateInput {
        json!({"sessionUpdate":"tool_call_update","toolCallId":"batch","rawInput":input})
    } else {
        json!({"sessionUpdate":"tool_call","toolCallId":"batch","title":"Run swarm",
               "kind":"other","status":"in_progress","rawInput":input})
    };
    notify(full.clone());
    let completed =
        json!({"sessionUpdate":"tool_call_update","toolCallId":"batch","status":"completed"});
    notify(completed.clone());
    if case == SwarmCase::LateInput {
        notify(full);
        notify(partial);
        notify(completed);
    }
    let first = next_subagent_item(&mut rx).await;
    // A normal launch alongside the swarm still uses agy's complete-on-turn-end rule.
    if !staggered {
        shared.on_notification("session/update", json!({"sessionId":PARENT,"update":{
            "sessionUpdate":"tool_call","toolCallId":"single","title":"Run invoke_subagent",
            "kind":"other","status":"completed","rawInput":{"Role":"solo","Prompt":"independent"}
        }}));
    }
    assert!(shared.settle("turn-1", 1, Ok(json!({"stopReason":"end_turn"}))));
    {
        let guard = shared.state.lock().unwrap();
        let turn = guard
            .turn
            .as_ref()
            .expect("worker 1 must still hold the parent");
        assert!(turn.prompt_settled.is_some() && deferred_work(&guard, turn));
    }
    assert_eq!(first.title.as_deref(), Some(titles[1]));
    assert!(
        matches!(&first.body, TurnItemBody::Subagent {child_session_id: Some(id), result: Some(result), ..}
        if id == CHILD_B && result == "second answer")
    );
    if staggered {
        launch(CHILD_A);
    }
    if case == SwarmCase::Roster {
        roster("mentions");
    } else {
        done(CHILD_A, "first answer");
    }
    let last = next_subagent_item(&mut rx).await;
    assert_ne!(first.id, last.id);
    assert_eq!(last.title.as_deref(), Some(titles[0]));
    assert!(
        matches!(&last.body, TurnItemBody::Subagent {child_session_id: Some(id), result: Some(result), ..}
        if id == CHILD_A && result == "first answer")
    );
    if !staggered {
        let single = next_subagent_item(&mut rx).await;
        assert_eq!(single.title.as_deref(), Some("solo"));
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match rx.recv().await.unwrap() {
                EngineEvent::TurnFinished { turn_id, outcome } => {
                    assert_eq!((turn_id, outcome), ("turn-1".to_owned(), TurnOutcome::Done));
                    break;
                }
                EngineEvent::ItemCompleted { item, .. }
                    if matches!(item.body, TurnItemBody::Subagent { .. }) =>
                {
                    panic!("duplicate child")
                }
                _ => {}
            }
        }
    })
    .await
    .expect("last worker releases the parent");
}

async fn next_subagent_item(rx: &mut mpsc::UnboundedReceiver<EngineEvent>) -> TurnItem {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match rx.recv().await.unwrap() {
                EngineEvent::ItemCompleted { item, .. }
                    if matches!(item.body, TurnItemBody::Subagent { .. }) =>
                {
                    assert_eq!(item.status, TurnItemStatus::Completed);
                    return *item;
                }
                EngineEvent::TurnFinished { .. } => panic!("parent ended before both workers"),
                _ => {}
            }
        }
    })
    .await
    .expect("expected a completed subagent item")
}

/// One native subagent whose own session is known holds its finished run as a batch does: the run
/// ends with the child's answer, and never says the child is done while it still works.
#[tokio::test]
async fn a_single_bound_subagent_keeps_its_finished_run_until_it_answers() {
    use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
    use crate::agents::antigravity_auth::AntigravityProfile;
    const PARENT: &str = "4bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    let dir = tempfile::tempdir().unwrap();
    let (mut shared, mut rx) = test_shared_with(None, Some(InitializeInfo::default()));
    let fields = Arc::get_mut(&mut shared).unwrap();
    fields.flavor = Arc::new(Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation {
                executable_path: "agy".into(),
                harness_path: None,
                version: Some("1.5.28".into()),
                managed: false,
            },
            profile: AntigravityProfile::new(dir.path(), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(HashMap::new()),
        }),
        ..Default::default()
    });
    fields.session_id = OnceLock::from(PARENT.to_owned());
    fields.subagent_idle_watch = Some(SubagentIdleWatch {
        poll_interval: Duration::from_millis(10),
        quiet: Duration::ZERO,
    });
    fields.deferred_finalize = Duration::ZERO;
    let state = fields.state.get_mut().unwrap();
    state
        .subagents
        .configure("thread-1".into(), "antigravity", "antigravity");
    state.subagents.set_session(PARENT);
    state.turn = Some(active_turn(1, "audit"));
    let logs = dir.path().join(format!(
        "antigravity-acp/brain/{CHILD_A}/.system_generated/logs"
    ));
    std::fs::create_dir_all(&logs).unwrap();
    for update in [
        json!({"sessionUpdate": "tool_call", "toolCallId": "solo", "title": "Run invoke_subagent",
            "kind": "other", "status": "in_progress", "rawInput": {"Role": "solo", "Prompt": "audit"}}),
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "solo", "status": "completed",
            "rawOutput": {"conversationId": CHILD_A}}),
    ] {
        shared.on_notification(
            "session/update",
            json!({"sessionId": PARENT, "update": update}),
        );
    }
    assert!(shared.settle("turn-1", 1, Ok(json!({"stopReason": "end_turn"}))));
    assert!(
        shared.state.lock().unwrap().turn.is_some(),
        "the child still works"
    );
    let answer = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
        "content": "audit is clean", "tool_calls": []});
    std::fs::write(logs.join("transcript.jsonl"), format!("{answer}\n")).unwrap();
    let item = next_subagent_item(&mut rx).await;
    assert!(
        matches!(&item.body, TurnItemBody::Subagent { result: Some(result), .. } if result == "audit is clean"),
        "{item:?}"
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let EngineEvent::TurnFinished { outcome, .. } = rx.recv().await.unwrap() {
                assert_eq!(outcome, TurnOutcome::Done);
                break;
            }
        }
    })
    .await
    .expect("the child's answer releases the run");
}
