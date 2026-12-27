//! The brain on the host: takeover after the main bot's machine slept, the woken machine fenced
//! (each request answered once), no quorum = nothing sent, a worker never asks, the switch off
//! gates nothing, routing and the failover notice, and the live path on a real control node.

use crate::HostMcp as _;
use goat2_host_bot::bot::HostBots as _;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::{BotRole, ClientFrame, NotifyKind, ThreadKind};
use goat2_control::state::{Command, ControlEntry, ControlState, MAX_BRAIN_SKEW_MS, Response};

use crate::api::WsHost;
use crate::core::Host;
use crate::core::HostOptions;
use crate::stall::StallRecorder;
use goat2_contracts::ThreadId;
use goat2_control::node::BrainFence;
use goat2_control::node::FenceCheckError;
use goat2_control::state::PoolBrainLease;
use goat2_host_bot::bot::pool::LocalMain;
use goat2_host_bot::bot::pool::PoolRole;
use goat2_host_bot::bot::pool::{self, JoinJournal, MainRef, write_journal};
use goat2_host_bot::bot::pool_brain::*;
use goat2_host_peer::rpc::PeerBrainFence;

const T0: u64 = 1_000_000;

#[tokio::test]
async fn wait_promotion_succeeds_even_when_pool_brain_permit_expired_and_subsequent_write_fences() {
    use crate::api::{Caller, McpHost, SurfaceResult, ThreadWaitArgs, UserSendArgs};
    use crate::core::commands::{NewThread, create_thread};
    use goat2_contracts::{InputMode, ThreadKind};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host_with(
        dir.path(),
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|bot| bot.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let send_input = |key: &str| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        text: key.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    host.command(send_input("start-promotion")).await.unwrap();
    let caller = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(rt) = host.runtime_of(&thread)
                && let Some(run_id) = rt.active_run
            {
                break Caller {
                    thread_id: thread.clone(),
                    kind: ThreadKind::Bot,
                    run_id,
                    process_generation: rt.process_generation,
                };
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("bot run started");
    let bot_card = host.store().card(&thread).unwrap();
    let target = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "watched".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: bot_card.engine,
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    host.runtime_update(&target, |rt| rt.busy = true);
    let args = ThreadWaitArgs {
        thread_id: target,
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: None,
        input_id: None,
        return_reply: None,
    };
    let mut wait = Box::pin(host.mcp().thread_wait(&caller, args));
    assert!(futures_util::poll!(&mut wait).is_pending());
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            main: Some(MainRef {
                bot_id: main.bot_id.to_string(),
                machine: "m-a".into(),
            }),
            local_main: LocalMain::Kept,
            ..Default::default()
        },
    )
    .unwrap();
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() - 1,
            fence: 1,
        })),
    );
    assert_eq!(
        output_still_valid(&host, &thread),
        Err(BrainRefusal::Expired)
    );
    let before = host
        .mcp()
        .user_send(
            &caller,
            UserSendArgs {
                kind: NotifyKind::Ack,
                text: "fenced before promotion".into(),
            },
        )
        .await;
    assert!(
        matches!(before, SurfaceResult::Error { ref error } if error.reason == "brain_fenced"),
        "{before:?}"
    );
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() - 1,
            fence: 1,
        })),
    );
    host.command(send_input("followup-promotion"))
        .await
        .unwrap();
    let SurfaceResult::Ok { value, .. } = tokio::time::timeout(Duration::from_secs(2), &mut wait)
        .await
        .expect("wait promoted")
    else {
        panic!("wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    let write = host
        .mcp()
        .user_send(
            &caller,
            UserSendArgs {
                kind: NotifyKind::Ack,
                text: "fenced".into(),
            },
        )
        .await;
    assert!(
        matches!(write, SurfaceResult::Error { ref error } if error.reason == "brain_fenced"),
        "{write:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn unconfirmed_brain_refuses_promise_notice_and_child_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut options = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    options.bot_runtime = Some(goat2_host_bot::BotService::FACTORY);
    options.bot_guards.child_result_fallback_after = Duration::from_millis(100);
    options.bot_guards.check_every = Duration::from_millis(20);
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap()
        .session_thread_id;
    goat2_host_bot::bot::guards::watch(
        &host,
        &thread,
        &goat2_contracts::InputId::new("human"),
        goat2_host_bot::bot::receipt_lang::ReceiptLang::En,
    );
    let run = goat2_contracts::RunId::new("test-run");
    host.append(
        &thread,
        vec![
            goat2_contracts::LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: goat2_contracts::InputId::new("human"),
                from: goat2_contracts::InputSource::User,
                mode: goat2_contracts::InputMode::Followup,
                text: "check".into(),
                attachments: vec![],
                context_records: vec![],
                client_request_id: "human".into(),
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                kind: None,
                source: None,
                request_hash: None,
                starts_run: true,
                model_override: None,
                quoted_message: None,
                trigger: None,
            }),
            goat2_contracts::LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: vec![goat2_contracts::InputId::new("human")],
                generation: 1,
                engine_ref: None,
            }),
            goat2_contracts::LogEvent::InputDelivered(goat2_contracts::InputDelivered {
                input_id: goat2_contracts::InputId::new("human"),
                run_id: run.clone(),
                delivered_as: goat2_contracts::DeliveredAs::Turn,
                outcome: goat2_contracts::DeliveryOutcome::Accepted,
            }),
            goat2_contracts::LogEvent::RunFinished(goat2_contracts::RunFinished {
                run_id: run.clone(),
                outcome: goat2_contracts::RunOutcome::Completed,
                stopped_by: None,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            }),
        ],
    )
    .unwrap();
    goat2_host_bot::bot::guards::check_promise(&host, &thread, &run, "I'll check later.").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !host.store().read_after(&thread, 0).unwrap().iter().any(|line| {
            matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(input) if input.client_request_id == "guard:fake-async-promise:test-run")
        }) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    goat2_host_bot::bot::guards::check_promise(&host, &thread, &run, "I'll check later.").await;
    let outcome = crate::core::ChildOutcome {
        child_thread_id: ThreadId::new("child"),
        child_run_id: None,
        status: goat2_contracts::ChildResultStatus::Completed,
        summary: "done".into(),
        cursor: goat2_contracts::ThreadCursor {
            epoch: goat2_contracts::Epoch::new("e"),
            seq: 0,
        },
    };
    goat2_host_bot::bot::guards::watch_child_report(
        &host,
        &thread,
        &outcome,
        "child",
        &goat2_contracts::InputId::new("wake"),
        None,
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    let lines = host.store().read_after(&thread, 0).unwrap();
    assert!(!lines.iter().any(|line| matches!(&line.event, goat2_contracts::LogEvent::UserNotified(n) if n.kind == NotifyKind::Notice || (n.kind == NotifyKind::Result && n.source == Some(goat2_contracts::NotificationSource::Fallback)))));
    host.shutdown().await;
}

/// The record every machine shares, with the record clock the test moves.
#[derive(Default)]
struct Shared {
    state: Mutex<(u64, ControlState)>,
    now: AtomicU64,
    acquires: AtomicU64,
}

impl Shared {
    fn apply(&self, cmd: Command) -> Response {
        let mut g = self.state.lock().unwrap();
        g.0 += 1;
        let index = g.0;
        g.1.apply(
            index,
            &ControlEntry::new(self.now.load(Ordering::SeqCst), &cmd),
        )
    }

