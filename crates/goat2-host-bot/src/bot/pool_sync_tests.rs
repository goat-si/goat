//! Pool replication on real hosts over a shared test record: the brain holder's replica reaches
//! the other desktops, a promoted stand-in answers with the replicated conversation and notes, a
//! stale or fenced primary never overwrites a newer primary's replica, and with the Pool off
//! nothing replicates.

use crate::bot::HostBots as _;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use goat2_contracts::{ClientFrame, InputMode, NotifyKind, ThreadKind, UserNotified};
use goat2_control::node::{BrainFence, FenceCheckError};
use goat2_control::state::{Command, ControlEntry, ControlState, Response};

use super::*;
use crate::api::WsHost;
use crate::bot::pool::{JoinJournal, LocalMain, MainRef, write_journal};
use crate::bot::pool_brain::{BRAIN_TTL_MS, BrainCtx, BrainView, MainRoute, keep_once};
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;

const T0: u64 = 1_000_000;

/// The record every machine shares, with the record clock the test moves.
#[derive(Default)]
struct Shared {
    state: Mutex<(u64, ControlState)>,
    now: AtomicU64,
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

    fn fence(&self) -> u64 {
        self.state
            .lock()
            .unwrap()
            .1
            .pool
            .brain_lease
            .as_ref()
            .unwrap()
            .fence
    }
}

/// One machine's link to the record; `cut` = asleep or offline.
struct Link {
    shared: Arc<Shared>,
    cut: AtomicBool,
}

impl Link {
    fn new(shared: &Arc<Shared>) -> Self {
        Self {
            shared: shared.clone(),
            cut: AtomicBool::new(false),
        }
    }

