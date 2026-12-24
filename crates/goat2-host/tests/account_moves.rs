//! Threads follow their provider's default account, and a thread stopped at a limit goes on with another one
//! (goat-si/goat#7245, docs/design/devlog/2026-12-24-running-session-account-switch.md).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::account_move::{REASON, is_continue_input};
use goat2_contracts::{
    ClientFrame, InputMode, LogEvent, ModelSelection, ProviderAccountEdit, ProviderAccounts,
    RequestKind, RequestOutcome, RunOutcome, RunningSessionSwitchPolicy, ThreadId, ThreadKind,
};
use goat2_engine_api::{AccountErrorCode, AccountSignal, EngineEvent, TurnOutcome};
use goat2_host::api::{McpHost, SurfaceResult, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::json;

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll (10 s cap) of host state; no fake child or deadline under test
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Long enough for a move that must not happen: the others in this file take a few milliseconds.
async fn settle() {
    // discipline-allow: test-fixed-sleep proves that nothing happens; a slow host only makes the test weaker
    tokio::time::sleep(Duration::from_millis(400)).await;
}

struct T {
    host: Host,
    fake: FakeEngine,
    dir: tempfile::TempDir,
}

/// An account as its check reports it.
fn account(id: &str, kind: &str) -> goat2_contracts::ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": true, "version": "1.0.0", "status": "ready",
        "auth": {"status": "authenticated", "type": kind, "email": format!("{id}@example.com")},
        "models": [], "checkedAt": "2026-12-24T00:00:00Z",
    }))
    .unwrap()
}

fn open(dir: &std::path::Path, generation: u64, fake: &FakeEngine) -> (Host, Vec<ThreadId>) {
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.into(), generation, "ui-token".into(), "/tmp".into())
    };
    let (store, report) = LaneAStore::open(dir).unwrap();
    let stall = StallRecorder::open(dir).unwrap();
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    let settled = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    (host, settled)
}

async fn start(host: &Host, settled: &[ThreadId]) {
    host.start(settled).await.unwrap();
    goat2_host_control_runtime::control::account_moves::start(host);
    let _list = host.watch_providers();
}

/// A host with these accounts of codex, all signed in: the built-in one and the others by id and kind.
async fn setup_with(others: &[(&str, &str)]) -> T {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    fake.set_probe_for("codex", Ok(account("codex", "chatgpt")));
    for (id, kind) in others {
        fake.set_probe_for(id, Ok(account(id, kind)));
    }
    let (host, settled) = open(dir.path(), 1, &fake);
    start(&host, &settled).await;
    for (id, _) in others {
        host.command(ClientFrame::SetProviderInstance {
            req_id: "r".into(),
            client_request_id: format!("add-{id}"),
            instance_id: (*id).into(),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: None,
            config: Default::default(),
            environment: Vec::new(),
            machine: None,
        })
        .await
        .unwrap();
    }
    let t = T { host, fake, dir };
    t.checked(others.len() + 1).await;
    t
}

async fn setup() -> T {
    setup_with(&[("codex-2", "chatgpt")]).await
}

impl T {
    async fn checked(&self, accounts: usize) {
        eventually("the accounts are listed as signed in", || {
            self.host.current_providers().is_some_and(|list| {
                list.iter()
                    .filter(|e| e.driver == "codex" && e.probe.auth.email.is_some())
                    .count()
                    == accounts
            })
        })
        .await;
    }

    async fn settings(&self, key: &str, value: serde_json::Value) {
        let mut frame = json!({"type": "update_settings", "reqId": "r", "clientRequestId": format!("{key}-{value}")});
        frame[key] = value;
        self.host
            .command(serde_json::from_value(frame).unwrap())
            .await
            .unwrap();
    }

    async fn policy(&self, policy: RunningSessionSwitchPolicy) {
        self.settings("runningSessionSwitchPolicy", json!(policy))
            .await;
    }

