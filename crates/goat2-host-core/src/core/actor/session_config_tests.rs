//! An idle session is asked at once for settings changed between two turns, on the fake engine wrapped by a
//! recorder: what reaches it, what a refusal tells the person, and what is left for the next turn.
use std::sync::Mutex;
use std::time::Duration;

use goat2_contracts::{ClientFrame, NotifyKind};
use serde_json::json;

use super::*;
use crate::api::WsHost;
use crate::core::test_hosts::{MODEL, make_host_with};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::engine::{EngineInput, SendGate};

type Answer = Arc<dyn Fn() -> Result<(), EngineError> + Send + Sync>;

struct Recorder {
    inner: Arc<dyn EngineSession>,
    seen: Arc<Mutex<Vec<TurnSettings>>>,
    /// None: set_config never answers.
    answer: Option<Answer>,
}

#[async_trait::async_trait]
impl EngineSession for Recorder {
    async fn start_turn(&self, inputs: Vec<EngineInput>, s: &TurnSettings) -> TurnStartResult {
        self.inner.start_turn(inputs, s).await
    }
    fn send_gate_support(&self) -> bool {
        self.inner.send_gate_support()
    }
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        s: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.inner.start_turn_gated(inputs, s, gate).await
    }
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        self.inner.steer(turn_id, inputs).await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.inner.interrupt(turn_id).await
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        self.inner.answer_request(key, answer).await
    }
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        self.seen.lock().unwrap().push(settings.clone());
        match &self.answer {
            Some(answer) => answer(),
            None => std::future::pending().await,
        }
    }
    fn reports_turn_started(&self) -> bool {
        self.inner.reports_turn_started()
    }
    fn is_resumable(&self) -> bool {
        self.inner.is_resumable()
    }
    fn has_pending_background_work(&self) -> bool {
        self.inner.has_pending_background_work()
    }
    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

