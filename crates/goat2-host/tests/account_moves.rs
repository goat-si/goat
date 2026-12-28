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
use goat2_host::api::{Caller, McpHost, SurfaceResult, WsHost};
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
    store: Arc<LaneAStore>,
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

fn open(
    dir: &std::path::Path,
    generation: u64,
    fake: &FakeEngine,
) -> (Host, Arc<LaneAStore>, Vec<ThreadId>) {
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.into(), generation, "ui-token".into(), "/tmp".into())
    };
    let (store, report) = LaneAStore::open(dir).unwrap();
    let stall = StallRecorder::open(dir).unwrap();
    let store = Arc::new(store);
    let host = Host::open(opts, store.clone(), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    let settled = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    (host, store, settled)
}

async fn start(host: &Host, settled: &[ThreadId]) {
    start_with(
        host,
        settled,
        goat2_host_control_runtime::control::account_moves::start,
    )
    .await;
}

async fn start_with(host: &Host, settled: &[ThreadId], moves: impl FnOnce(&Host)) {
    host.start(settled).await.unwrap();
    moves(host);
    let _list = host.watch_providers();
}

/// A host with these accounts of codex, all signed in: the built-in one and the others by id and kind.
async fn setup_with(others: &[(&str, &str)]) -> T {
    let runner = goat2_host_control_runtime::control::account_moves::start;
    setup_moved_by(others, runner).await
}