    async fn edit(&self, key: &str, edit: ProviderAccountEdit) -> ProviderAccounts {
        *self
            .host
            .command(ClientFrame::PatchProviderAccounts {
                req_id: "r".into(),
                client_request_id: key.into(),
                driver: "codex".into(),
                edit,
                machine: None,
            })
            .await
            .unwrap()
            .provider_accounts
            .unwrap()
    }

    async fn set_default(&self, id: &str) -> ProviderAccounts {
        let edit = ProviderAccountEdit::SetDefault {
            instance_id: id.into(),
        };
        self.edit(&format!("default-{id}"), edit).await
    }

    async fn thread(&self, key: &str, account: &str) -> ThreadId {
        let id = self
            .host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                project_id: None,
                req_id: "r".into(),
                client_request_id: format!("start-{key}"),
                kind: ThreadKind::User,
                title: Some(key.into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: account.into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: Some(format!("work on {key}")),
                mode: None,
                workspace_strategy: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        self.runs(&id, "the turn runs").await;
        id
    }

    /// A child that the agent of the running parent starts on this account.
    async fn child(&self, parent: &ThreadId, account: &str) -> ThreadId {
        let token = self
            .fake
            .calls()
            .into_iter()
            .rev()
            .find_map(|call| match call {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if &thread_id == parent => Some(mcp_token),
                _ => None,
            });
        let grant = self.host.mcp().grant(&token.unwrap()).unwrap();
        eventually("the parent's run is active", || {
            let fold = self.host.store().fold(parent).unwrap();
            fold.active_run_id.is_some()
        })
        .await;
        let caller = self.host.mcp().caller(&grant).await.unwrap();
        let input = json!({
            "task": "work of the child",
            "target": {"providerInstanceId": account, "model": "gpt-6.1-terra"},
        });
        let started = (self.host.mcp())
            .thread_start(&caller, serde_json::from_value(input).unwrap())
            .await;
        let SurfaceResult::Ok { value, .. } = started else {
            panic!("the child did not start: {started:?}")
        };
        let id = ThreadId::new(value["started"]["childThreadId"].as_str().unwrap());
        self.runs(&id, "the child runs").await;
        assert_eq!(self.account(&id), account);
        let card = self.host.store().card(&id).unwrap();
        assert_eq!(card.parent.unwrap().thread_id, *parent);
        id
    }

    async fn runs(&self, id: &ThreadId, what: &str) {
        eventually(what, || self.fake.active_turn(id).is_some()).await;
    }

    async fn runs_on(&self, id: &ThreadId, account: &str) {
        eventually("the thread goes on with the other account", || {
            self.account(id) == account && self.fake.active_turn(id).is_some()
        })
        .await;
    }

    /// The running turn ends because its account reached its limit.
    async fn hit_limit(&self, id: &ThreadId, reset_at: Option<String>) {
        let turn = self.fake.active_turn(id).unwrap();
        let events = [
            EngineEvent::AccountSignal {
                signal: AccountSignal::of(AccountErrorCode::UsageLimit),
            },
            EngineEvent::UsageLimited {
                turn_id: Some(turn.clone()),
                message: "limit".into(),
                reset_at,
            },
            EngineEvent::TurnFinished {
                turn_id: turn,
                outcome: TurnOutcome::Failed {
                    reason: "limit".into(),
                },
            },
        ];
        for event in events {
            assert!(self.fake.emit(id, event));
        }
    }

    async fn stopped(&self, id: &ThreadId) {
        eventually("the thread is stopped at its limit", || self.limited(id)).await;
    }

    fn limited(&self, id: &ThreadId) -> bool {
        let fold = self.host.store().fold(id).unwrap();
        fold.active_run_id.is_none()
            && fold
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::UsageLimit)
    }

    fn account(&self, id: &ThreadId) -> String {
        let card = self.host.store().card(id).unwrap();
        card.engine.provider_instance_id.to_string()
    }