    fn lease(&self) -> PoolBrainLease {
        self.state
            .lock()
            .unwrap()
            .1
            .pool
            .brain_lease
            .clone()
            .unwrap()
    }
}

/// One machine's link to the record; `cut` = asleep or offline (no quorum reachable); `ahead`
/// = how far its clock runs ahead of the record's.
struct Link {
    shared: Arc<Shared>,
    cut: AtomicBool,
    ahead: AtomicU64,
}

impl Link {
    fn new(shared: &Arc<Shared>) -> Self {
        Self {
            shared: shared.clone(),
            cut: AtomicBool::new(false),
            ahead: AtomicU64::new(0),
        }
    }

    fn wall(&self) -> u64 {
        self.shared.now.load(Ordering::SeqCst) + self.ahead.load(Ordering::SeqCst)
    }
}

impl BrainRecord for Link {
    async fn view(&self) -> BrainView {
        let g = self.shared.state.lock().unwrap();
        BrainView {
            lease: g.1.pool.brain_lease.clone(),
            primary: g.1.pool_primary().map(str::to_owned),
        }
    }

    async fn acquire(
        &self,
        machine: &str,
        node: u64,
        ttl_ms: u64,
        waited_ms: u64,
    ) -> Result<Response, String> {
        if self.cut.load(Ordering::SeqCst) {
            return Err("unreachable".into());
        }
        self.shared.acquires.fetch_add(1, Ordering::SeqCst);
        Ok(self.shared.apply(Command::PoolBrainAcquire {
            machine: machine.into(),
            node,
            ttl_ms,
            wall_ms: self.wall(),
            waited_ms,
        }))
    }

    async fn check(
        &self,
        machine: &str,
        fence: u64,
        margin_ms: u64,
    ) -> Result<BrainFence, FenceCheckError> {
        if self.cut.load(Ordering::SeqCst) {
            return Err(FenceCheckError::Unconfirmed);
        }
        match self.shared.apply(Command::PoolBrainCheck {
            machine: machine.into(),
            fence,
            margin_ms,
            wall_ms: self.wall(),
        }) {
            Response::PoolBrainFence {
                live,
                lease,
                checked_at_ms,
            } => Ok(BrainFence {
                live,
                lease,
                checked_at_ms,
            }),
            other => Err(FenceCheckError::Unexpected(other)),
        }
    }
}

/// The monotonic clock in step with the record's test clock (`T0` = the first instant).
fn mono_at(t: u64) -> Instant {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(Instant::now) + Duration::from_millis(t.saturating_sub(T0))
}

/// One keeper tick at record time `t`, the monotonic clock moving with it.
async fn tick(
    host: &Host,
    record: &impl BrainRecord,
    me: &BrainCtx,
    t: u64,
) -> Result<MainRoute, String> {
    keep_once(host, record, me, t, &move || mono_at(t)).await
}

async fn open_host(dir: &std::path::Path) -> Host {
    open_host_with(dir, Default::default()).await
}

/// This machine's join journal says it enrolled in a Pool (written before its first claim).
fn enroll(dir: &std::path::Path) {
    write_journal(
        dir,
        &JoinJournal {
            machine: Some("m-a".into()),
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
}

async fn open_host_with(dir: &std::path::Path, script: crate::engine::fake::FakeScript) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(goat2_host_bot::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(script)),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    // Host start with the Pool switch off (GOAT2_POOL=0): these tests turn it on themselves.
    host.bot_services().pool_switch.set(false).unwrap();
    host.start(&[]).await.unwrap();
    host
}

fn desktop(machine: &str, node: u64) -> BrainCtx {
    BrainCtx {
        machine: machine.into(),
        node,
        role: PoolRole::Desktop,
    }
}

/// A record whose Pool main bot is on m-a.
fn main_on_a() -> Arc<Shared> {
    let shared = Arc::new(Shared::default());
    shared.now.store(T0, Ordering::SeqCst);
    shared.apply(Command::PoolMainClaim {
        bot_id: "goat".into(),
        machine: "m-a".into(),
        node: 1,
    });
    shared
}

/// A request to the main bot: whichever machine passes the gate answers it. Returns who did.
async fn answer(machines: &[(&Host, &Link, &str)], answered: &AtomicU64) -> Vec<String> {
    let mut by = Vec::new();
    for (host, link, machine) in machines {
        if gate(host, *link, machine).await.is_ok() {
            answered.fetch_add(1, Ordering::SeqCst);
            by.push((*machine).to_owned());
        }
    }
    by
}

/// ① the main bot's machine sleeps, the online desktop takes the brain; ② the woken machine's
/// main bot is fenced (every request answered exactly once); the brain goes back to it after the
/// stand-in's lease runs out, and the stand-in is fenced from then on.
#[tokio::test]
async fn the_woken_main_machine_never_answers_a_request_its_stand_in_answers() {
    let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (host_a, host_b) = (open_host(dir_a.path()).await, open_host(dir_b.path()).await);
    let shared = main_on_a();
    let (link_a, link_b) = (Link::new(&shared), Link::new(&shared));
    let (a, b) = (desktop("m-a", 1), desktop("m-b", 2));
    let both = [(&host_a, &link_a, "m-a"), (&host_b, &link_b, "m-b")];
    let answered = AtomicU64::new(0);

    // m-a holds the brain; m-b sees it there.
    assert_eq!(
        tick(&host_a, &link_a, &a, T0).await.unwrap(),
        MainRoute::TakeOver { lapsed: None }
    );
    assert!(matches!(
        tick(&host_b, &link_b, &b, T0).await.unwrap(),
        MainRoute::There { ref machine, .. } if machine == "m-a"
    ));
    assert_eq!(answer(&both, &answered).await, ["m-a"]);
    let first = held(&host_a).unwrap();

    // m-a sleeps; its lease runs out on the record's clock; m-b asks, waits one ttl of its own
    // clock (nobody answers meanwhile), then takes over.
    link_a.cut.store(true, Ordering::SeqCst);
    let t0 = T0 + BRAIN_TTL_MS + 1;
    shared.now.store(t0, Ordering::SeqCst);
    assert_eq!(
        tick(&host_b, &link_b, &b, t0).await.unwrap(),
        MainRoute::TakeOver {
            lapsed: Some("m-a".into())
        }
    );
    assert_eq!(held(&host_b), None);
    assert!(answer(&both, &answered).await.is_empty());
    let t1 = t0 + BRAIN_TTL_MS;
    shared.now.store(t1, Ordering::SeqCst);
    tick(&host_b, &link_b, &b, t1).await.unwrap();
    let stand_in = held(&host_b).unwrap();
    assert_eq!(stand_in.lease_seq, first.lease_seq + 1);
    assert!(stand_in.fence > first.fence);
    // m-a still believes it holds the brain, but cannot confirm it: it sends nothing.
    assert_eq!(held(&host_a), Some(first.clone()));
    assert_eq!(answer(&both, &answered).await, ["m-b"]);

    // m-a wakes: its old fence is stale, it learns who answers, and it sends nothing.
    link_a.cut.store(false, Ordering::SeqCst);
    assert_eq!(
        gate(&host_a, &link_a, "m-a").await.map(|_| ()),
        Err(BrainRefusal::Stale {
            holder: Some("m-b".into())
        })
    );
    assert_eq!(held(&host_a), None);
    assert_eq!(answer(&both, &answered).await, ["m-b"]);
    // As the main bot's machine it asks for the brain back; the stand-in keeps answering until
    // its lease runs out, and is not extended any more.
    let t2 = t1 + 1_000;
    shared.now.store(t2, Ordering::SeqCst);
    assert_eq!(
        tick(&host_a, &link_a, &a, t2).await.unwrap(),
        MainRoute::AskBack {
            holder: "m-b".into()
        }
    );
    assert_eq!(shared.lease().hand_back_to.as_deref(), Some("m-a"));
    let t3 = t2 + 4_000;
    shared.now.store(t3, Ordering::SeqCst);
    tick(&host_b, &link_b, &b, t3).await.unwrap();
    assert_eq!(shared.lease().expires_at_ms, stand_in.expires_at_ms);
    assert_eq!(answer(&both, &answered).await, ["m-b"]);

    // Within the margin of its end the stand-in no longer answers either: nobody does, briefly.
    let t4 = stand_in.expires_at_ms - BRAIN_CHECK_MARGIN_MS;
    shared.now.store(t4, Ordering::SeqCst);
    assert!(answer(&both, &answered).await.is_empty());
    // Then m-a takes it back with the next seq, after its own one-ttl wait (reserved for it); the
    // stand-in is fenced.
    let t5 = stand_in.expires_at_ms;
    shared.now.store(t5, Ordering::SeqCst);
    assert!(matches!(
        tick(&host_a, &link_a, &a, t5).await.unwrap(),
        MainRoute::TakeOver { .. }
    ));
    assert_eq!(held(&host_a), None);
    assert!(answer(&both, &answered).await.is_empty());
    let t6 = t5 + BRAIN_TTL_MS;
    shared.now.store(t6, Ordering::SeqCst);
    tick(&host_a, &link_a, &a, t6).await.unwrap();
    assert_eq!(held(&host_a).unwrap().lease_seq, stand_in.lease_seq + 1);
    assert_eq!(answer(&both, &answered).await, ["m-a"]);
    assert_eq!(held(&host_b), None, "the stand-in's stale fence is dropped");
    // Nine requests: five answered once each, four (takeover waits, the stand-in's last margin)
    // by nobody; never two answers for one request.
    assert_eq!(answered.load(Ordering::SeqCst), 5);
    host_a.shutdown().await;
    host_b.shutdown().await;
}

/// ③ The holder cut off from the quorum sends nothing, although its lease has time left.
#[tokio::test]
async fn without_a_quorum_the_holder_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    tick(&host, &link, &desktop("m-a", 1), T0).await.unwrap();
    assert!(gate(&host, &link, "m-a").await.is_ok());
    link.cut.store(true, Ordering::SeqCst);
    let refused = gate(&host, &link, "m-a").await.unwrap_err();
    assert!(
        matches!(refused, BrainRefusal::Unconfirmed(_)),
        "{refused:?}"
    );
    assert!(refused.to_string().starts_with("not sent:"));
    // The keeper cannot renew either; it keeps what it held, the gate still decides.
    assert!(
        tick(&host, &link, &desktop("m-a", 1), T0 + 5_000)
            .await
            .is_err()
    );
    assert!(gate(&host, &link, "m-a").await.is_err());
    host.shutdown().await;
}

