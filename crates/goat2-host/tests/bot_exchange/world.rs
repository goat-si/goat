//! A host on the fake engine with a main bot and two member bots, for the bot-to-bot conversation tests.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotExchangeLegState, BotMessagePurposeKnown, BotRole, ClientFrame, InputId, InputMode,
    LogEvent, NotifyKind, RunId, ThreadId,
};
use goat2_host::api::{Caller, McpHost, SurfaceResult, ThreadSendArgs, WsHost};
use goat2_host::bot::board_collab::{self, FLOWS_FILE, Flow, Ledger};
use goat2_host::bot::guards::GuardOptions;
use goat2_host::bot::registry;
use goat2_host::core::actor::{Msg, NewInput};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::engine::{EngineEvent, SteerStatus};
use goat2_host::forge::ForgeService;
use goat2_host::forge::host::ForgeHostConfig;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_mcp_dispatch::HostMcp as _;

use super::prs::Prs;

pub struct World {
    pub host: Host,
    pub fake: FakeEngine,
    pub prs: Arc<Prs>,
    pub dir: tempfile::TempDir,
    pub generation: u64,
}

fn options(path: std::path::PathBuf, generation: u64, prs: &Arc<Prs>) -> HostOptions {
    HostOptions {
        forge: Some(ForgeHostConfig {
            service: Some(ForgeService::new(prs.clone())),
            ..Default::default()
        }),
        bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
        idle_stop: Duration::from_secs(30),
        // Far beyond a test: no acknowledgment or fallback line lands on a loaded machine.
        bot_guards: GuardOptions {
            ack_after: Duration::from_secs(300),
            fixed_after: Duration::from_secs(600),
            check_every: Duration::from_millis(50),
            expiry_tick: Duration::from_millis(100),
            ..Default::default()
        },
        ..HostOptions::new(path, generation, "ui-token".into(), "/tmp".into())
            .with_scheduler_runner(Arc::new(goat2_host_scheduler::SchedulerDispatch))
    }
}

pub async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
}