    fn log(&self, id: &ThreadId) -> Vec<LogEvent> {
        let lines = self.host.store().read_after(id, 0).unwrap();
        lines.into_iter().map(|l| l.event).collect()
    }

    fn switches(&self, id: &ThreadId) -> Vec<String> {
        self.log(id)
            .into_iter()
            .filter_map(|e| match e {
                LogEvent::ProviderSwitched(s) => Some(s.provider_instance_id.to_string()),
                _ => None,
            })
            .collect()
    }

    /// What the engine was asked in the last turn of the thread.
    fn last_prompt(&self, id: &ThreadId) -> String {
        self.fake
            .calls()
            .iter()
            .rev()
            .find_map(|call| match call {
                FakeCall::Turn {
                    thread_id, texts, ..
                } if thread_id == id => Some(texts.join("\n")),
                _ => None,
            })
            .unwrap()
    }

    fn reported(&self, parent: &ThreadId) -> usize {
        let is_report = |e: &LogEvent| matches!(e, LogEvent::ChildReported(_));
        self.log(parent).iter().filter(|e| is_report(e)).count()
    }

    async fn restart(self) -> T {
        self.host.shutdown().await;
        let Self { host, fake, dir } = self;
        drop(host);
        let (host, settled) = open(dir.path(), 2, &fake);
        start(&host, &settled).await;
        T { host, fake, dir }
    }
}

fn future(ms: i64) -> String {
    goat2_host::thread_actions::format_ms(goat2_engine_api::now_ms() + ms)
}

#[tokio::test]
async fn with_nothing_chosen_a_new_default_moves_running_and_limited_threads() {
    let t = setup().await;
    // Nobody lets work move by itself, so only the new default moves the limited thread.
    t.settings("automaticAccountSwitching", json!(false)).await;
    let limited = t.thread("limited", "codex").await;
    t.hit_limit(&limited, None).await;
    t.stopped(&limited).await;
    let running = t.thread("running", "codex").await;
    let idle = t.thread("idle", "codex").await;
    assert!(t.fake.finish_turn(&idle, "done"));
    eventually("the idle thread is done", || {
        t.host.store().fold(&idle).unwrap().active_run_id.is_none()
    })
    .await;

    assert_eq!(
        t.host.settings_store().get().running_session_switch_policy,
        None
    );
    let answer = t.set_default("codex-2").await;
    assert_eq!(answer.affected_threads, Some(2));
    t.runs_on(&running, "codex-2").await;
    t.runs_on(&limited, "codex-2").await;

    let fold = t.host.store().fold(&limited).unwrap();
    assert!(fold.open_requests.is_empty(), "the old limit is closed");
    assert!(t.last_prompt(&limited).contains("work on limited"));
    assert!(t.last_prompt(&running).contains("Continue that work"));
    let stopped = t.log(&running).into_iter().find_map(|e| match e {
        LogEvent::RunFinished(f) => Some(f),
        _ => None,
    });
    let stopped = stopped.unwrap();
    assert_eq!(stopped.outcome, RunOutcome::Interrupted);
    assert_eq!(stopped.reason.as_deref(), Some(REASON));
    assert_eq!(t.account(&idle), "codex", "an idle thread stays");
}

#[tokio::test]
async fn ask_counts_the_threads_and_moves_them_only_when_told() {
    let t = setup().await;
    t.policy(RunningSessionSwitchPolicy::Ask).await;
    let first = t.thread("first", "codex").await;
    t.hit_limit(&first, None).await;
    t.stopped(&first).await;
    let second = t.thread("second", "codex").await;
    let answer = t.set_default("codex-2").await;
    assert_eq!(answer.affected_threads, Some(2));
    settle().await;
    assert_eq!([t.account(&first), t.account(&second)], ["codex", "codex"]);

    let only = |ids: Option<Vec<ThreadId>>| ProviderAccountEdit::MoveThreads {
        instance_id: "codex-2".into(),
        thread_ids: ids,
    };
    let moved = t.edit("one", only(Some(vec![first.clone()]))).await;
    assert_eq!(moved.affected_threads, Some(1));
    t.runs_on(&first, "codex-2").await;
    settle().await;
    assert_eq!(t.account(&second), "codex", "it was not named");
    let moved = t.edit("rest", only(None)).await;
    assert_eq!(moved.affected_threads, Some(1));
    t.runs_on(&second, "codex-2").await;
}