/// ④ A worker's keeper never asks for the brain, whatever the record shows.
#[tokio::test]
async fn a_worker_never_asks_for_the_brain() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    let worker = BrainCtx {
        machine: "cc-1".into(),
        node: 7,
        role: PoolRole::Worker,
    };
    assert!(matches!(
        tick(&host, &link, &worker, T0).await.unwrap(),
        MainRoute::Unavailable(_)
    ));
    tick(&host, &Link::new(&shared), &desktop("m-a", 1), T0)
        .await
        .unwrap();
    let asked = shared.acquires.load(Ordering::SeqCst);
    assert!(matches!(
        tick(&host, &link, &worker, T0 + BRAIN_TTL_MS + 1)
            .await
            .unwrap(),
        MainRoute::Unavailable(_)
    ));
    assert_eq!(shared.acquires.load(Ordering::SeqCst), asked, "no acquire");
    // A worker that holds the Pool's main bot (W2-Pool-1 keeps it there) still answers for it.
    let mut j = JoinJournal {
        role: PoolRole::Worker,
        ..Default::default()
    };
    assert_eq!(brain_role(&j), PoolRole::Worker);
    j.local_main = LocalMain::Kept;
    assert_eq!(brain_role(&j), PoolRole::Desktop);
    host.shutdown().await;
}

/// ⑤ With the switch off the main bot is never gated, even with a Pool journal and no record;
/// on, outside a Pool nothing changes, and in a Pool without a running record it is refused.
#[tokio::test]
async fn the_switch_off_gates_nothing_and_on_it_fails_closed_without_a_record() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            main: Some(MainRef {
                bot_id: main.bot_id.to_string(),
                machine: "m-a".into(),
            }),
            local_main: LocalMain::Kept,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!host.bot_services().pool_on.load(Ordering::Relaxed));
    assert_eq!(output_allowed(&host, &thread).await, Ok(()));
    assert_eq!(crate::bot::output_allowed(&host, &thread).await, Ok(()));
    assert_eq!(output_still_valid(&host, &thread), Ok(()));

    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    assert!(matches!(
        output_allowed(&host, &thread).await,
        Err(BrainRefusal::Unconfirmed(_))
    ));
    // A member bot is not the main bot: never gated.
    let member = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "create-ops".into(),
            name: "Ops".into(),
            purpose: "Test".into(),
            face: goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "#225588".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            model_selection: goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            },
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .unwrap();
    let member = host.bot(&member.bot_id.unwrap()).unwrap();
    assert_eq!(
        output_allowed(&host, &member.session_thread_id).await,
        Ok(())
    );
    // Enrolled before the claim's answer was saved (a run cut off there): in a Pool, refused.
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(matches!(
        output_allowed(&host, &thread).await,
        Err(BrainRefusal::Unconfirmed(_))
    ));
    assert!(output_still_valid(&host, &thread).is_err());
    // Not in a Pool (never enrolled, no record running): not gated.
    write_journal(dir.path(), &JoinJournal::default()).unwrap();
    assert_eq!(output_allowed(&host, &thread).await, Ok(()));
    assert_eq!(output_still_valid(&host, &thread), Ok(()));
    host.shutdown().await;
}

/// A machine whose clock runs ahead of the record's by more than the bound neither takes the
/// brain nor gets a live answer; back in line, it does.
#[tokio::test]
async fn a_machine_with_a_wrong_clock_neither_takes_the_brain_nor_answers() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    link.ahead.store(MAX_BRAIN_SKEW_MS + 1, Ordering::SeqCst);
    let err = tick(&host, &link, &desktop("m-a", 1), T0)
        .await
        .unwrap_err();
    assert!(err.contains("clock"), "{err}");
    assert_eq!(held(&host), None);
    link.ahead.store(0, Ordering::SeqCst);
    tick(&host, &link, &desktop("m-a", 1), T0).await.unwrap();
    assert!(gate(&host, &link, "m-a").await.is_ok());
    link.ahead.store(MAX_BRAIN_SKEW_MS + 1, Ordering::SeqCst);
    assert!(matches!(
        gate(&host, &link, "m-a").await,
        Err(BrainRefusal::Stale { .. })
    ));
    host.shutdown().await;
}

