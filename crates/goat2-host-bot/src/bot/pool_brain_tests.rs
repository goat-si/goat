//! The brain on the host: takeover after the main bot's machine slept, the woken machine fenced
//! (each request answered once), no quorum = nothing sent, a worker never asks, the switch off
//! gates nothing, routing and the failover notice, and the live path on a real control node.

use crate::bot::HostBots as _;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::{BotRole, ClientFrame, NotifyKind, ThreadKind};
use goat2_control::state::{Command, ControlEntry, ControlState, MAX_BRAIN_SKEW_MS, Response};

use super::*;
use crate::api::WsHost;
use crate::bot::pool::{self, JoinJournal, MainRef, write_journal};
use crate::core::HostOptions;
use crate::stall::StallRecorder;

const T0: u64 = 1_000_000;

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

async fn open_host_with(dir: &std::path::Path, script: crate::engine::fake::FakeScript) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(script)),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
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

async fn eventually(what: &str, f: impl AsyncFn() -> bool) {
    let start = Instant::now();
    while !f().await {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out waiting for: {what}"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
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
        // discipline-allow: test-fixed-sleep the fake record answers after a simulated link delay; nothing is read after it
        tokio::time::sleep(self.delay).await;
        answer
    }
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
        model_override: None,
    })
    .await
    .unwrap();
    let start = Instant::now();
    loop {
        if let Some(run) = host.runtime_of(&thread).and_then(|rt| rt.active_run) {
            return (thread, run);
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no run");
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[path = "pool_brain_tests/leases.rs"]
mod leases;

#[path = "pool_brain_tests/routing_and_fencing.rs"]
mod routing_and_fencing;

#[path = "pool_brain_tests/deadlines.rs"]
mod deadlines;