#[tokio::test]
async fn keep_leaves_every_thread_where_it_is() {
    let t = setup().await;
    t.policy(RunningSessionSwitchPolicy::Keep).await;
    let running = t.thread("running", "codex").await;
    let limited = t.thread("limited", "codex").await;
    t.hit_limit(&limited, None).await;
    t.stopped(&limited).await;
    assert_eq!(t.set_default("codex-2").await.affected_threads, None);
    settle().await;
    assert_eq!(t.account(&running), "codex");
    assert_eq!(t.account(&limited), "codex");
    assert!(t.limited(&limited));
}

#[tokio::test]
async fn the_settings_command_moves_threads_too_and_archived_ones_stay() {
    let t = setup().await;
    t.settings("automaticAccountSwitching", json!(false)).await;
    let archived = t.thread("archived", "codex").await;
    t.hit_limit(&archived, None).await;
    t.stopped(&archived).await;
    t.host
        .command(ClientFrame::ArchiveThread {
            req_id: "r".into(),
            client_request_id: "archive".into(),
            thread_id: archived.clone(),
            archived: true,
            machine: None,
        })
        .await
        .unwrap();
    let running = t.thread("running", "codex").await;
    t.settings("driverDefaultAccounts", json!({"codex": "codex-2"}))
        .await;
    t.runs_on(&running, "codex-2").await;
    settle().await;
    assert_eq!(t.account(&archived), "codex");
}

#[tokio::test]
async fn a_thread_that_waits_for_an_answer_moves_after_it() {
    let t = setup().await;
    let id = t.thread("asks", "codex").await;
    let turn = t.fake.active_turn(&id).unwrap();
    assert!(t.fake.emit(
        &id,
        EngineEvent::RequestOpened {
            turn_id: turn,
            key: "approval".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run it?".into(),
            item: None,
        },
    ));
    eventually("the approval is open", || {
        !t.host.store().fold(&id).unwrap().open_requests.is_empty()
    })
    .await;
    t.set_default("codex-2").await;
    settle().await;
    assert_eq!(t.account(&id), "codex", "the question is not taken away");
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "yes".into(),
            thread_id: id.clone(),
            request_id: t.host.store().fold(&id).unwrap().open_requests[0]
                .request_id
                .clone(),
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    t.runs_on(&id, "codex-2").await;
}

#[tokio::test]
async fn a_limited_thread_fails_over_by_itself() {
    let t = setup().await;
    let id = t.thread("mine", "codex").await;
    t.hit_limit(&id, None).await;
    t.runs_on(&id, "codex-2").await;
    assert_eq!(t.switches(&id), ["codex-2"]);
    assert!(t.last_prompt(&id).contains("work on mine"));
    assert!(!t.limited(&id));
}

#[tokio::test]
async fn no_failover_when_the_person_does_not_let_work_move() {
    for (key, value) in [
        ("automaticAccountSwitching", json!(false)),
        ("runningSessionSwitchPolicy", json!("keep")),
        ("runningSessionSwitchPolicy", json!("ask")),
    ] {
        let t = setup().await;
        t.settings(key, value.clone()).await;
        let id = t.thread("mine", "codex").await;
        t.hit_limit(&id, None).await;
        t.stopped(&id).await;
        settle().await;
        assert_eq!(t.account(&id), "codex", "{key} {value}");
        assert!(t.limited(&id), "{key} {value}");
    }
}