/// A live answer is good for the time the lease had left minus the margin, from before the check
/// was sent, on both clocks; a machine that paused or slept past it writes nothing.
#[tokio::test]
async fn a_write_after_its_permit_ran_out_is_refused() {
    let lease = PoolBrainLease {
        holder_machine: "m-a".into(),
        holder_node: 1,
        lease_seq: 1,
        fence: 7,
        ttl_ms: BRAIN_TTL_MS,
        acquired_at_ms: 0,
        expires_at_ms: 20_000,
        hand_back_to: None,
        pending_takeover: None,
    };
    let answer = BrainFence {
        live: true,
        lease: Some(lease.clone()),
        checked_at_ms: 10_000,
    };
    let sent = Instant::now();
    let p = permit_of(&answer, sent, 1_000_000).unwrap();
    // 20_000 - 10_000 - margin.
    let left = 10_000 - BRAIN_CHECK_MARGIN_MS;
    assert_eq!(p.until, sent + Duration::from_millis(left));
    assert_eq!(p.until_wall_ms, 1_000_000 + left);
    assert!(p.valid_at(sent, 1_000_000 + left - 1));
    // Slept: the monotonic clock stood still, the wall clock did not.
    assert!(!p.valid_at(sent, 1_000_000 + left));
    // Paused (or the wall clock stepped back): the monotonic clock ran out.
    assert!(!p.valid_at(sent + Duration::from_millis(left), 0));
    // A dead answer, or one with no time past the margin, gives no permit.
    assert_eq!(
        permit_of(
            &BrainFence {
                live: false,
                ..answer.clone()
            },
            sent,
            0
        ),
        None
    );
    assert_eq!(
        permit_of(
            &BrainFence {
                checked_at_ms: 16_000,
                ..answer.clone()
            },
            sent,
            0
        ),
        None
    );

    // On the host: the write is refused once the permit its fence check gave has ended.
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() + 60_000,
            fence: 1,
        })),
    );
    assert_eq!(output_still_valid(&host, &thread), Ok(()));
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() - 1,
            fence: 1,
        })),
    );
    assert_eq!(
        output_still_valid(&host, &thread),
        Err(BrainRefusal::Expired)
    );
    // No check preceded it (or the check was refused): a machine outside every Pool is not gated,
    // as its gate decides; in a Pool the write is refused.
    set_permit(&host, &thread, None);
    assert_eq!(output_still_valid(&host, &thread), Ok(()));
    enroll(dir.path());
    assert!(matches!(
        output_still_valid(&host, &thread),
        Err(BrainRefusal::Unconfirmed(_))
    ));
    host.shutdown().await;
}

#[test]
fn routing_follows_the_live_lease_and_the_primary() {
    let lease = |holder: &str, expires_at_ms, hand_back_to: Option<&str>| PoolBrainLease {
        holder_machine: holder.into(),
        holder_node: 1,
        lease_seq: 4,
        fence: 40,
        ttl_ms: BRAIN_TTL_MS,
        acquired_at_ms: 0,
        expires_at_ms,
        hand_back_to: hand_back_to.map(str::to_owned),
        pending_takeover: None,
    };
    let view = |l: Option<PoolBrainLease>, primary: Option<&str>| BrainView {
        lease: l,
        primary: primary.map(str::to_owned),
    };
    let d = PoolRole::Desktop;
    // Held here.
    let v = view(Some(lease("m-a", 100, None)), Some("m-a"));
    assert_eq!(
        route_main_request(&v, "m-a", d, 50),
        MainRoute::Here { fence: 40 }
    );
    // Held elsewhere, this machine not the primary.
    assert_eq!(
        route_main_request(&v, "m-b", d, 50),
        MainRoute::There {
            machine: "m-a".into(),
            until_ms: 100
        }
    );
    // Lapsed: any desktop takes over; a worker cannot.
    assert_eq!(
        route_main_request(&v, "m-b", d, 100),
        MainRoute::TakeOver {
            lapsed: Some("m-a".into())
        }
    );
    match route_main_request(&v, "cc-1", PoolRole::Worker, 100) {
        MainRoute::Unavailable(n) => {
            assert_eq!(n.sleeping_machine.as_deref(), Some("m-a"));
            assert_eq!(n.answered_by, None);
        }
        other => panic!("{other:?}"),
    }
    // The primary, awake while a stand-in holds it, asks back once.
    let v = view(Some(lease("m-b", 100, None)), Some("m-a"));
    assert_eq!(
        route_main_request(&v, "m-a", d, 50),
        MainRoute::AskBack {
            holder: "m-b".into()
        }
    );
    let v = view(Some(lease("m-b", 100, Some("m-a"))), Some("m-a"));
    assert!(matches!(
        route_main_request(&v, "m-a", d, 50),
        MainRoute::There { .. }
    ));
    // Nobody ever held it.
    assert_eq!(
        route_main_request(&view(None, None), "m-a", d, 0),
        MainRoute::TakeOver { lapsed: None }
    );
}

#[test]
fn a_request_needing_a_sleeping_machine_gets_a_notice_naming_it() {
    let lease = PoolBrainLease {
        holder_machine: "m-b".into(),
        holder_node: 2,
        lease_seq: 2,
        fence: 9,
        ttl_ms: BRAIN_TTL_MS,
        acquired_at_ms: 0,
        expires_at_ms: 100,
        hand_back_to: None,
        pending_takeover: None,
    };
    let v = BrainView {
        lease: Some(lease),
        primary: Some("m-home".into()),
    };
    // m-home (the primary) does not hold the brain: asleep. m-b answers meanwhile.
    assert!(brain_asleep(&v, "m-home", 50));
    let n = failover_notice(
        &v,
        "m-b",
        "m-home",
        &[LocalNeed::Files, LocalNeed::Browser],
        50,
    )
    .unwrap();
    assert_eq!(n.sleeping_machine.as_deref(), Some("m-home"));
    assert_eq!(n.answered_by.as_deref(), Some("m-b"));
    assert_eq!(n.needs, [LocalNeed::Files, LocalNeed::Browser]);
    assert!(n.text.contains("m-home is asleep or offline"), "{}", n.text);
    assert!(n.text.contains("files, browser"), "{}", n.text);
    assert!(
        n.text.contains("m-b answers for the main bot"),
        "{}",
        n.text
    );
    let wire = serde_json::to_value(&n).unwrap();
    assert_eq!(wire["sleepingMachine"], "m-home");
    assert_eq!(wire["needs"][1], "browser");
    // Nothing machine-local, or the machine is this one, or it is awake: no notice.
    assert_eq!(failover_notice(&v, "m-b", "m-home", &[], 50), None);
    assert_eq!(
        failover_notice(&v, "m-home", "m-home", &[LocalNeed::Login], 50),
        None
    );
    assert_eq!(
        failover_notice(&v, "m-home", "m-b", &[LocalNeed::Login], 50),
        None
    );
    // The primary asked for it back: awake.
    let mut back = v.clone();
    back.lease.as_mut().unwrap().hand_back_to = Some("m-home".into());
    assert!(!brain_asleep(&back, "m-home", 50));
    // A lapsed holder that is not the primary is asleep too.
    let lapsed = BrainView {
        primary: None,
        ..v.clone()
    };
    assert!(brain_asleep(&lapsed, "m-b", 100));
    assert!(!brain_asleep(&lapsed, "m-c", 100));
}