async fn setup_moved_by(others: &[(&str, &str)], moves: impl FnOnce(&Host)) -> T {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    fake.set_probe_for("codex", Ok(account("codex", "chatgpt")));
    for (id, kind) in others {
        fake.set_probe_for(id, Ok(account(id, kind)));
    }
    let (host, store, settled) = open(dir.path(), 1, &fake);
    start_with(&host, &settled, moves).await;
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
            create_only: false,
            machine: None,
        })
        .await
        .unwrap();
    }
    let t = T {
        host,
        store,
        fake,
        dir,
    };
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
            expected: None,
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

    /// The agent of a thread that runs, as its tools see it.
    async fn caller(&self, parent: &ThreadId) -> Caller {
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
        self.host.mcp().caller(&grant).await.unwrap()
    }

    async fn launch(&self, launcher: &ThreadId, account: &str) -> ThreadId {
        let caller = self.caller(launcher).await;
        let args = json!({
            "title": "launched", "message": "work of the launch", "cwd": "/tmp",
            "modelSelection": {"instanceId": account, "model": "gpt-6.1-terra"},
        });
        let started = (self.host.mcp())
            .thread_launch(&caller, serde_json::from_value(args).unwrap())
            .await;
        let SurfaceResult::Ok { value, .. } = started else {
            panic!("not launched: {started:?}")
        };
        let id = value["threadId"]
            .as_str()
            .or(value["started"]["threadId"].as_str());
        let id = ThreadId::new(id.unwrap_or_else(|| panic!("{value}")));
        self.runs(&id, "the launch runs").await;
        id
    }

    /// What a launcher was woken with.
    fn wakes(&self, launcher: &ThreadId) -> Vec<String> {
        let log = self.log(launcher).into_iter();
        log.filter_map(|e| match e {
            LogEvent::InputAccepted(input) if input.client_request_id.starts_with("local-") => {
                Some(input.text)
            }
            _ => None,
        })
        .collect()
    }

    fn first_input(&self, id: &ThreadId) -> goat2_contracts::InputId {
        let mut log = self.log(id).into_iter();
        log.find_map(|e| match e {
            LogEvent::InputAccepted(input) => Some(input.input_id),
            _ => None,
        })
        .unwrap()
    }

    async fn send(&self, id: &ThreadId, text: &str) {
        let frame = json!({"type": "send_input", "reqId": "r", "clientRequestId": text, "threadId": id,
            "text": text, "mode": "followup"});
        self.host
            .command(serde_json::from_value(frame).unwrap())
            .await
            .unwrap();
    }

    /// A child that the agent of the running parent starts on this account.
    async fn child(&self, parent: &ThreadId, account: &str) -> ThreadId {
        let caller = self.caller(parent).await;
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
        let Self {
            host,
            store,
            fake,
            dir,
        } = self;
        drop((host, store));
        let (host, store, settled) = open(dir.path(), 2, &fake);
        start(&host, &settled).await;
        T {
            host,
            store,
            fake,
            dir,
        }
    }

    /// Every log write fails until this is off again.
    fn fail_writes(&self, fail_log_syncs: bool) {
        let faults = goat2_thread_store::Faults {
            fail_log_syncs,
            ..Default::default()
        };
        goat2_thread_store::testing::set_faults(self.store.raw_store(), faults);
    }

    fn fenced(&self, id: &ThreadId) -> bool {
        let card = self.host.store().cards().into_iter().find(|c| &c.id == id);
        self.host.with_fence(card.unwrap()).fenced.is_some()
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

/// Nobody chose the account, so the thread must not lose its Vault fence there.
#[tokio::test]
async fn a_thread_behind_the_vault_fence_passes_over_an_account_without_it() {
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
    let t = setup_with(&[("codex-2", "chatgpt"), ("codex-3", "chatgpt")]).await;
    let supported = goat2_engine_api::vault_fence::VaultFenceSupport::Supported;
    t.fake.set_vault_fence_support(supported);
    t.fake.never_fence("codex-2");
    let id = t.thread("mine", "codex").await;
    let _on = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    t.hit_limit(&id, None).await;
    eventually("the thread goes on with another account", || {
        t.account(&id) != "codex"
    })
    .await;
    assert_eq!(t.switches(&id), ["codex-3"]);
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
    let T {
        host,
        store,
        fake,
        dir,
    } = t;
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
    drop((host, store));
    let (host, store, settled) = open(dir.path(), 2, &fake);
    start(&host, &settled).await;
    let t = T {
        host,
        store,
        fake,
        dir,
    };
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
            quoted_message: None,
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
    t.runs_on(&id, "codex-2").await;
    t.set_default("codex").await;
    t.runs_on(&id, "codex").await;
    assert_eq!(t.switches(&id), ["codex-2", "codex"]);
}

#[tokio::test]
async fn whoever_waits_for_a_limited_thread_gets_the_end_of_its_work() {
    let t = setup().await;
    let caller = t.thread("caller", "codex-2").await;
    let caller = t.caller(&caller).await;
    let id = t.thread("mine", "codex").await;
    let input = t.first_input(&id);
    let (host, target) = (t.host.clone(), id.clone());
    let wait = Duration::from_secs(20);
    let ends = tokio::spawn(async move {
        host.wait_run_end(&caller, &target, None, Some(20_000))
            .await
    });
    let (host, target) = (t.host.clone(), id.clone());
    let replies =
        tokio::spawn(async move { host.wait_reply(&target, 0, Some(input), true, wait).await });
    settle().await;
    t.hit_limit(&id, None).await;
    t.runs_on(&id, "codex-2").await;
    settle().await;
    assert!(
        !ends.is_finished() && !replies.is_finished(),
        "the work goes on"
    );
    assert!(t.fake.finish_turn(&id, "all done"));
    let SurfaceResult::Ok { value, .. } = ends.await.unwrap() else {
        panic!("the wait failed")
    };
    assert!(value.to_string().contains("completed"), "{value}");
    let reply = replies.await.unwrap().unwrap();
    assert_eq!(reply.run_outcome, Some(RunOutcome::Completed), "{reply:?}");
    assert_eq!(reply.reply_text.as_deref(), Some("all done"));
}

#[tokio::test]
async fn a_launcher_hears_only_the_end_of_a_limited_thread() {
    let t = setup().await;
    let launcher = t.thread("launcher", "codex-2").await;
    let id = t.launch(&launcher, "codex").await;
    t.hit_limit(&id, None).await;
    t.runs_on(&id, "codex-2").await;
    settle().await;
    assert_eq!(t.wakes(&launcher), Vec::<String>::new(), "the work goes on");
    assert!(t.fake.finish_turn(&id, "all done"));
    eventually("the launcher hears the end", || {
        t.wakes(&launcher).len() == 1
    })
    .await;
    settle().await;
    let wakes = t.wakes(&launcher);
    assert!(
        wakes.len() == 1 && wakes[0].contains("all done"),
        "{wakes:?}"
    );
}

#[tokio::test]
async fn a_launcher_hears_of_a_limit_nobody_takes_over() {
    let t = setup().await;
    t.policy(RunningSessionSwitchPolicy::Keep).await;
    let launcher = t.thread("launcher", "codex-2").await;
    let id = t.launch(&launcher, "codex").await;
    t.hit_limit(&id, None).await;
    eventually("the launcher hears of the limit", || {
        !t.wakes(&launcher).is_empty()
    })
    .await;
}

#[tokio::test]
async fn a_goal_goes_on_with_the_new_account() {
    for status in ["active", "usage_limited"] {
        let t = setup().await;
        let id = t.thread("mine", "codex").await;
        let goal = json!({"objective": "ship the parser", "status": status});
        let goal = Some(serde_json::from_value(goal).unwrap());
        assert!(t.fake.emit(&id, EngineEvent::GoalUpdated { goal }));
        eventually("the goal is known", || {
            t.host.store().card(&id).unwrap().goal.is_some()
        })
        .await;
        t.hit_limit(&id, None).await;
        t.runs_on(&id, "codex-2").await;
        let prompt = t.last_prompt(&id);
        assert!(prompt.contains("ship the parser"), "{status}: {prompt}");
    }
}

#[tokio::test]
async fn a_thread_the_person_stopped_stays() {
    let t = setup().await;
    let id = t.thread("mine", "codex").await;
    t.send(&id, "and then this").await;
    let stop =
        json!({"type": "stop_thread", "reqId": "r", "clientRequestId": "stop", "threadId": id});
    t.host
        .command(serde_json::from_value(stop).unwrap())
        .await
        .unwrap();
    eventually("the turn is asked to stop", || t.host.is_queue_held(&id)).await;
    if let Some(turn) = t.fake.active_turn(&id) {
        let outcome = TurnOutcome::Interrupted;
        t.fake.emit(
            &id,
            EngineEvent::TurnFinished {
                turn_id: turn,
                outcome,
            },
        );
    }
    eventually("the thread is stopped", || {
        t.host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;
    t.set_default("codex-2").await;
    settle().await;
    assert_eq!(t.account(&id), "codex");
    assert!(t.fake.active_turn(&id).is_none() && t.host.is_queue_held(&id));
}

#[tokio::test]
async fn the_children_of_a_moved_thread_keep_running() {
    let t = setup().await;
    let parent = t.thread("parent", "codex").await;
    let child = t.child(&parent, "codex-2").await;
    let run = t.host.store().fold(&child).unwrap().active_run_id;
    t.set_default("codex-2").await;
    t.runs_on(&parent, "codex-2").await;
    settle().await;
    assert_eq!(t.host.store().fold(&child).unwrap().active_run_id, run);
    assert!(t.switches(&child).is_empty());
}

#[tokio::test]
async fn a_dismissed_limit_still_tells_the_parent() {
    let t = setup().await;
    let parent = t.thread("parent", "codex-2").await;
    let child = t.child(&parent, "codex").await;
    let turn = t.fake.active_turn(&child).unwrap();
    let limited = EngineEvent::UsageLimited {
        turn_id: Some(turn.clone()),
        message: "limit".into(),
        reset_at: None,
    };
    assert!(t.fake.emit(&child, limited));
    let open = || t.host.store().fold(&child).unwrap().open_requests;
    eventually("the limit is open", || !open().is_empty()).await;
    let dismiss = json!({"type": "resolve_request", "reqId": "r", "clientRequestId": "no", "threadId": child,
        "requestId": open()[0].request_id, "outcome": "cancel"});
    t.host
        .command(serde_json::from_value(dismiss).unwrap())
        .await
        .unwrap();
    let outcome = TurnOutcome::Failed {
        reason: "limit".into(),
    };
    assert!(t.fake.emit(
        &child,
        EngineEvent::TurnFinished {
            turn_id: turn,
            outcome
        }
    ));
    eventually("the parent hears that it failed", || {
        t.reported(&parent) == 1
    })
    .await;
    assert_eq!(t.account(&child), "codex");
}

#[tokio::test]
async fn a_bot_goes_on_with_another_account_at_its_limit() {
    let t = setup().await;
    let bot = t.host.bots_snapshot()[0].session_thread_id.clone();
    t.send(&bot, "plan the week").await;
    t.runs(&bot, "the bot answers").await;
    if t.account(&bot) != "codex" {
        panic!("the bot starts on {}", t.account(&bot));
    }
    t.hit_limit(&bot, None).await;
    t.runs_on(&bot, "codex-2").await;
    assert!(t.last_prompt(&bot).contains("plan the week"));
}

/// The queued message waits for the move, so it does not start on the account that is used up.
#[tokio::test]
async fn a_message_queued_at_the_limit_runs_after_the_move_and_the_launcher_hears_the_end() {
    let t = setup().await;
    let launcher = t.thread("launcher", "codex-2").await;
    let id = t.launch(&launcher, "codex").await;
    t.send(&id, "and then this").await;
    t.hit_limit(&id, None).await;
    t.runs_on(&id, "codex-2").await;
    let started = t
        .log(&id)
        .into_iter()
        .filter(|e| matches!(e, LogEvent::RunStarted(_)));
    assert_eq!(started.count(), 2, "nothing ran in between");
    assert!(
        t.last_prompt(&id).contains("work of the launch"),
        "the work goes on first"
    );
    assert!(!t.host.providers_service().is_failing_over(&id));
    while let Some(turn) = t.fake.active_turn(&id) {
        assert!(t.fake.finish_turn(&id, "all done"));
        eventually("the turn is over", || {
            t.fake.active_turn(&id).as_ref() != Some(&turn)
        })
        .await;
        settle().await;
    }
    eventually("the launcher hears the end", || {
        t.wakes(&launcher)
            .iter()
            .any(|wake| wake.contains("all done"))
    })
    .await;
    assert!(
        t.wakes(&launcher)
            .iter()
            .all(|wake| !wake.contains("limit"))
    );
    let sent = t.last_prompt(&id).contains("and then this");
    assert!(sent, "the queued message ran too");
}

/// With no other account the queued message does not wait for ever.
#[tokio::test]
async fn a_queued_message_goes_on_when_no_account_takes_over() {
    let t = setup().await;
    t.settings("automaticAccountSwitching", json!(false)).await;
    let id = t.thread("mine", "codex").await;
    t.send(&id, "and then this").await;
    t.hit_limit(&id, None).await;
    eventually("the message runs", || {
        t.fake.active_turn(&id).is_some() && t.last_prompt(&id).contains("and then this")
    })
    .await;
    assert_eq!(t.account(&id), "codex");
}

/// A question to the person that opens with the limit is what the thread waits for, so nobody takes it over.
#[tokio::test]
async fn a_limit_behind_another_question_is_told_at_once() {
    let t = setup().await;
    let parent = t.thread("parent", "codex-2").await;
    let child = t.child(&parent, "codex").await;
    let steer = json!({"type": "send_input", "reqId": "r", "clientRequestId": "steer", "threadId": child,
        "text": "also this", "mode": "steer"});
    t.host
        .command(serde_json::from_value(steer).unwrap())
        .await
        .unwrap();
    eventually("the engine has the steer", || {
        !t.host
            .store()
            .fold(&child)
            .unwrap()
            .steered_inputs
            .is_empty()
    })
    .await;
    t.hit_limit(&child, None).await;
    eventually("the parent hears that it stopped", || {
        t.reported(&parent) == 1
    })
    .await;
    let open = t.host.store().fold(&child).unwrap().open_requests;
    assert!(
        open.iter().any(|r| r.kind == RequestKind::Resend),
        "{open:?}"
    );
    assert!(!t.host.providers_service().is_failing_over(&child));
    assert_eq!(t.account(&child), "codex");
}

/// The log fails after the turn was stopped and before the switch. The thread comes back by itself (#7241), and
/// then it still moves.
#[tokio::test]
async fn a_move_cut_off_by_a_failed_write_goes_on_once_the_log_is_back() {
    let t = setup().await;
    let id = t.thread("mine", "codex").await;
    let hold = t.fake.hold_interrupt_calls();
    t.set_default("codex-2").await;
    eventually("the move stops the turn", || {
        t.fake.interrupt_calls_held() == 1
    })
    .await;
    t.fail_writes(true);
    drop(hold);
    eventually("the thread is stopped by its log", || t.fenced(&id)).await;
    t.fail_writes(false);
    eventually("the log is written again", || !t.fenced(&id)).await;
    t.runs_on(&id, "codex-2").await;
    assert_eq!(t.switches(&id), ["codex-2"]);
}

/// A parent whose log comes back (#7241) asks what its quiet children did. One that is about to go on with another
/// account has no result yet.
#[tokio::test]
async fn a_recovered_parent_hears_nothing_of_a_child_that_fails_over() {
    // Nobody decides here, so the child stays between its limit and the next account.
    let (moves, _undecided) = tokio::sync::mpsc::unbounded_channel();
    let t = setup_moved_by(&[("codex-2", "chatgpt")], |host| {
        host.providers_service().set_account_moves(moves)
    })
    .await;
    let parent = t.thread("parent", "codex-2").await;
    let child = t.child(&parent, "codex").await;
    t.hit_limit(&child, None).await;
    t.stopped(&child).await;
    assert!(t.host.providers_service().is_failing_over(&child));

    t.fail_writes(true);
    let item =
        goat2_host::engine::fake::assistant_item(&parent, &"lost".into(), "late", "not saved");
    let lost = EngineEvent::ItemCompleted {
        turn_id: t.fake.active_turn(&parent).unwrap(),
        item: Box::new(item),
        locator: None,
    };
    assert!(t.fake.emit(&parent, lost));
    eventually("the parent is stopped by its log", || t.fenced(&parent)).await;
    t.fail_writes(false);
    eventually("the parent is back", || !t.fenced(&parent)).await;
    settle().await;
    assert_eq!(t.reported(&parent), 0, "the child has no result yet");

    // No account takes over after all: now the parent hears of it, once.
    t.host.providers_service().end_failover(&child);
    t.host
        .send_if_live(&child, goat2_host::core::actor::Msg::TellUntold);
    eventually("the parent hears of its child", || t.reported(&parent) == 1).await;
    settle().await;
    assert_eq!(t.reported(&parent), 1);
}