#[tokio::test]
async fn every_account_is_tried_once_and_then_the_thread_waits() {
    let t = setup_with(&[("codex-2", "chatgpt"), ("codex-3", "chatgpt")]).await;
    let id = t.thread("mine", "codex").await;
    for next in ["codex-2", "codex-3"] {
        // Only the thread reports the limit, so the accounts still look open.
        let turn = t.fake.active_turn(&id).unwrap();
        t.fake.emit(
            &id,
            EngineEvent::UsageLimited {
                turn_id: Some(turn.clone()),
                message: "limit".into(),
                reset_at: Some(future(3_600_000)),
            },
        );
        t.fake.emit(
            &id,
            EngineEvent::TurnFinished {
                turn_id: turn,
                outcome: TurnOutcome::Failed {
                    reason: "limit".into(),
                },
            },
        );
        t.runs_on(&id, next).await;
    }
    t.hit_limit(&id, Some(future(3_600_000))).await;
    t.stopped(&id).await;
    settle().await;
    assert_eq!(t.switches(&id), ["codex-2", "codex-3"]);
    let t = t.restart().await;
    t.checked(3).await;
    settle().await;
    assert_eq!(
        t.switches(&id),
        ["codex-2", "codex-3"],
        "also after a restart"
    );
    assert!(t.limited(&id));
}

#[tokio::test]
async fn a_thread_never_starts_to_bill_an_api_key_by_itself() {
    let t = setup_with(&[("codex-key", "apikey")]).await;
    t.policy(RunningSessionSwitchPolicy::Keep).await;
    // Also not when the key is the chosen default.
    t.set_default("codex-key").await;
    t.policy(RunningSessionSwitchPolicy::Restart).await;
    let id = t.thread("mine", "codex").await;
    t.hit_limit(&id, None).await;
    t.stopped(&id).await;
    settle().await;
    assert_eq!(t.account(&id), "codex");
    // The person lets it.
    t.settings("excludeApiKeysFromAutoSwitch", json!(false))
        .await;
    t.runs_on(&id, "codex-key").await;
}

#[tokio::test]
async fn a_paused_account_takes_over_once_it_is_resumed() {
    let t = setup().await;
    let paused = |paused| ProviderAccountEdit::SetPaused {
        instance_id: "codex-2".into(),
        paused,
    };
    t.edit("pause", paused(true)).await;
    let id = t.thread("mine", "codex").await;
    t.hit_limit(&id, None).await;
    t.stopped(&id).await;
    settle().await;
    assert_eq!(t.account(&id), "codex");
    t.edit("resume", paused(false)).await;
    t.runs_on(&id, "codex-2").await;
}

#[tokio::test]
async fn a_parent_hears_of_a_moved_child_only_when_its_work_ends() {
    let t = setup().await;
    let parent = t.thread("parent", "codex-2").await;
    let child = t.child(&parent, "codex").await;
    t.set_default("codex-2").await;
    // codex-2 is the parent's account already, so only the child moves.
    t.runs_on(&child, "codex-2").await;
    settle().await;
    assert_eq!(t.reported(&parent), 0, "the child goes on");
    assert!(t.fake.finish_turn(&child, "all done"));
    eventually("the parent hears the end", || t.reported(&parent) == 1).await;
}

#[tokio::test]
async fn a_parent_hears_of_a_limit_only_when_no_account_takes_over() {
    let t = setup().await;
    let parent = t.thread("parent", "codex-2").await;
    let child = t.child(&parent, "codex").await;
    t.hit_limit(&child, None).await;
    t.runs_on(&child, "codex-2").await;
    settle().await;
    assert_eq!(t.reported(&parent), 0, "the child goes on");
    t.hit_limit(&child, None).await;
    t.stopped(&child).await;
    eventually("the parent hears that it stopped", || {
        t.reported(&parent) == 1
    })
    .await;
}