struct T {
    host: Host,
    fake: FakeEngine,
    id: ThreadId,
    seen: Arc<Mutex<Vec<TurnSettings>>>,
    _dir: tempfile::TempDir,
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let polled = tokio::time::timeout(Duration::from_secs(10), async {
        while !f() {
            // discipline-allow: test-fixed-sleep polls a condition; the 10 s timeout is only a hang guard
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert!(polled.is_ok(), "timed out waiting for: {what}");
}

/// Runs f on the thread's actor, after every message sent before.
async fn on_actor<R: Send + 'static>(
    t: &Host,
    id: &ThreadId,
    f: impl FnOnce(&mut Actor) -> R + Send + 'static,
) -> R {
    let (tx, rx) = oneshot::channel();
    t.actor(id)
        .unwrap()
        .send(Msg::InspectPreparation(Box::new(move |actor| {
            let _ = tx.send(f(actor));
        })))
        .unwrap();
    rx.await.unwrap()
}

/// A thread whose first turn is over (or still runs, with auto_finish off) on a recorded session.
async fn open(auto_finish: bool, answer: Option<Answer>) -> T {
    let (host, dir, fake) = make_host_with(
        |opts| {
            opts.idle_stop = Duration::from_secs(600);
            opts.idle_stop_unfocused = Duration::from_secs(600);
        },
        FakeScript {
            auto_finish,
            ..FakeScript::default()
        },
    )
    .await;
    let id = host
        .command(frame(json!({
            "type": "start_thread", "reqId": "start", "clientRequestId": "start", "kind": "user",
            "title": "t", "cwd": dir.path(), "text": "hello",
            "modelSelection": {"instanceId": "codex", "model": MODEL}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    if auto_finish {
        until("the first run", || count(&host, &id, is_run_end) == 1).await;
    } else {
        until("the turn", || fake.active_turn(&id).is_some()).await;
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    on_actor(&host, &id, move |actor| {
        let live = actor.session.as_mut().expect("a live session");
        live.session = Arc::new(Recorder {
            inner: live.session.clone(),
            seen: recorded,
            answer,
        });
    })
    .await;
    T {
        host,
        fake,
        id,
        seen,
        _dir: dir,
    }
}

fn frame(value: serde_json::Value) -> ClientFrame {
    serde_json::from_value(value).unwrap()
}

fn count(host: &Host, id: &ThreadId, f: impl Fn(&LogEvent) -> bool) -> usize {
    let lines = host.inner.store.read_after(id, 0).unwrap();
    lines.iter().filter(|line| f(&line.event)).count()
}

fn is_run_end(event: &LogEvent) -> bool {
    matches!(event, LogEvent::RunFinished(_))
}

fn notices(t: &T) -> Vec<String> {
    let lines = t.host.inner.store.read_after(&t.id, 0).unwrap();
    lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::UserNotified(n) if n.kind == NotifyKind::Notice => Some(n.text.clone()),
            _ => None,
        })
        .collect()
}

async fn change(t: &T, key: &str, mut fields: serde_json::Value) {
    fields["type"] = json!("change_thread");
    fields["reqId"] = json!(key);
    fields["clientRequestId"] = json!(key);
    fields["threadId"] = json!(t.id);
    t.host.command(frame(fields)).await.unwrap();
}

/// A change of the thread that is no engine setting.
fn rename(t: &T, title: &str) {
    let changed = goat2_contracts::ThreadChanged {
        title: Some(title.into()),
        ..Default::default()
    };
    t.host
        .append(&t.id, vec![LogEvent::ThreadChanged(Box::new(changed))])
        .unwrap();
    assert_eq!(t.host.inner.store.card(&t.id).unwrap().title, title);
}

fn effort(level: &str) -> serde_json::Value {
    json!({"modelSelection": {"instanceId": "codex", "model": MODEL,
        "options": [{"id": "reasoningEffort", "value": level}]}})
}

fn asked(t: &T) -> usize {
    t.seen.lock().unwrap().len()
}

/// The idle timer of now fires, and is handled.
async fn idle_check(t: &T) {
    let gen_ = on_actor(&t.host, &t.id, |actor| actor.idle_gen).await;
    t.host
        .actor(&t.id)
        .unwrap()
        .send(Msg::IdleCheck(gen_))
        .unwrap();
    on_actor(&t.host, &t.id, |_| ()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_between_turns_reaches_the_idle_session_at_once() {
    // A session that no later process can resume is never stopped for idleness and arms no timer.
    for resumable in [true, false] {
        let t = open(true, Some(Arc::new(|| Ok(())))).await;
        t.fake.set_resumable(&t.id, resumable);

        change(&t, "effort", effort("high")).await;
        until("the effort", || asked(&t) == 1).await;
        change(&t, "mode", json!({"runtimeMode": "approval-required"})).await;
        until("the mode", || asked(&t) == 2).await;
        change(
            &t,
            "model",
            json!({"modelSelection": {"instanceId": "codex", "model": "custom-model"}}),
        )
        .await;
        until("the model", || asked(&t) == 3).await;

        let seen = t.seen.lock().unwrap().clone();
        assert!(seen.iter().all(|s| s.run_id.is_none()), "no run: {seen:?}");
        assert_eq!(
            serde_json::to_value(&seen[0].model_selection).unwrap(),
            effort("high")["modelSelection"]
        );
        assert_eq!(
            seen[1].runtime_mode,
            goat2_contracts::RuntimeMode::ApprovalRequired
        );
        assert_eq!(seen[2].model_selection.model, "custom-model");
        assert_eq!(count(&t.host, &t.id, is_run_end), 1, "no turn was started");
        assert_eq!(notices(&t), Vec::<String>::new());
        t.host.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_setting_is_told_once_and_before_the_next_message() {
    let refused = || {
        Err(EngineError::Unavailable(
            "model custom-model is not offered".into(),
        ))
    };
    let t = open(true, Some(Arc::new(refused))).await;
    let model = |name: &str| json!({"modelSelection": {"instanceId": "codex", "model": name}});
    change(&t, "model", model("custom-model")).await;
    until("the notice", || notices(&t).len() == 1).await;
    let told = notices(&t);
    assert!(
        told[0].contains("custom-model") && told[0].contains("is not offered"),
        "{told:?}"
    );
    // A later look at the same settings neither asks nor tells again; another change does.
    idle_check(&t).await;
    idle_check(&t).await;
    assert_eq!((asked(&t), notices(&t).len()), (1, 1));
    change(&t, "other", model("custom-other")).await;
    until("the second notice", || notices(&t).len() == 2).await;
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_an_engine_takes_only_with_a_turn_wait_for_it() {
    // The driver needs a new process for this change (Claude's effort): the next turn sees to it.
    let needs_restart = || Err(EngineError::Unsupported("needs a new process".into()));
    let t = open(true, Some(Arc::new(needs_restart))).await;
    change(&t, "effort", effort("high")).await;
    until("asked", || asked(&t) == 1).await;
    on_actor(&t.host, &t.id, |_| ()).await;
    assert_eq!(notices(&t), Vec::<String>::new());

    // Without the capability the session is not asked at all.
    let mut caps = crate::engine::codex::codex_capabilities();
    caps.sessions.supports_runtime_mode_switch_in_session = false;
    t.fake.set_capabilities(caps);
    change(&t, "mode", json!({"runtimeMode": "approval-required"})).await;
    idle_check(&t).await;
    assert_eq!(asked(&t), 1);
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_turn_and_other_changes_leave_the_session_alone() {
    let t = open(false, Some(Arc::new(|| Ok(())))).await;
    change(&t, "effort", effort("high")).await;
    on_actor(&t.host, &t.id, |_| ()).await;
    assert_eq!(asked(&t), 0, "the running turn keeps its settings");
    t.fake.finish_turn(&t.id, "done");
    until("the run", || count(&t.host, &t.id, is_run_end) == 1).await;
    // Changed while the turn ran: the first look at the idle session finds it, however much was
    // written since.
    for n in 0..150 {
        rename(&t, &format!("t{n}"));
    }
    idle_check(&t).await;
    assert_eq!(asked(&t), 1);

    let t = open(true, Some(Arc::new(|| Ok(())))).await;
    rename(&t, "renamed");
    idle_check(&t).await;
    assert_eq!(asked(&t), 0, "a title is no engine setting");
    t.host.shutdown().await;
}

/// An engine that is never stopped for idleness has no timer, so only its session bounds the wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_wait_for_a_change_ends_with_the_session() {
    let t = open(true, Some(Arc::new(|| Ok(())))).await;
    t.fake.set_resumable(&t.id, false);
    change(&t, "effort", effort("high")).await;
    until("the effort", || asked(&t) == 1).await;
    on_actor(&t.host, &t.id, |_| ()).await;
    let waiting = t.host.inner.cards_tx.receiver_count();
    let (reply, stopped) = oneshot::channel();
    let stop = Msg::StopIdleForWorkspace(None, reply);
    t.host.actor(&t.id).unwrap().send(stop).unwrap();
    stopped.await.unwrap().unwrap();
    rename(&t, "renamed");
    until("the wait is over", || {
        t.host.inner.cards_tx.receiver_count() == waiting - 1
    })
    .await;
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_never_answers_is_retired_and_the_thread_goes_on() {
    let t = open(true, None).await;
    change(&t, "effort", effort("high")).await;
    until("asked", || asked(&t) == 1).await;
    on_actor(&t.host, &t.id, |actor| {
        assert!(actor.session.is_none(), "retired");
    })
    .await;
    t.host
        .command(frame(json!({
            "type": "send_input", "reqId": "next", "clientRequestId": "next",
            "threadId": t.id, "text": "go on", "mode": "followup"
        })))
        .await
        .unwrap();
    until("the next run", || count(&t.host, &t.id, is_run_end) == 2).await;
    assert_eq!(
        asked(&t),
        1,
        "the new session took its settings with the turn"
    );
    t.host.shutdown().await;
}