async fn eventually(what: &str, f: impl AsyncFn() -> bool) {
    let start = Instant::now();
    while !f().await {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The live path on a real control node: the join claims the main bot, the keeper takes the
/// brain, and the main bot's MCP writes (`user.send`) go out only under its confirmed fence: a
/// fence the record no longer has refuses the write and nothing reaches the thread.
#[tokio::test]
async fn the_main_bot_replies_only_under_the_fence_the_record_confirms() {
    use crate::api::McpHost;
    let dir = tempfile::tempdir().unwrap();
    let host = open_host_with(
        dir.path(),
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m-solo".into(),
        ),
    )
    .await
    .unwrap();
    assert!(host.mesh_state().control_plane().set(cp.clone()).is_ok());
    // The Pool on, the join run here (no background keeper races the test's own ticks).
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    let node = cp.node().unwrap();
    let join = pool::JoinCtx {
        machine: "m-solo".into(),
        node: node.id(),
        label: "solo".into(),
        pooled: false,
    };
    eventually("the join kept the main bot", async || {
        pool::reconcile(&host, &pool::NodeRecord(node.clone()), &join)
            .await
            .is_ok_and(|r| r.local_main == LocalMain::Kept)
    })
    .await;
    let me = BrainCtx {
        machine: "m-solo".into(),
        node: node.id(),
        role: PoolRole::Desktop,
    };
    keep_once(
        &host,
        &NodeBrain(node.clone()),
        &me,
        now_ms(),
        &Instant::now,
    )
    .await
    .unwrap();
    let held_now = held(&host).expect("this machine holds the brain");
    assert_eq!(
        node.read(|s| s.pool.brain_lease.clone())
            .await
            .unwrap()
            .fence,
        held_now.fence
    );

    // A run of the main bot, kept open.
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "hello".into(),
        thread_id: thread.clone(),
        text: "hello".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    let run = {
        let start = Instant::now();
        loop {
            if let Some(run) = host.runtime_of(&thread).and_then(|rt| rt.active_run) {
                break run;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no run");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let caller = crate::api::Caller {
        thread_id: thread.clone(),
        kind: ThreadKind::Bot,
        run_id: run,
        process_generation: 1,
    };
    let send = |text: &str| crate::api::UserSendArgs {
        kind: NotifyKind::Ack,
        text: text.into(),
    };
    let sent_texts = || {
        host.store()
            .read_after(&thread, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                goat2_contracts::LogEvent::UserNotified(n) => Some(n.text),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // A fence the record does not have (as after a stand-in took over): refused, nothing sent.
    set_held(
        &host,
        Some(HeldBrain {
            fence: held_now.fence + 1_000,
            ..held_now.clone()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let doorbell = crate::push::doorbell::Doorbell::spawn(
        crate::push::config::PushRelayConfig {
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            account_override: None,
            suppress_window: Duration::ZERO,
            seal_v1_enabled: true,
        },
        Arc::new(crate::push::doorbell::PenCredentials {
            pen_home: dir.path().join("pen"),
            account_override: None,
        }),
        Arc::new(host.doorbell_gate()),
        crate::core::presence::system_probe(),
    )
    .expect("push HTTP client");
    doorbell.ring(crate::push::doorbell::DoorbellEvent::new(
        crate::push::sign::PushKind::NeedsYou,
        thread.clone(),
        None,
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while doorbell.stats().skipped_gate != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
    // Reinstall the stale fence for the independent MCP assertion below.
    set_held(
        &host,
        Some(HeldBrain {
            fence: held_now.fence + 1_000,
            ..held_now.clone()
        }),
    );
    let refused = host.mcp().user_send(&caller, send("stale")).await;
    let text = serde_json::to_string(&refused).unwrap();
    assert!(text.contains("brain_fenced"), "{text}");
    assert!(!sent_texts().contains(&"stale".to_owned()));
    assert_eq!(held(&host), None);

    // The keeper renews; the reply goes out under the confirmed fence.
    keep_once(
        &host,
        &NodeBrain(node.clone()),
        &me,
        now_ms(),
        &Instant::now,
    )
    .await
    .unwrap();
    for control in ["**NO_REPLY**", ":mark[NO_REPLY]{rank=1}"] {
        let silent = host.mcp().user_send(&caller, send(control)).await;
        assert!(matches!(silent, crate::api::SurfaceResult::Error { .. }));
        assert!(!sent_texts().contains(&control.to_owned()));
    }
    let ok = host.mcp().user_send(&caller, send("fenced")).await;
    let text = serde_json::to_string(&ok).unwrap();
    assert!(text.contains("\"sent\":true"), "{text}");
    assert!(sent_texts().contains(&"fenced".to_owned()));

    // The journal is lost: the record still holds the Pool, so the main bot is refused.
    std::fs::remove_file(pool::journal_path(dir.path())).unwrap();
    let refused = host
        .mcp()
        .user_send(
            &caller,
            crate::api::UserSendArgs {
                kind: NotifyKind::Result,
                text: "journal lost".into(),
            },
        )
        .await;
    let text = serde_json::to_string(&refused).unwrap();
    assert!(text.contains("brain_fenced"), "{text}");
    assert!(!sent_texts().contains(&"journal lost".to_owned()));
    host.shutdown().await;
    cp.shutdown().await;
}

/// R2: the journal is lost and the control record this machine is configured into is not running
/// (stopped here; failed or superseded alike): membership cannot be read, so the main bot is
/// refused. With no control record at all it stays standalone.
#[tokio::test]
async fn a_lost_journal_with_a_record_that_is_not_running_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    let thread = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap()
        .session_thread_id;
    assert_eq!(
        output_allowed(&host, &thread).await,
        Ok(()),
        "no record: standalone"
    );
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m-solo".into(),
        ),
    )
    .await
    .unwrap();
    assert!(host.mesh_state().control_plane().set(cp.clone()).is_ok());
    cp.shutdown().await;
    assert!(!cp.is_active());
    assert!(!pool::journal_path(dir.path()).exists());
    assert!(matches!(
        output_allowed(&host, &thread).await,
        Err(BrainRefusal::Unconfirmed(_))
    ));
    assert!(output_still_valid(&host, &thread).is_err());
    host.shutdown().await;
}

/// Final check P1: the takeover wait runs on the requester's monotonic clock. Record and wall
/// clocks jumping ahead (twice, here) do not shorten it; the monotonic clock moving one ttl does.
#[tokio::test]
async fn a_takeover_waits_on_the_monotonic_clock_however_far_the_wall_clock_jumps() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    keep_once(&host, &Link::new(&shared), &desktop("m-a", 1), T0, &|| {
        mono_at(T0)
    })
    .await
    .unwrap();
    let link_b = Link::new(&shared);
    let b = desktop("m-b", 2);
    let frozen = mono_at(T0 + 1);
    // The lease lapsed on a clock that jumped; m-b asks: pending.
    for jump in [60_000, 75_000 + BRAIN_TTL_MS, 200_000] {
        let t = T0 + jump;
        shared.now.store(t, Ordering::SeqCst);
        keep_once(&host, &link_b, &b, t, &move || frozen)
            .await
            .unwrap();
        assert_eq!(
            held(&host),
            None,
            "jump {jump}: no takeover without waiting"
        );
        assert_eq!(shared.lease().holder_machine, "m-a");
    }
    // One ttl later on the monotonic clock: taken over.
    let t = T0 + 200_001;
    shared.now.store(t, Ordering::SeqCst);
    let later = frozen + Duration::from_millis(BRAIN_TTL_MS);
    keep_once(&host, &link_b, &b, t, &move || later)
        .await
        .unwrap();
    assert_eq!(held(&host).unwrap().machine, "m-b");
    host.shutdown().await;
}

/// S5c-C1b: a reply of the Pool's main bot on another model (a one-reply override) is sent only
/// under a fence the record confirms. Without the brain nothing reaches the engine and the input
/// waits for a resend; once this machine holds the brain the resent override runs on its model.
#[tokio::test]
async fn an_override_reply_of_the_main_bot_waits_for_the_brain_fence() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(goat2_host_bot::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        fake.clone(),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let own = host.store().card(&thread).unwrap().engine.model_selection;
    let models: Vec<goat2_contracts::ServerProviderModel> = [own.model.as_str(), "gpt-override"]
        .iter()
        .map(|slug| {
            serde_json::from_value(serde_json::json!({
                "slug": slug, "name": slug, "isCustom": false, "capabilities": null
            }))
            .unwrap()
        })
        .collect();
    fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1.0", "status": "ready",
        "auth": { "status": "authenticated" }, "models": models,
        "checkedAt": "2026-12-05T00:00:00Z"
    }))
    .unwrap()));
    host.command(
        serde_json::from_value(serde_json::json!({
            "type": "refresh_providers", "reqId": "r", "clientRequestId": "rp"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    eventually("the catalog lists the override model", async || {
        host.provider_registry().current().is_some_and(|list| {
            list.iter().any(|e| {
                e.instance_id == own.instance_id
                    && e.probe.models.iter().any(|m| m.slug == "gpt-override")
            })
        })
    })
    .await;
    crate::bot::model_policy::set_enabled(&host, true);

    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir.path().to_path_buf(),
            "m-solo".into(),
        ),
    )
    .await
    .unwrap();
    assert!(host.mesh_state().control_plane().set(cp.clone()).is_ok());
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    let node = cp.node().unwrap();
    let join = pool::JoinCtx {
        machine: "m-solo".into(),
        node: node.id(),
        label: "solo".into(),
        pooled: false,
    };
    eventually("the join kept the main bot", async || {
        pool::reconcile(&host, &pool::NodeRecord(node.clone()), &join)
            .await
            .is_ok_and(|r| r.local_main == LocalMain::Kept)
    })
    .await;
    assert!(held(&host).is_none(), "no brain yet");

    let model_override = goat2_contracts::ReplyModelOverride {
        selection: goat2_contracts::ModelSelection {
            instance_id: own.instance_id.clone(),
            model: "gpt-override".into(),
            options: None,
        },
        consent: None,
    };
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "fenced-override".into(),
        thread_id: thread.clone(),
        text: "hello".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: Some(Box::new(model_override)),
        quoted_message: None,
    })
    .await
    .unwrap();
    let finished = || {
        host.store()
            .read_after(&thread, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                goat2_contracts::LogEvent::RunFinished(f) => Some(f),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let turns = || {
        fake.calls()
            .into_iter()
            .filter_map(|c| match c {
                crate::engine::fake::FakeCall::Turn {
                    thread_id, model, ..
                } if thread_id == thread => Some(model),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    eventually("the fenced run ended", async || !finished().is_empty()).await;
    let run = finished().remove(0);
    assert_eq!(run.outcome, goat2_contracts::RunOutcome::Failed);
    assert!(
        run.reason
            .as_deref()
            .is_some_and(|r| r.starts_with("not sent")),
        "{run:?}"
    );
    assert!(turns().is_empty(), "nothing reached the engine");

    // This machine takes the brain; the person resends: the override runs on its model.
    keep_once(
        &host,
        &NodeBrain(node.clone()),
        &desktop("m-solo", node.id()),
        now_ms(),
        &Instant::now,
    )
    .await
    .unwrap();
    assert!(held(&host).is_some());
    host.command(
        serde_json::from_value(serde_json::json!({
            "type": "resolve_request", "reqId": "rr", "clientRequestId": "rr",
            "threadId": thread, "requestId": format!("resend:{}", run.run_id), "outcome": "resend"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    eventually("the resent override ran", async || !turns().is_empty()).await;
    assert_eq!(turns(), ["gpt-override"]);
    host.shutdown().await;
}

/// C4: the main bot answers on its channel conversations too (a `kind: bot` thread whose parent is
/// its session thread and whose `botId` is its own), so those are gated like its session thread;
/// the same shape naming another bot is not. The host's router hook refuses a gated bot run and
/// passes everything else.
#[tokio::test]
async fn the_main_bots_channel_conversations_are_gated_like_its_session_thread() {
    use crate::api::McpHost;
    use goat2_contracts::{BotId, ItemId, ParentRef, RunId};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    // Enrolled with no record running: a gated write is refused.
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some("m-a".into()),
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    let conversation = |id: &str, bot_id: BotId| {
        crate::core::commands::create_thread(
            &host,
            Some(ThreadId::new(id)),
            crate::core::commands::NewThread {
                kind: ThreadKind::Bot,
                title: "Slack: hi".into(),
                bot_id: Some(bot_id),
                parent: Some(ParentRef {
                    thread_id: main.session_thread_id.clone(),
                    by_item_id: ItemId::new(format!("slack-{id}")),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                engine: crate::core::commands::engine_config(
                    &main.default_model_selection,
                    goat2_contracts::RuntimeMode::FullAccess,
                    dir.path().display().to_string(),
                ),
                project_id: None,
            },
        )
        .unwrap()
        .id
    };
    let slack = conversation("thr_slack_main", main.bot_id.clone());
    let forged = conversation("thr_slack_forged", BotId::new("another-bot"));
    assert_eq!(
        main_bot_of(&host, &slack).map(|b| b.bot_id),
        Some(main.bot_id.clone())
    );
    assert_eq!(main_bot_of(&host, &forged), None);

    let caller = |thread: &ThreadId, kind: ThreadKind| crate::api::Caller {
        thread_id: thread.clone(),
        run_id: RunId::new("run"),
        process_generation: 1,
        kind,
    };
    let fenced = |r: Result<(), crate::api::SurfaceResult>| match r {
        Err(crate::api::SurfaceResult::Error { error }) => error.reason == "brain_fenced",
        _ => false,
    };
    // The Pool off: nothing is gated, on any thread.
    for thread in [&main.session_thread_id, &slack] {
        assert_eq!(output_allowed(&host, thread).await, Ok(()));
        assert!(
            host.mcp()
                .brain_fence(&caller(thread, ThreadKind::Bot), "user.send")
                .await
                .is_ok()
        );
    }
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    for thread in [&main.session_thread_id, &slack] {
        assert!(matches!(
            output_allowed(&host, thread).await,
            Err(BrainRefusal::Unconfirmed(_))
        ));
        assert!(fenced(
            host.mcp()
                .brain_fence(&caller(thread, ThreadKind::Bot), "memory.remember")
                .await
        ));
        assert!(output_still_valid(&host, thread).is_err());
    }
    assert_eq!(output_allowed(&host, &forged).await, Ok(()));
    assert!(
        host.mcp()
            .brain_fence(&caller(&forged, ThreadKind::Bot), "user.send")
            .await
            .is_ok()
    );
    // A caller that is not a bot run never asks the brain.
    assert!(
        host.mcp()
            .brain_fence(
                &caller(&main.session_thread_id, ThreadKind::User),
                "user.send"
            )
            .await
            .is_ok()
    );
    host.shutdown().await;
}

/// C4: the fence an agent write to another machine carries is the held lease, and only while the
/// permit its write fence recorded is still good under that same fence; outside a Pool, for
/// another thread or with the Pool off it carries none.
#[tokio::test]
async fn a_dispatch_carries_the_held_fence_only_while_its_permit_is_good() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let good = |fence| {
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() + 60_000,
            fence,
        }))
    };
    let lease = HeldBrain {
        machine: "m-a".into(),
        lease_seq: 1,
        fence: 7,
        expires_at_ms: now_ms() + 15_000,
    };
    set_held(&host, Some(lease.clone()));
    set_permit(&host, &thread, good(7));
    // The Pool off: no fence, whatever is held.
    assert_eq!(dispatch_fence(&host, &thread), Ok(None));

    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    assert_eq!(
        dispatch_fence(&host, &thread),
        Ok(Some(PeerBrainFence {
            bot_id: main.bot_id.to_string(),
            machine: "m-a".into(),
            fence: 7,
        }))
    );
    assert_eq!(
        reusable_permit(&host, &thread, "m-a").map(|p| p.fence),
        Some(7)
    );
    assert_eq!(reusable_permit(&host, &thread, "m-b"), None);
    // Another thread (not the main bot's): not gated.
    assert_eq!(dispatch_fence(&host, &ThreadId::new("thr_other")), Ok(None));
    // Not in a Pool (the write fence passed it ungated).
    set_permit(&host, &thread, Some(None));
    assert_eq!(dispatch_fence(&host, &thread), Ok(None));
    // The permit ran out.
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: now_ms() - 1,
            fence: 7,
        })),
    );
    assert_eq!(dispatch_fence(&host, &thread), Err(BrainRefusal::Expired));
    assert_eq!(reusable_permit(&host, &thread, "m-a"), None);
    // The permit is for a fence this machine no longer holds (another grant since).
    set_permit(&host, &thread, good(6));
    assert_eq!(
        dispatch_fence(&host, &thread),
        Err(BrainRefusal::Stale { holder: None })
    );
    assert_eq!(reusable_permit(&host, &thread, "m-a"), None);
    set_held(&host, None);
    set_permit(&host, &thread, good(7));
    assert_eq!(
        dispatch_fence(&host, &thread),
        Err(BrainRefusal::Stale { holder: None })
    );
    // No write fence preceded it: not gated outside every Pool, refused in a Pool.
    set_permit(&host, &thread, None);
    assert_eq!(dispatch_fence(&host, &thread), Ok(None));
    enroll(dir.path());
    assert!(matches!(
        dispatch_fence(&host, &thread),
        Err(BrainRefusal::Unconfirmed(_))
    ));
    host.shutdown().await;
}

/// C4: the receiver confirms a fence only as the live lease of the Pen-proved sender with the
/// margin to spare, by a quorum check now; a fence naming another machine, the Pool off there, no
/// record, no quorum, a stale fence and a lease about to end are refused.
#[tokio::test]
async fn the_receivers_check_needs_the_senders_live_lease_with_the_margin() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    let a = desktop("m-a", 1);
    tick(&host, &link, &a, T0).await.unwrap();
    let lease = shared.lease();
    let claim = |machine: &str, fence: u64| PeerBrainFence {
        bot_id: "goat".into(),
        machine: machine.into(),
        fence,
    };
    let ok = claim("m-a", lease.fence);
    assert_eq!(
        verify_fence_with(Some(&link), true, "m-a", &ok)
            .await
            .map(|_| ()),
        Ok(())
    );
    assert_eq!(
        verify_fence_with(Some(&link), true, "m-b", &ok).await,
        Err(PeerFenceRefusal::Mismatch {
            claimed: "m-a".into()
        })
    );
    assert_eq!(
        verify_fence_with(Some(&link), false, "m-a", &ok).await,
        Err(PeerFenceRefusal::PoolOff)
    );
    assert!(matches!(
        verify_fence_with(None::<&Link>, true, "m-a", &ok).await,
        Err(PeerFenceRefusal::Unverified(_))
    ));
    assert_eq!(
        verify_fence_with(Some(&link), true, "m-a", &claim("m-a", lease.fence + 1)).await,
        Err(PeerFenceRefusal::Fenced {
            holder: Some("m-a".into())
        })
    );
    link.cut.store(true, Ordering::SeqCst);
    assert!(matches!(
        verify_fence_with(Some(&link), true, "m-a", &ok).await,
        Err(PeerFenceRefusal::Unverified(_))
    ));
    link.cut.store(false, Ordering::SeqCst);
    // Within the margin of the lease's end: refused (the sender's lease may lapse mid-write).
    shared.now.store(
        lease.expires_at_ms - BRAIN_CHECK_MARGIN_MS,
        Ordering::SeqCst,
    );
    assert_eq!(
        verify_fence_with(Some(&link), true, "m-a", &ok).await,
        Err(PeerFenceRefusal::Fenced { holder: None })
    );
    host.shutdown().await;
}

/// A record whose fence answers reach this machine `delay` late (it paused or slept meanwhile).
struct Slow<'a> {
    inner: &'a Link,
    delay: Duration,
}

impl BrainRecord for Slow<'_> {
    async fn view(&self) -> BrainView {
        self.inner.view().await
    }

    async fn acquire(
        &self,
        machine: &str,
        node: u64,
        ttl_ms: u64,
        waited_ms: u64,
    ) -> Result<Response, String> {
        self.inner.acquire(machine, node, ttl_ms, waited_ms).await
    }

    async fn check(
        &self,
        machine: &str,
        fence: u64,
        margin_ms: u64,
    ) -> Result<BrainFence, FenceCheckError> {
        let answer = self.inner.check(machine, fence, margin_ms).await;
        tokio::time::sleep(self.delay).await;
        answer
    }
}

/// Review R1 P1: a live answer that reaches the machine after the time it allows confirms
/// nothing, on the holder's own gate and on a receiver's check: by then another machine may hold
/// the brain. The same answer on time confirms.
#[tokio::test]
async fn a_live_answer_that_arrives_after_its_permit_confirms_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let shared = main_on_a();
    let link = Link::new(&shared);
    tick(&host, &link, &desktop("m-a", 1), T0).await.unwrap();
    let lease = shared.lease();
    // Live with 2 s past the margin: the permit lasts 2 s from the ask (room for a loaded
    // machine on time; the late answer comes 2.5 s after the ask).
    shared.now.store(
        lease.expires_at_ms - BRAIN_CHECK_MARGIN_MS - 2_000,
        Ordering::SeqCst,
    );
    let claim = PeerBrainFence {
        bot_id: "goat".into(),
        machine: "m-a".into(),
        fence: lease.fence,
    };
    let on_time = Slow {
        inner: &link,
        delay: Duration::ZERO,
    };
    assert!(gate(&host, &on_time, "m-a").await.is_ok());
    assert_eq!(
        verify_fence_with(Some(&on_time), true, "m-a", &claim)
            .await
            .map(|_| ()),
        Ok(())
    );
    let late = Slow {
        inner: &link,
        delay: Duration::from_millis(2_500),
    };
    assert_eq!(gate(&host, &late, "m-a").await, Err(BrainRefusal::Expired));
    assert!(matches!(
        verify_fence_with(Some(&late), true, "m-a", &claim).await,
        Err(PeerFenceRefusal::Unverified(_))
    ));
    host.shutdown().await;
}