impl World {
    pub async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        Self::open(dir, fake, Prs::new(), 1).await
    }

    pub async fn open(
        dir: tempfile::TempDir,
        fake: FakeEngine,
        prs: Arc<Prs>,
        generation: u64,
    ) -> Self {
        let path = dir.path().to_path_buf();
        let (store, report) = LaneAStore::open(&path).unwrap();
        let settled: Vec<ThreadId> = report
            .settled
            .iter()
            .map(|s| ThreadId::new(s.thread_id.clone()))
            .collect();
        let stall = StallRecorder::open(&path).unwrap();
        let host = Host::open(
            options(path, generation, &prs),
            Arc::new(store),
            Arc::new(fake.clone()),
            stall,
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&settled).await.unwrap();
        Self {
            host,
            fake,
            prs,
            dir,
            generation,
        }
    }

    /// The same data folder on a new host, as after an app restart.
    pub async fn restart(self) -> Self {
        self.restart_after(0).await
    }

    /// A restart after the host was off for `hours`.
    pub async fn restart_after(self, hours: i64) -> Self {
        let Self {
            host,
            fake,
            prs,
            dir,
            generation,
        } = self;
        host.shutdown().await;
        drop(host);
        let path = dir.path().join(FLOWS_FILE);
        if hours > 0 {
            let mut ledger = Ledger::load(&path).unwrap();
            for flow in &mut ledger.flows {
                flow.updated_at_ms -= hours * 60 * 60 * 1000;
            }
            ledger.save(&path).unwrap();
        }
        Self::open(dir, fake, prs, generation + 1).await
    }

    /// A folder of this test's own.
    pub fn folder(&self) -> &std::path::Path {
        self.dir.path()
    }

    /// The stored exchanges.
    pub fn flows(&self) -> Vec<Flow> {
        Ledger::load(&self.dir.path().join(FLOWS_FILE))
            .unwrap()
            .flows
    }

    /// The chats of the main bot and of two member bots.
    pub fn bots(&self) -> (ThreadId, ThreadId, ThreadId) {
        let main = (self.host.bots_snapshot().into_iter())
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        let member = |name: &str| {
            registry::create_bot(
                &self.host,
                name.into(),
                "help".into(),
                main.face.clone(),
                main.default_model_selection.clone(),
                BotRole::Member,
            )
            .unwrap()
            .session_thread_id
        };
        let (scout, critic) = (member("Scout"), member("Critic"));
        (main.session_thread_id, scout, critic)
    }

    /// A thread that is no bot's. A person starts it, and its first run has ended.
    pub async fn ordinary_thread(&self, title: &str) -> ThreadId {
        let start = serde_json::json!({
            "type": "start_thread", "reqId": title, "clientRequestId": title, "kind": "user", "title": title,
            "cwd": self.dir.path(), "modelSelection": {"instanceId": "codex", "model": "test-model"},
            "runtimeMode": "full-access", "text": "take notes"
        });
        let start: ClientFrame = serde_json::from_value(start).unwrap();
        let started = self.host.command(start).await.unwrap();
        let thread = started.thread_id.unwrap();
        self.finish(&thread, "Ready.").await;
        thread
    }

    /// The person writes `text` in `thread`.
    pub async fn person(&self, thread: &ThreadId, text: &str) {
        self.host
            .command(ClientFrame::SendInput {
                quoted_message: None,
                machine: None,
                context_records: None,
                req_id: format!("req {text}").replace(' ', "-"),
                client_request_id: format!("person {text}").replace(' ', "-"),
                thread_id: thread.clone(),
                text: text.into(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
            })
            .await
            .unwrap();
    }

    /// The run of `caller` calls the tool `path`.
    pub async fn tool(
        &self,
        caller: &Caller,
        path: &str,
        args: serde_json::Value,
    ) -> serde_json::Value {
        match self.host.mcp().dispatch_extra(caller, path, args).await {
            Some(SurfaceResult::Ok { value, .. }) => value,
            other => panic!("{path}: {other:?}"),
        }
    }

    /// The state of each request of the newest exchange shown in `thread`, the oldest first.
    pub fn leg_states(&self, thread: &ThreadId) -> Vec<BotExchangeLegState> {
        let list = board_collab::list(&self.host, thread);
        let Some(newest) = list.exchanges.first() else {
            return Vec::new();
        };
        let page = board_collab::read(&self.host, thread, &newest.exchange_id, None).unwrap();
        page.legs.into_iter().map(|leg| leg.state).collect()
    }

    /// Gives a wrong second delivery the time to happen.
    pub async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(700)).await; // discipline-allow: test-fixed-sleep the assertion is that nothing follows in this window; no fake child, nothing is read back
    }

    /// The host wakes `thread` with `text` and says nothing about where the wake comes from.
    pub async fn wake(&self, thread: &ThreadId, text: &str) {
        let wake = NewInput::system(text.into(), format!("wake {text}").replace(' ', "-"));
        goat2_host::core::commands::ask(&self.host, thread, |tx| Msg::Wake(wake, tx))
            .await
            .unwrap();
    }

    pub fn active_run(&self, thread: &ThreadId) -> Option<RunId> {
        self.host.runtime_of(thread).and_then(|rt| rt.active_run)
    }

    /// The tool caller of the run `thread` is in now.
    pub async fn caller(&self, thread: &ThreadId) -> Caller {
        eventually("a run", || {
            self.active_run(thread).is_some() && self.fake.active_turn(thread).is_some()
        })
        .await;
        let token = || {
            self.fake.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if &thread_id == thread => Some(mcp_token),
                _ => None,
            })
        };
        eventually("the engine session", || token().is_some()).await;
        let grant = self.host.mcp().grant(&token().unwrap()).unwrap();
        let start = Instant::now();
        loop {
            if let Ok(c) = self.host.mcp().caller(&grant).await
                && Some(&c.run_id) == self.active_run(thread).as_ref()
            {
                return c;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no caller");
            tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
        }
    }

    /// `from` sends `to` a message with the text `text`, as a bot does with `thread.send`.
    pub async fn send(&self, from: &Caller, to: &ThreadId, text: &str) -> SurfaceResult {
        self.send_with(from, to, text, false).await
    }

    pub async fn send_with(
        &self,
        from: &Caller,
        to: &ThreadId,
        text: &str,
        wait: bool,
    ) -> SurfaceResult {
        self.send_as(from, to, text, None, wait).await
    }

    /// [Self::send] for the next run of `to`.
    pub async fn queue(&self, from: &Caller, to: &ThreadId, text: &str) -> SurfaceResult {
        self.send_as(from, to, text, Some(InputMode::Followup), false)
            .await
    }

    /// [Self::send] that says what the message is for.
    pub async fn send_for(
        &self,
        from: &Caller,
        to: &ThreadId,
        purpose: BotMessagePurposeKnown,
        text: &str,
    ) -> SurfaceResult {
        let args = ThreadSendArgs {
            purpose: Some(purpose),
            ..Self::message(to, text, None, false)
        };
        self.host.mcp().thread_send(from, args).await
    }

    fn message(to: &ThreadId, text: &str, mode: Option<InputMode>, wait: bool) -> ThreadSendArgs {
        ThreadSendArgs {
            thread_id: to.clone(),
            host: None,
            text: text.into(),
            mode,
            client_request_id: Some(text.replace(' ', "-")),
            wait_for_reply: wait.then_some(true),
            wait_timeout_ms: wait.then_some(15_000),
            reply_to: None,
            attachments: None,
            purpose: None,
            subject: None,
        }
    }

    async fn send_as(
        &self,
        from: &Caller,
        to: &ThreadId,
        text: &str,
        mode: Option<InputMode>,
        wait: bool,
    ) -> SurfaceResult {
        let args = Self::message(to, text, mode, wait);
        self.host.mcp().thread_send(from, args).await
    }

    /// Waits until a run of `thread` has `text`, started with it or steered. The engine confirms a steer it read, as a
    /// real one does. The host holds one that is never confirmed for the person.
    pub async fn read(&self, thread: &ThreadId, text: &str) {
        let steer = || {
            self.fake.calls().into_iter().find_map(|c| match c {
                FakeCall::Steer {
                    thread_id,
                    turn_id,
                    input_ids,
                    texts,
                } if &thread_id == thread && texts.iter().any(|x| x.contains(text)) => {
                    Some((turn_id, input_ids))
                }
                _ => None,
            })
        };
        eventually(&format!("{thread} reads: {text}"), || {
            steer().is_some() || (self.fake.turn_texts(thread).iter()).any(|x| x.contains(text))
        })
        .await;
        if let Some((turn_id, input_ids)) = steer() {
            let read = EngineEvent::SteerUpdated {
                turn_id,
                input_ids: input_ids.into_iter().map(Into::into).collect(),
                status: SteerStatus::Completed,
            };
            self.fake.emit(thread, read);
            eventually(&format!("the host knows it was read: {text}"), || {
                (self.host.store().read_after(thread, 0).unwrap().iter()).any(|l| {
                    matches!(&l.event, LogEvent::InputSteerRead(r)
                        if self.inputs(thread, text).contains(&r.input_id))
                })
            })
            .await;
        }
    }

    /// The active turn of `thread` ends with `answer`.
    pub async fn finish(&self, thread: &ThreadId, answer: &str) {
        eventually("a turn to finish", || {
            self.fake.active_turn(thread).is_some()
        })
        .await;
        let run = self.active_run(thread);
        assert!(self.fake.finish_turn(thread, answer));
        eventually("the run ended", || self.active_run(thread) != run).await;
    }

    /// The accepted inputs of `thread` that contain `text`.
    pub fn inputs(&self, thread: &ThreadId, text: &str) -> Vec<InputId> {
        (self.host.store().read_after(thread, 0).unwrap().into_iter())
            .filter_map(|l| match l.event {
                LogEvent::InputAccepted(i) if i.text.contains(text) => Some(i.input_id),
                _ => None,
            })
            .collect()
    }

    /// The results a person reads in `thread`.
    pub fn person_reads(&self, thread: &ThreadId) -> Vec<String> {
        (self.host.store().read_after(thread, 0).unwrap().into_iter())
            .filter_map(|l| match l.event {
                LogEvent::UserNotified(n) if n.kind == NotifyKind::Result => Some(n.text),
                _ => None,
            })
            .collect()
    }
}

pub fn ok(result: &SurfaceResult) {
    assert!(matches!(result, SurfaceResult::Ok { .. }), "{result:?}");
}

/// The reason a send was refused with, or "sent" when it was not refused.
pub fn outcome(result: &SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason.clone(),
        SurfaceResult::Ok { .. } => "sent".to_owned(),
        other => format!("{other:?}"),
    }
}