    fn cut(&self, cut: bool) {
        self.cut.store(cut, Ordering::SeqCst);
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
        Ok(self.shared.apply(Command::PoolBrainAcquire {
            machine: machine.into(),
            node,
            ttl_ms,
            wall_ms: self.shared.now.load(Ordering::SeqCst),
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
            wall_ms: self.shared.now.load(Ordering::SeqCst),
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

/// The monotonic clock in step with the record's test clock.
fn mono_at(t: u64) -> Instant {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(Instant::now) + Duration::from_millis(t.saturating_sub(T0))
}

/// One keeper tick at record time `t`.
async fn tick(host: &Host, link: &Link, machine: &str, node: u64, t: u64) -> MainRoute {
    link.shared.now.store(t, Ordering::SeqCst);
    let me = BrainCtx {
        machine: machine.into(),
        node,
        role: PoolRole::Desktop,
    };
    keep_once(host, link, &me, t, &move || mono_at(t))
        .await
        .unwrap_or_else(|e| panic!("{machine} keeper tick: {e}"))
}

/// A desktop of the test Pool: its host, its fake engine, its record link.
struct Desk {
    machine: &'static str,
    host: Host,
    fake: FakeEngine,
    link: Link,
    dir: tempfile::TempDir,
}

/// Opens a desktop. `m-a` holds the Pool's main bot (`goat`); the others lost the claim, so
/// start makes no main bot there.
async fn desk(machine: &'static str, shared: &Arc<Shared>) -> Desk {
    let dir = tempfile::tempdir().unwrap();
    let main_here = machine == "m-a";
    write_journal(
        dir.path(),
        &JoinJournal {
            machine: Some(machine.into()),
            main: Some(MainRef {
                bot_id: "goat".into(),
                machine: "m-a".into(),
            }),
            local_main: if main_here {
                LocalMain::Kept
            } else {
                LocalMain::Absent
            },
            enrolled: true,
            ..Default::default()
        },
    )
    .unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    // Host start with the switch off (no join or keeper task runs beside this test's own ticks),
    // then on.
    host.bot_services().pool_switch.set(false).unwrap();
    host.start(&[]).await.unwrap();
    assert_eq!(
        host.bot(&BotId::new("goat")).is_some(),
        main_here,
        "only the main bot's machine has it"
    );
    host.bot_services().pool_on.store(true, Ordering::Relaxed);
    Desk {
        machine,
        host,
        fake,
        link: Link::new(shared),
        dir,
    }
}

/// Pushes straight into the receiving desks' [`receive_with`], as `pool_replica_push` would.
struct Wire<'a> {
    from: &'static str,
    to: Vec<&'a Desk>,
}

impl ReplicaLink for Wire<'_> {
    async fn targets(&self, me: &str) -> Vec<String> {
        assert_eq!(me, self.from);
        self.to.iter().map(|d| d.machine.to_owned()).collect()
    }

    async fn push(
        &self,
        machine: &str,
        replica: &PoolReplica,
    ) -> Result<PoolReplicaAck, PushError> {
        let desk = self.to.iter().find(|d| d.machine == machine).unwrap();
        if desk.link.cut.load(Ordering::SeqCst) {
            return Err(PushError::Unreachable("asleep".into()));
        }
        receive_with(
            &desk.host,
            Some(&desk.link),
            true,
            self.from,
            replica.clone(),
        )
        .await
        .map_err(|refusal| {
            let (_, reason, retryable) = refusal.wire();
            PushError::Refused {
                reason: reason.into(),
                message: refusal.to_string(),
                retryable,
            }
        })
    }
}

fn the_main_bot(host: &Host) -> BotProfile {
    host.bot(&BotId::new("goat")).unwrap()
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep polling interval of a bounded wait
    }
}

/// The person says `text` on `thread`, and the run it starts is taken (and left running).
async fn say(desk: &Desk, thread: &ThreadId, key: &str, text: &str) {
    desk.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: key.into(),
            client_request_id: key.into(),
            thread_id: thread.clone(),
            text: text.into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    eventually("the turn started", || {
        desk.fake
            .turn_texts(thread)
            .iter()
            .any(|t| t.contains(text))
    })
    .await;
}

/// What the bot sent the person (`goat_send_to_user` writes this line).
fn bot_said(desk: &Desk, thread: &ThreadId, text: &str) {
    desk.host
        .append(
            thread,
            vec![LogEvent::UserNotified(UserNotified {
                work: None,
                run_id: None,
                kind: NotifyKind::Result,
                text: text.into(),
                source: None,
                stall: None,
                webhook: None,
            })],
        )
        .unwrap();
}

fn file_bytes(desk: &Desk) -> Option<Vec<u8>> {
    std::fs::read(replica_path(desk.dir.path())).ok()
}

fn kept(desk: &Desk) -> PoolReplica {
    read_file(desk.dir.path())
        .unwrap()
        .replica
        .expect("a replica")
}

/// m-a holds the brain with a conversation and a note in its main bot.
async fn main_with_history(shared: &Arc<Shared>) -> Desk {
    let a = desk("m-a", shared).await;
    let thread = the_main_bot(&a.host).session_thread_id;
    say(&a, &thread, "fav", "what's my favorite drink?").await;
    bot_said(&a, &thread, "Tea, with no sugar.");
    notes::append(
        &notes::notes_path(a.dir.path(), "goat"),
        "Jun likes tea",
        "2026-12-10",
        None,
        None,
    )
    .unwrap();
    registry::update_bot(&a.host, &BotId::new("goat"), |b| {
        b.default_work_machine_id = Some("desk-2".into());
        b.instructions = Some("Answer in Korean.".into());
    })
    .unwrap();
    assert!(matches!(
        tick(&a.host, &a.link, "m-a", 1, T0).await,
        MainRoute::TakeOver { .. }
    ));
    assert!(pool_brain::held(&a.host).is_some(), "m-a holds the brain");
    a
}

/// A record whose Pool main bot is on m-a.
fn pool_record() -> Arc<Shared> {
    let shared = Arc::new(Shared::default());
    shared.now.store(T0, Ordering::SeqCst);
    shared.apply(Command::PoolMainClaim {
        bot_id: "goat".into(),
        machine: "m-a".into(),
        node: 1,
    });
    shared
}

/// m-a sleeps; m-b takes the brain over (two-phase: it waits one ttl after the lease lapsed).
async fn b_takes_over(a: &Desk, b: &Desk, from: u64) -> u64 {
    a.link.cut(true);
    let lapsed = from + BRAIN_TTL_MS + 1;
    tick(&b.host, &b.link, "m-b", 2, lapsed).await;
    let granted = lapsed + BRAIN_TTL_MS + 1;
    tick(&b.host, &b.link, "m-b", 2, granted).await;
    assert_eq!(
        pool_brain::held(&b.host).map(|h| h.machine),
        Some("m-b".to_owned()),
        "m-b took the brain over"
    );
    granted
}

/// m-a holds the brain with history, m-b took it over and its stand-in answers.
async fn standing_in(shared: &Arc<Shared>) -> (Desk, Desk, u64) {
    let a = main_with_history(shared).await;
    let b = desk("m-b", shared).await;
    sync_once(
        &a.host,
        &Wire {
            from: "m-a",
            to: vec![&b],
        },
    )
    .await;
    let granted = b_takes_over(&a, &b, T0).await;
    let report = sync_once(
        &b.host,
        &Wire {
            from: "m-b",
            to: vec![&a],
        },
    )
    .await;
    assert!(report.standing_in, "{report:?}");
    (a, b, granted)
}

fn standin_of(desk: &Desk) -> BotProfile {
    desk.host
        .bot(&BotId::new(STANDIN_BOT_ID))
        .expect("a stand-in")
}

fn notes_text(desk: &Desk, bot: &str) -> String {
    std::fs::read_to_string(notes::notes_path(desk.dir.path(), bot)).unwrap_or_default()
}

#[path = "pool_sync_tests/replication_and_failback.rs"]
mod replication_and_failback;

#[path = "pool_sync_tests/default_on.rs"]
mod default_on;