/// Review R1/R2 P1: a write after a wait (a screen cell, a terminal write) runs under the absolute
/// end of the permit its gate confirmed: the permit itself while it is good; nothing when not
/// gated; refused once it is gone.
#[tokio::test]
async fn a_gated_write_gets_the_permit_its_gate_confirmed_as_its_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let permit = BrainPermit {
        until: Instant::now() + Duration::from_secs(4),
        until_wall_ms: now_ms() + 2_000,
        fence: 7,
    };
    set_permit(&host, &thread, Some(Some(permit)));
    // The Pool off: not gated.
    assert_eq!(output_permit(&host, &thread), Ok(None));
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    assert_eq!(output_permit(&host, &thread), Ok(Some(permit)));
    set_permit(&host, &thread, Some(None));
    assert_eq!(output_permit(&host, &thread), Ok(None));
    set_permit(
        &host,
        &thread,
        Some(Some(BrainPermit {
            until_wall_ms: now_ms() - 1,
            ..permit
        })),
    );
    assert_eq!(output_permit(&host, &thread), Err(BrainRefusal::Expired));
    set_permit(&host, &thread, None);
    // No gate preceded it: not gated outside every Pool, refused in a Pool.
    assert_eq!(output_permit(&host, &thread), Ok(None));
    enroll(dir.path());
    assert!(matches!(
        output_permit(&host, &thread),
        Err(BrainRefusal::Unconfirmed(_))
    ));
    assert_eq!(output_permit(&host, &ThreadId::new("thr_other")), Ok(None));

    // A handler that waited past its call's deadline is refused right before its write.
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    assert!(call_deadline_refusal().is_none(), "not gated: no deadline");
    let open = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: now_ms() + 60_000,
    };
    CALL_BRAIN_DEADLINE
        .scope(open, async { assert!(call_deadline_refusal().is_none()) })
        .await;
    let passed = BrainDeadline {
        until_wall_ms: now_ms() - 1,
        ..open
    };
    CALL_BRAIN_DEADLINE
        .scope(passed, async {
            let refused = call_deadline_refusal().expect("refused");
            assert!(
                matches!(&refused, crate::api::SurfaceResult::Error { error } if error.reason == "brain_fenced"),
                "{refused:?}"
            );
        })
        .await;
    host.shutdown().await;
}