#[tokio::test]
async fn a_continuation_that_never_starts_tells_the_parent() {
    for how in ["cancel_queued", "stop_thread"] {
        let t = setup().await;
        let parent = t.thread("parent", "codex-2").await;
        let child = t.child(&parent, "codex").await;
        // Nothing starts, so the continue message stays in the queue.
        let _hold = t.host.scheduler().hold_new_runs();
        t.set_default("codex-2").await;
        let waiting = || {
            let fold = t.host.store().fold(&child).unwrap();
            let next = |q: &&goat2_contracts::QueuedInput| is_continue_input(&q.input_id);
            fold.queued_inputs
                .iter()
                .find(next)
                .map(|q| q.input_id.clone())
        };
        eventually("the work waits to go on", || {
            t.account(&child) == "codex-2" && waiting().is_some()
        })
        .await;
        settle().await;
        assert_eq!(t.reported(&parent), 0, "{how}");
        let mut frame =
            json!({"type": how, "reqId": "r", "clientRequestId": how, "threadId": child});
        if how == "cancel_queued" {
            frame["inputId"] = json!(waiting().unwrap());
        }
        t.host
            .command(serde_json::from_value(frame).unwrap())
            .await
            .unwrap();
        eventually(&format!("the parent hears that it stopped: {how}"), || {
            t.reported(&parent) == 1
        })
        .await;
    }
}

#[tokio::test]
async fn a_move_cut_off_after_the_switch_goes_on_at_the_next_start() {
    let t = setup().await;
    t.settings("automaticAccountSwitching", json!(false)).await;
    let id = t.thread("mine", "codex").await;
    t.hit_limit(&id, None).await;
    t.stopped(&id).await;
    t.host.shutdown().await;
    let T { host, fake, dir } = t;
    let from = host.store().card(&id).unwrap().engine;
    host.store()
        .append(
            &id,
            vec![LogEvent::ProviderSwitched(Box::new(
                goat2_contracts::ProviderSwitched {
                    context_handoff_id: goat2_contracts::ContextHandoffId::new("handoff-cut"),
                    provider_instance_id: "codex-2".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex-2".into(),
                        ..from.model_selection.clone()
                    },
                    from_provider_instance_id: from.provider_instance_id.clone(),
                    from_model_selection: from.model_selection.clone(),
                    strategy: goat2_contracts::HandoffStrategy::FullThreadSummary,
                },
            ))],
        )
        .unwrap();
    drop(host);
    let (host, settled) = open(dir.path(), 2, &fake);
    start(&host, &settled).await;
    let t = T { host, fake, dir };
    t.runs_on(&id, "codex-2").await;
    assert!(t.last_prompt(&id).contains("work on mine"));
    assert!(!t.limited(&id));
}

#[tokio::test]
async fn a_queued_message_runs_after_the_moved_work() {
    let t = setup().await;
    let id = t.thread("mine", "codex").await;
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "next".into(),
            thread_id: id.clone(),
            text: "and then this".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await
        .unwrap();
    t.set_default("codex-2").await;
    t.runs_on(&id, "codex-2").await;
    let first = t.log(&id).into_iter().rev().find_map(|e| match e {
        LogEvent::RunStarted(run) => run.input_ids.first().cloned(),
        _ => None,
    });
    assert!(is_continue_input(&first.unwrap()));
}

#[tokio::test]
async fn threads_follow_a_default_that_changes_twice() {
    let t = setup().await;
    let id = t.thread("mine", "codex").await;
    t.set_default("codex-2").await;
    t.set_default("codex").await;
    eventually("the thread is back on the default and runs", || {
        t.account(&id) == "codex" && t.fake.active_turn(&id).is_some()
    })
    .await;
    settle().await;
    assert_eq!(t.account(&id), "codex");
}
