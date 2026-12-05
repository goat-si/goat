//! P0-01.8 (GOAT 1 #3973): every Claude write that carries GOAT memory goes out under the host's
//! send gate. The session's instructions (with frozen `<goat_memory>`) reach the CLI in the
//! stdin `initialize` control request, at the first start and at every reopen; a turn's input
//! (with recalled memory) in its user frame. The fake logs its argv and every stdin frame, so these
//! tests assert what the child really received.

mod support;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::RuntimeMode;
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineInput, Instructions,
    SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SendPermit, SendRefused, SessionSpec, TurnOutcome,
    TurnStartResult,
};
use serde_json::Value;
use support::*;
use tokio::sync::{RwLock, Semaphore};

const MODEL: &str = "claude-sonnet-5-5";
const MEMORY: &str = "<goat_memory>Prefers Rust</goat_memory>";

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        kind: goat2_engine_api::EngineInputKind::Prompt,
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        input_id: goat2_contracts::InputId::from("input-1"),
        text: text.to_string(),
        attachments: Vec::new(),
    }]
}

/// A session whose instructions carry frozen memory (the host gates such a start).
fn memory_spec(run: &Run) -> SessionSpec {
    let mut spec = run.spec(MODEL, RuntimeMode::ApprovalRequired, None);
    spec.instructions = Some(Instructions {
        append_system_prompt: Some(format!("GOAT bot brief\n\n{MEMORY}")),
        first_message_preamble: None,
    });
    spec
}

/// What one acquisition does before the fence decides.
enum Step {
    Allow,
    Refuse,
    /// Wait for a permit of this semaphore first (the test releases it).
    Hold(Arc<Semaphore>),
}

/// The host's gate in miniature: a shared hold of `fence` per permit (the memory pause takes
/// it exclusively), and `*fence` is whether memory may still be sent. Every step is logged.
struct TestGate {
    fence: Arc<RwLock<bool>>,
    script: Mutex<VecDeque<Step>>,
    acquisitions: AtomicUsize,
    held: Arc<AtomicUsize>,
    events: Arc<Mutex<Vec<String>>>,
    /// Called at each acquisition; its answers are kept in `probes`.
    probe: Option<Box<dyn Fn() -> String + Send + Sync>>,
    probes: Mutex<Vec<String>>,
}

impl TestGate {
    fn new(allowed: bool) -> Self {
        Self {
            fence: Arc::new(RwLock::new(allowed)),
            script: Mutex::new(VecDeque::new()),
            acquisitions: AtomicUsize::new(0),
            held: Arc::new(AtomicUsize::new(0)),
            events: Arc::default(),
            probe: None,
            probes: Mutex::new(Vec::new()),
        }
    }

    fn scripted(steps: Vec<Step>) -> Self {
        let gate = Self::new(true);
        *gate.script.lock().unwrap() = steps.into();
        gate
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    fn log(&self, event: String) {
        self.events.lock().unwrap().push(event);
    }
}

struct Held {
    _guard: tokio::sync::OwnedRwLockReadGuard<bool>,
    n: usize,
    held: Arc<AtomicUsize>,
    events: Arc<Mutex<Vec<String>>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.held.fetch_sub(1, Ordering::SeqCst);
        self.events
            .lock()
            .unwrap()
            .push(format!("release {}", self.n));
    }
}

#[async_trait]
impl SendGate for TestGate {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        let n = self.acquisitions.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(probe) = &self.probe {
            self.probes.lock().unwrap().push(probe());
        }
        self.log(format!("acquire {n}"));
        let step = self.script.lock().unwrap().pop_front();
        if let Some(Step::Hold(semaphore)) = &step {
            semaphore.acquire().await.unwrap().forget();
        }
        let guard = Arc::clone(&self.fence).read_owned().await;
        let allowed = match step {
            Some(Step::Allow) => true,
            Some(Step::Refuse) => false,
            _ => *guard,
        };
        if !allowed {
            self.log(format!("refused {n}"));
            return Err(SendRefused);
        }
        self.held.fetch_add(1, Ordering::SeqCst);
        self.log(format!("permit {n}"));
        Ok(SendPermit::new(Held {
            _guard: guard,
            n,
            held: Arc::clone(&self.held),
            events: Arc::clone(&self.events),
        }))
    }
}

fn gate(gate: &Arc<TestGate>) -> Option<Arc<dyn SendGate>> {
    Some(Arc::clone(gate) as Arc<dyn SendGate>)
}