/// C4 fresh review R2 P1: a thread write sent inside an MCP call of the Pool's main bot carries the
/// call's brain deadline to the thread's actor: taken after it, the write is refused as fenced
/// (nothing done); taken within it, the write runs.
#[tokio::test]
async fn a_thread_takes_a_fenced_write_only_before_its_deadline() {
    use crate::core::actor::Msg;
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    let stop = || {
        crate::core::commands::ask(&host, &thread, |tx| Msg::Stop {
            hold: false,
            fence: None,
            reply: Some(tx),
        })
    };
    let passed = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: now_ms() - 1,
    };
    let refused = CALL_BRAIN_DEADLINE.scope(passed, stop()).await;
    assert!(
        matches!(&refused, Err(r) if r.code == crate::api::Reason::BrainFenced),
        "{refused:?}"
    );
    let open = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: now_ms() + 60_000,
    };
    let done = CALL_BRAIN_DEADLINE.scope(open, stop()).await;
    assert!(done.is_ok(), "{done:?}");
    // Not gated: unchanged.
    assert!(stop().await.is_ok());
    host.shutdown().await;
}

/// Starts a run of the main bot (kept open) and returns its thread and run.
async fn running_main_bot(host: &Host) -> (ThreadId, goat2_contracts::RunId) {
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: format!("run-{}", thread),
        thread_id: thread.clone(),
        text: "hello".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    let start = Instant::now();
    loop {
        if let Some(run) = host.runtime_of(&thread).and_then(|rt| rt.active_run) {
            return (thread, run);
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no run");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// C4 Desk A light check P1/P2: a fenced stop, interrupt or task cancel of the Pool's main bot
/// that waits on the thread's fence until after its brain deadline does nothing and answers
/// fenced (the run keeps running, its screen cell is not cancelled), and leaves nothing behind:
/// a later stop cascade and a later stop outside a gated call still stop the run.
#[tokio::test]
async fn a_fenced_stop_that_waits_past_its_deadline_on_the_thread_fence_does_nothing() {
    use crate::core::actor::Msg;
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host_with(
        dir.path(),
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    )
    .await;
    let (thread, run) = running_main_bot(&host).await;
    for op in ["stop", "interrupt", "cancel"] {
        // The thread fence is held (a write committing) until after the deadline.
        let guard = host.fence_lock(&thread).lock_owned().await;
        let soon = BrainDeadline {
            until: Instant::now() + Duration::from_millis(300),
            until_wall_ms: now_ms() + 60_000,
        };
        let (h, t) = (host.clone(), thread.clone());
        let sent = tokio::spawn(CALL_BRAIN_DEADLINE.scope(soon, async move {
            match op {
                "stop" => crate::core::commands::ask(&h, &t, |tx| Msg::Stop {
                    hold: false,
                    fence: None,
                    reply: Some(tx),
                })
                .await
                .map(|_| ()),
                "interrupt" => crate::core::commands::ask(&h, &t, |tx| Msg::Interrupt {
                    run_id: None,
                    hold: false,
                    reason: None,
                    stopped_by: None,
                    cascade: false,
                    reply: tx,
                })
                .await
                .map(|_| ()),
                _ => crate::core::commands::ask(&h, &t, |tx| Msg::CancelTask {
                    reason: None,
                    stopped_by: None,
                    hold: false,
                    reply: tx,
                })
                .await
                .map(|_| ()),
            }
        }));
        tokio::time::sleep(Duration::from_millis(600)).await;
        drop(guard);
        let answer = sent.await.unwrap();
        assert!(
            matches!(&answer, Err(r) if r.code == crate::api::Reason::BrainFenced),
            "{op}: {answer:?}"
        );
        let rt = host.runtime_of(&thread).unwrap();
        assert_eq!(
            rt.active_run.as_ref(),
            Some(&run),
            "{op}: the run keeps running"
        );
        assert!(!rt.stopping, "{op}: nothing marked it stopping");
    }
    // Nothing left behind: a later cascade (no reply) and stop (outside a gated call) stop it.
    assert!(host.send(&thread, Msg::StopCascade { hold: false }));
    eventually("the cascade stopped the run", async || {
        host.runtime_of(&thread)
            .is_some_and(|rt| rt.stopping || rt.active_run.as_ref() != Some(&run))
    })
    .await;
    host.shutdown().await;
}

/// C4 Desk A light check P2: a cleanup's session stop sent inside a gated call past its brain
/// deadline is refused (the actor drops it, the caller hears not stopped); outside one it stops.
#[tokio::test]
async fn a_cleanup_session_stop_past_its_brain_deadline_is_refused() {
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path()).await;
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let thread = main.session_thread_id.clone();
    assert!(host.actor(&thread).is_some(), "the thread's actor runs");
    let passed = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: now_ms() - 1,
    };
    let refused = CALL_BRAIN_DEADLINE
        .scope(
            passed,
            host.stop_idle_session_for_workspace_generation(&thread, None),
        )
        .await;
    assert_eq!(refused, Err(()));
    assert_eq!(
        host.stop_idle_session_for_workspace_generation(&thread, None)
            .await,
        Ok(())
    );
    host.shutdown().await;
}