/// A milestone wait (bounded, 30 s): never a fixed sleep.
async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn initialize_frames(run: &Run) -> Vec<Value> {
    run.stdin_frames()
        .into_iter()
        .filter(|f| f["request"]["subtype"] == "initialize")
        .collect()
}

fn user_texts(run: &Run) -> Vec<String> {
    run.stdin_frames()
        .into_iter()
        .filter(|f| f["type"] == "user")
        .map(|f| {
            f["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

fn count_starts(log: &std::path::Path) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|l| l["kind"] == "start")
        .count()
}

fn refused_start(result: Result<goat2_engine_api::EngineHandle, EngineError>) {
    match result {
        Err(EngineError::NotAllowed(reason)) => assert_eq!(reason, SEND_REFUSED_MEMORY_WITHDRAWN),
        Err(other) => panic!("expected NotAllowed(SEND_REFUSED), got {other:?}"),
        Ok(_) => panic!("a start the gate refused started a session"),
    }
}

fn declined_refused(result: &TurnStartResult) {
    match result {
        TurnStartResult::Declined { reason } => {
            assert_eq!(reason, SEND_REFUSED_MEMORY_WITHDRAWN)
        }
        other => panic!("expected Declined(SEND_REFUSED), got {other:?}"),
    }
}

/// (a) Memory was turned off before the start: no CLI is spawned, the start is NotAllowed.
#[tokio::test]
async fn a_refused_start_spawns_nothing_and_is_not_allowed() {
    let run = Run::new("wire/gate_open_only.ndjson");
    let refusing = Arc::new(TestGate::new(false));
    let factory = run.factory();
    assert!(factory.send_gate_support());
    refused_start(
        factory
            .start_gated(memory_spec(&run), gate(&refusing))
            .await,
    );
    assert_eq!(refusing.events(), vec!["acquire 1", "refused 1"]);
    assert!(
        run.log_lines().is_empty(),
        "a refused start spawned the CLI: {:?}",
        run.log_lines()
    );
}

/// (a) Memory was turned off after the CLI was spawned and before its instructions were written:
/// the `initialize` that carries them is never written, the CLI is ended, the start is
/// NotAllowed.
#[tokio::test]
async fn a_start_refused_at_its_initialize_writes_no_memory() {
    let run = Run::new("wire/gate_open_only.ndjson");
    let refusing = Arc::new(TestGate::scripted(vec![Step::Allow, Step::Refuse]));
    refused_start(
        run.factory()
            .start_gated(memory_spec(&run), gate(&refusing))
            .await,
    );
    assert_eq!(
        refusing.events(),
        vec![
            "acquire 1",
            "permit 1",
            "release 1",
            "acquire 2",
            "refused 2"
        ]
    );
    run.assert_replayed(1);
    assert!(
        initialize_frames(&run).is_empty(),
        "{:?}",
        run.stdin_frames()
    );
    let everything: String = run.log_lines().iter().map(Value::to_string).collect();
    assert!(!everything.contains("Prefers Rust"), "{everything}");
}

/// (b) An allowed start: the permit is taken before the CLI is spawned and dropped right after the
/// spawn; the instructions go out in `initialize` under a second permit held across that write
/// only. Memory never travels in argv.
#[tokio::test]
async fn an_allowed_start_holds_its_permits_across_the_spawn_and_the_initialize_write_only() {
    let run = Run::new("wire/gate_one_turn.ndjson");
    let log = run.log.clone();
    let session_gate = Arc::new(TestGate {
        probe: Some(Box::new(move || format!("starts={}", count_starts(&log)))),
        ..TestGate::new(true)
    });
    let events = Arc::clone(&session_gate.events);
    let held = Arc::clone(&session_gate.held);
    let mut factory = run.factory();
    factory.options.write_hook = Some(Arc::new(move |line: &str| {
        if line.contains("\"initialize\"") {
            events.lock().unwrap().push(format!(
                "initialize written held={}",
                held.load(Ordering::SeqCst)
            ));
        }
    }));
    let mut handle = factory
        .start_gated(memory_spec(&run), gate(&session_gate))
        .await
        .expect("start");
    assert!(handle.session.send_gate_support());
    assert_eq!(
        session_gate.events(),
        vec![
            "acquire 1",
            "permit 1",
            "release 1",
            "acquire 2",
            "permit 2",
            "initialize written held=1",
            "release 2",
        ]
    );
    assert_eq!(
        session_gate
            .probes
            .lock()
            .unwrap()
            .first()
            .map(String::as_str),
        Some("starts=0"),
        "the CLI was spawned before the permit"
    );
    let initialize = initialize_frames(&run);
    assert_eq!(initialize.len(), 1);
    assert!(
        initialize[0]["request"]["appendSystemPrompt"]
            .as_str()
            .is_some_and(|text| text.contains(MEMORY)),
        "{initialize:?}"
    );
    let argv = run.starts()[0]["args"].to_string();
    assert!(!argv.contains("Prefers Rust"), "memory in argv: {argv}");

    let turn_gate = Arc::new(TestGate::new(true));
    let started = handle
        .session
        .start_turn_gated(
            input("one"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
            gate(&turn_gate),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let events = until_finished(&mut handle).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert_eq!(
        turn_gate.events(),
        vec!["acquire 1", "permit 1", "release 1"]
    );
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// (c) Memory was turned off while the session lived: the reopen a runtime-mode change needs
/// would send the withdrawn instructions again, so it is refused before the old CLI is touched; no
/// new CLI starts and the turn is Declined(SEND_REFUSED), so the host restarts without memory.
#[tokio::test]
async fn a_refused_reopen_starts_no_process_and_declines_the_turn() {
    let run = Run::new("wire/gate_one_turn.ndjson");
    let session_gate = Arc::new(TestGate::new(true));
    let mut handle = run
        .factory()
        .start_gated(memory_spec(&run), gate(&session_gate))
        .await
        .expect("start");
    // The turn's own gate allows: the refusal comes from the session's gate.
    let turn_gate = Arc::new(TestGate::new(true));
    let first = handle
        .session
        .start_turn_gated(
            input("one"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
            gate(&turn_gate),
        )
        .await;
    assert!(
        matches!(first, TurnStartResult::Accepted { .. }),
        "{first:?}"
    );
    until_finished(&mut handle).await;
    *session_gate.fence.write().await = false;
    let reopen = handle
        .session
        .start_turn_gated(
            input("two"),
            &settings(MODEL, RuntimeMode::AutoAcceptEdits),
            gate(&turn_gate),
        )
        .await;
    declined_refused(&reopen);
    assert_eq!(run.starts().len(), 1, "a refused reopen started a new CLI");
    assert_eq!(initialize_frames(&run).len(), 1);
    assert_eq!(user_texts(&run), vec!["one"]);
    while let Ok(event) = handle.events.try_recv() {
        assert!(
            !matches!(event, EngineEvent::Exited { .. }),
            "a refused reopen ended the old CLI: {event:?}"
        );
    }
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// (c) Memory was turned off after the reopen's checks and before the new CLI's `initialize`: the
/// instructions are not written again, the turn is Declined(SEND_REFUSED) and the session ends.
#[tokio::test]
async fn a_reopen_refused_at_its_initialize_writes_no_memory() {
    let run = Run::new("wire/gate_reopen.ndjson");
    // Start: spawn and initialize; reopen: the check before the old CLI is stopped, the spawn,
    // and the initialize (refused).
    let session_gate = Arc::new(TestGate::scripted(vec![
        Step::Allow,
        Step::Allow,
        Step::Allow,
        Step::Allow,
        Step::Refuse,
    ]));
    let mut handle = run
        .factory()
        .start_gated(memory_spec(&run), gate(&session_gate))
        .await
        .expect("start");
    let turn_gate = Arc::new(TestGate::new(true));
    let first = handle
        .session
        .start_turn_gated(
            input("one"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
            gate(&turn_gate),
        )
        .await;
    assert!(
        matches!(first, TurnStartResult::Accepted { .. }),
        "{first:?}"
    );
    until_finished(&mut handle).await;
    let reopen = handle
        .session
        .start_turn_gated(
            input("two"),
            &settings(MODEL, RuntimeMode::AutoAcceptEdits),
            gate(&turn_gate),
        )
        .await;
    declined_refused(&reopen);
    until(&mut handle, |e| matches!(e, EngineEvent::Exited { .. })).await;
    handle.session.shutdown().await;
    run.assert_replayed(2);
    assert_eq!(run.starts().len(), 2);
    assert_eq!(initialize_frames(&run).len(), 1, "{:?}", run.stdin_frames());
    assert_eq!(user_texts(&run), vec!["one"]);
}

/// (d) A turn whose memory was withdrawn before its frame was written: nothing is written, the turn
/// is Declined(SEND_REFUSED) with no retry, and the next turn runs on the same session.
#[tokio::test]
async fn a_refused_turn_frame_is_not_written_and_a_later_turn_runs() {
    let run = Run::new("wire/gate_one_turn.ndjson");
    let mut handle = run
        .factory()
        .start_gated(memory_spec(&run), gate(&Arc::new(TestGate::new(true))))
        .await
        .expect("start");
    let refusing = Arc::new(TestGate::new(false));
    let refused = handle
        .session
        .start_turn_gated(
            input("<recalled_memories>Prefers Rust</recalled_memories>"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
            gate(&refusing),
        )
        .await;
    declined_refused(&refused);
    assert_eq!(refusing.events(), vec!["acquire 1", "refused 1"]);
    let allowing = Arc::new(TestGate::new(true));
    let started = handle
        .session
        .start_turn_gated(
            input("one"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
            gate(&allowing),
        )
        .await;
    let TurnStartResult::Accepted { turn_id } = started else {
        panic!("the turn after a refusal was not accepted: {started:?}");
    };
    let events = until_finished(&mut handle).await;
    // The refused turn left nothing behind: every event is the accepted turn's, none an exit.
    assert!(
        events.iter().all(|event| match event {
            EngineEvent::ItemCompleted { turn_id: t, .. }
            | EngineEvent::TurnFinished { turn_id: t, .. } => *t == turn_id,
            EngineEvent::Exited { .. } => false,
            _ => true,
        }),
        "{events:?}"
    );
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    handle.session.shutdown().await;
    run.assert_replayed(1);
    assert_eq!(user_texts(&run), vec!["one"]);
}

/// (e) While a gated frame (the initialize) waits for its permit, an ungated frame (the driver's
/// own answer to a control request) is written.
#[tokio::test]
async fn an_ungated_frame_is_written_while_a_gated_frame_waits_for_its_permit() {
    let run = Run::new("wire/gate_ungated_passes.ndjson");
    let hold = Arc::new(Semaphore::new(0));
    let session_gate = Arc::new(TestGate::scripted(vec![
        Step::Allow,
        Step::Hold(Arc::clone(&hold)),
    ]));
    let factory = run.factory();
    let spec = memory_spec(&run);
    let starting = Arc::clone(&session_gate);
    let start = tokio::spawn(async move { factory.start_gated(spec, gate(&starting)).await });
    wait_for("the initialize to wait for its permit", || {
        session_gate.events().contains(&"acquire 2".to_string())
    })
    .await;
    std::fs::write(run.dir.join("release"), "").unwrap();
    wait_for("the CLI to read the driver's answer", || {
        run.stdin_frames()
            .iter()
            .any(|f| f["response"]["request_id"] == "mcp_probe_1")
    })
    .await;
    assert!(
        initialize_frames(&run).is_empty(),
        "{:?}",
        run.stdin_frames()
    );
    assert!(!session_gate.events().contains(&"permit 2".to_string()));
    hold.add_permits(1);
    let handle = tokio::time::timeout(Duration::from_secs(30), start)
        .await
        .expect("the start ends once the permit is given")
        .unwrap()
        .expect("start");
    assert_eq!(initialize_frames(&run).len(), 1);
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// (f) A memory pause that begins while a gated write is blocked (the CLI is not reading a 4 MiB
/// frame) waits for that write and its flush, then gets through (bounded: no deadlock).
#[tokio::test]
async fn a_memory_pause_waits_for_a_slow_gated_write() {
    let run = Run::new("wire/gate_slow_write.ndjson");
    let turn_gate = Arc::new(TestGate::new(true));
    let events = Arc::clone(&turn_gate.events);
    let mut factory = run.factory();
    let written = Arc::clone(&events);
    factory.options.write_hook = Some(Arc::new(move |line: &str| {
        if line.len() > 1 << 20 {
            written.lock().unwrap().push("written".into());
        }
    }));
    let mut handle = factory
        .start(run.spec(MODEL, RuntimeMode::ApprovalRequired, None))
        .await
        .expect("start");
    wait_for("the CLI to hold", || {
        run.log_lines().iter().any(|l| l["kind"] == "hold")
    })
    .await;
    let big = "x".repeat(4 << 20);
    let turn_settings = settings(MODEL, RuntimeMode::ApprovalRequired);
    let turn = handle
        .session
        .start_turn_gated(input(&big), &turn_settings, gate(&turn_gate));
    let fence = Arc::clone(&turn_gate.fence);
    let held = Arc::clone(&turn_gate.held);
    let pause = async {
        wait_for("the gated write to hold its permit", || {
            held.load(Ordering::SeqCst) == 1
        })
        .await;
        assert!(
            fence.try_write().is_err(),
            "the memory pause must queue behind the permit the gated write holds"
        );
        events.lock().unwrap().push("pause requested".into());
        let pausing = async {
            let guard = tokio::time::timeout(Duration::from_secs(30), fence.write())
                .await
                .expect("the memory pause got through");
            events.lock().unwrap().push(format!(
                "pause acquired held={}",
                held.load(Ordering::SeqCst)
            ));
            drop(guard);
        };
        let release = async {
            std::fs::write(run.dir.join("release"), "").unwrap();
        };
        tokio::join!(pausing, release);
    };
    let (started, ()) = tokio::join!(turn, pause);
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    assert_eq!(
        turn_gate.events(),
        vec![
            "acquire 1",
            "permit 1",
            "pause requested",
            "written",
            "release 1",
            "pause acquired held=0",
        ]
    );
    let finished = until_finished(&mut handle).await;
    assert!(matches!(
        finished.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    handle.session.shutdown().await;
    run.assert_replayed(1);
}

/// A stop while a gated turn frame waits for its permit: the frame is never written, the turn is
/// Declined (nothing reached Claude), and the CLI reads EOF at once (the stop does not wait for the
/// permit).
#[tokio::test]
async fn a_stop_while_a_gated_frame_waits_writes_nothing_and_ends_the_cli() {
    let run = Run::new("wire/gate_open_only.ndjson");
    let handle = run
        .factory()
        .start(run.spec(MODEL, RuntimeMode::ApprovalRequired, None))
        .await
        .expect("start");
    let hold = Arc::new(Semaphore::new(0));
    let turn_gate = Arc::new(TestGate::scripted(vec![Step::Hold(Arc::clone(&hold))]));
    let turn_settings = settings(MODEL, RuntimeMode::ApprovalRequired);
    let turn = handle
        .session
        .start_turn_gated(input("one"), &turn_settings, gate(&turn_gate));
    let stop = async {
        wait_for("the turn frame to wait for its permit", || {
            turn_gate.events().contains(&"acquire 1".to_string())
        })
        .await;
        handle.session.shutdown().await;
    };
    let (started, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("the stop and the turn end while the permit is still withheld");
    assert!(
        matches!(started, TurnStartResult::Declined { .. }),
        "{started:?}"
    );
    run.assert_replayed(1);
    assert!(user_texts(&run).is_empty(), "{:?}", run.stdin_frames());
    assert_eq!(turn_gate.events(), vec!["acquire 1"]);
}

/// Claude review R1 P2: a turn start that would take a pending wake (Claude began it before this
/// message) and whose gate refuses declines before it touches the wake: the host sees no
/// ContinuationWithdrawn and no TurnStarted for a turn that never started, and the wake is still
/// offered and runs as a continuation afterwards.
#[tokio::test]
async fn a_refused_turn_with_a_pending_wake_keeps_the_wake_and_announces_nothing() {
    let run = Run::new("wire/wake_blocks_reopen.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::ApprovalRequired, None).await;
    let first = handle
        .session
        .start_turn(
            input("Start the work."),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(first, TurnStartResult::Accepted { .. }),
        "{first:?}"
    );
    until_finished(&mut handle).await;
    let offered = until(&mut handle, |e| {
        matches!(e, EngineEvent::ContinuationRequested { .. })
    })
    .await;
    let Some(EngineEvent::ContinuationRequested { key, .. }) = offered.last().cloned() else {
        unreachable!()
    };
    let refusing = Arc::new(TestGate::new(false));
    let mut with_run = settings(MODEL, RuntimeMode::ApprovalRequired);
    with_run.run_id = Some(goat2_contracts::RunId::from("run-refused"));
    let refused = handle
        .session
        .start_turn_gated(
            input("<recalled_memories>Prefers Rust</recalled_memories>"),
            &with_run,
            gate(&refusing),
        )
        .await;
    declined_refused(&refused);
    let mut leaked = Vec::new();
    while let Ok(event) = handle.events.try_recv() {
        leaked.push(event);
    }
    assert!(
        !leaked.iter().any(|e| matches!(
            e,
            EngineEvent::ContinuationWithdrawn { .. } | EngineEvent::TurnStarted { .. }
        )),
        "a declined turn was announced or took the wake: {leaked:?}"
    );
    assert!(user_texts(&run).iter().all(|t| t == "Start the work."));
    let continued = handle
        .session
        .start_continuation(
            &key,
            input("continuation"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(continued, TurnStartResult::Accepted { .. }),
        "the wake is no longer offered after the refusal: {continued:?}"
    );
    until_finished(&mut handle).await;
    let next = handle
        .session
        .start_turn(
            input("Next."),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(matches!(next, TurnStartResult::Accepted { .. }), "{next:?}");
    until_finished(&mut handle).await;
    handle.session.shutdown().await;
    run.assert_replayed(1);
}
