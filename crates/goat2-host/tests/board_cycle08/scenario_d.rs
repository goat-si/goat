//! Scenario D: Pen 2 push wakes and the #6039 Fleet Hub move of a busy bot board, under live load.
//!
//! Two desktops (A and B) on the production Fleet Hub RPC and Raft services over the isolated Pen
//! fixture of fleet_auto_hub.rs (only the Pen daemon is simulated). B is the Hub; its main bot owns a
//! board whose member T lives on A (B's dispatch ledger names T as launched on A by the bot's thread;
//! A's launch binding names B), so mentions of T are pushed to A over board/1 by B's durable outbox.
//!
//! Load: a writer posts an instruction addressed to T every POST_EVERY, always as a Hub write: it takes
//! the Hub's write admission on whichever desktop grants one (as a member machine's board call does)
//! and posts there as the person on the board of the bot's conversation (found by the board's epoch;
//! members are held to 20 posts per 5 minutes). A passive sampler reads each desktop's own applied
//! Pool-owner view every SAMPLE_EVERY: both claiming the Hub at once would be two owners; the writer
//! also records which desktop admitted each write. After C08_D_LOAD_SECS, A asks for the online Hub
//! move; the load keeps running through it and after it.
//!
//! Measured: duplicate wakes (inputs T accepted per board event, push or local, more than one), lost
//! events (acknowledged posts missing from the final Hub's board), dual Hub owners (samples where both
//! desktops claimed the Hub, and writes the old Hub admitted after the new one admitted any) and post-transfer convergence (observed from the move's return,
//! with the load still running, to: every post acknowledged before the return on the new Hub's
//! board and its mention of T woken on T).

#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotProfile, BotRole, ClientFrame, InputMode, LogEvent, MachineRef, ModelSelection, PoolOwner,
    PoolOwnerPhase, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host::api::{ReportDeliveryMode, WsHost};
use goat2_host::bot::{HostBots as _, registry, runtime::BotService};
use goat2_host::control_plane::{
    ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode, SetHubRequest,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::FakeEngine;
use goat2_host::mcp::remote_dispatch::{DispatchedThread, RemoteWorkKind};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_peer::framing::RemoteOriginBinding;
use goat2_host_ports::board::{
    BoardCaller, BoardEffectiveWakePolicy, BoardService as _, BoardStore as _,
};
use serde_json::{Value, json};
use tokio::time::{interval, timeout};

use super::common::*;

#[path = "../fleet_auto_hub/pen.rs"]
mod pen;

const A: &str = "desktop-a";
const B: &str = "desktop-b";
const PERSONAL: goat2_contracts::BoardTrustPartition =
    goat2_contracts::BoardTrustPartition::Personal;

async fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let mut poll = interval(Duration::from_millis(50));
    timeout(Duration::from_secs(60), async {
        loop {
            poll.tick().await;
            if ready() {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

pub struct Desktop {
    host: Host,
    cp: Arc<ControlPlaneHandle>,
    main: BotProfile,
    dir: tempfile::TempDir,
}

async fn talk(host: &Host, bot: &BotProfile, text: &str) {
    let thread = &bot.session_thread_id;
    host.command(ClientFrame::SendInput {
        machine: None,
        req_id: "talk".into(),
        client_request_id: format!("talk-{}", bot.bot_id),
        context_records: None,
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
    wait("the seeded bot turn to finish", || {
        host.store()
            .read_after(thread, 0)
            .unwrap()
            .iter()
            .any(|line| matches!(line.event, LogEvent::RunFinished(_)))
    })
    .await;
}

fn owner(host: &Host) -> Option<PoolOwner> {
    host.host_status()?
        .pool_owner
        .filter(|o| o.phase == PoolOwnerPhase::Ready)
}

impl Desktop {
    async fn upgrade(device: &str, root: &std::path::Path) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(device)
            .tempdir_in(root)
            .unwrap();
        let path = dir.path();
        let id = goat2_fleet::identity::device_id(path, || device.into()).unwrap();
        let (store, _) = LaneAStore::open(path).unwrap();
        let mut opts = HostOptions::new(path.into(), 1, "test".into(), path.display().to_string())
            .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch))
            .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
            .with_control_runtime(Arc::new(goat2_host_control_runtime::ControlRuntimeDispatch));
        opts.bot_runtime = Some(BotService::FACTORY);
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(Default::default())),
            StallRecorder::open(path).unwrap(),
        )
        .unwrap();
        host.set_machine_for_test(MachineRef {
            node_id: id.clone(),
            name: device.into(),
        });
        host.bot_services().pool_switch.set(true).unwrap();
        host.bot_services().pool_role.set(None).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let main = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        talk(
            &host,
            &main,
            if device == A {
                "Old plan"
            } else {
                "Current plan"
            },
        )
        .await;
        if device == B {
            let member = registry::create_bot(
                &host,
                "Planner".into(),
                "Plan".into(),
                main.face.clone(),
                main.default_model_selection.clone(),
                BotRole::Member,
            )
            .unwrap();
            talk(&host, &member, "Latest plan").await;
        }
        let config = ControlPlaneConfig {
            mode: ControlPlaneMode::Auto,
            ..ControlPlaneConfig::standalone(path.into(), id)
        };
        let cp =
            ControlPlaneHandle::start_for_host(config, host.pen_links_slot(), host.memory()).await;
        assert!(cp.is_active() && cp.is_auto());
        assert!(host.set_control_plane(cp.clone()).is_ok());
        wait("solo Home and Pool owner", || {
            owner(&host).is_some_and(|o| o.node_id == device)
        })
        .await;
        Self {
            host,
            cp,
            main,
            dir,
        }
    }
}

async fn hub_on(a: &Desktop, b: &Desktop, expected: &str) -> PoolOwner {
    wait(&format!("both Pool owners ready on {expected}"), || {
        owner(&a.host).is_some_and(|o| o.node_id == expected && Some(o) == owner(&b.host))
    })
    .await;
    owner(&a.host).unwrap()
}

/// A plain thread on `host` (the member on the other machine).
async fn member_thread(host: &Host) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: "member".into(),
        client_request_id: "c08d-member".into(),
        kind: ThreadKind::User,
        title: Some("Board member".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: Some("/tmp".into()),
        text: Some("boot".into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

/// The bot thread on `host` that holds the board of `epoch` (a Hub move gives the bot's
/// conversation a new id there, and the new Hub keeps its own main bot too).
fn board_thread(host: &Host, epoch: &goat2_contracts::BoardEpoch) -> Option<ThreadId> {
    host.bots_snapshot()
        .into_iter()
        .map(|bot| bot.session_thread_id)
        .find(|thread| {
            let board = goat2_contracts::BoardId::for_owner(thread);
            host.board()
                .store()
                .summary(&board)
                .ok()
                .flatten()
                .is_some_and(|summary| summary.epoch == *epoch)
        })
}

/// One post as a Hub write: on whichever desktop admits a Hub write now, posted by the person (a
/// person's post on the bot's board; members are held to 20 posts per 5 minutes). The acknowledged
/// key, or why no desktop took it (the move's cutover); the caller tries again.
async fn hub_post(
    desktops: [&Desktop; 2],
    epoch: &goat2_contracts::BoardEpoch,
    member: &str,
    key: &str,
) -> Result<usize, Vec<String>> {
    let mut why = Vec::new();
    for (index, desk) in desktops.into_iter().enumerate() {
        let _write = match desk.host.bot_runtime().begin_bot_write(&desk.host).await {
            Ok(write) => write,
            Err(reason) => {
                why.push(format!("no Hub write: {reason}"));
                continue;
            }
        };
        let Some(thread) = board_thread(&desk.host, epoch) else {
            why.push("no bot thread".into());
            continue;
        };
        let input = serde_json::from_value(json!({
            "boardId": goat2_contracts::BoardId::for_owner(&thread), "kind": "instruction",
            "text": format!("step {key}"), "to": [member], "clientRequestId": key
        }))
        .unwrap();
        match desk
            .host
            .board()
            .service()
            .post(&BoardCaller::Person, input)
            .await
        {
            Ok(_) => return Ok(index),
            Err(error) => why.push(format!("post refused: {error}")),
        }
    }
    Err(why)
}

fn event_of(request: &str) -> Option<String> {
    let at = request.find("bev_")?;
    Some(
        request[at..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect(),
    )
}

/// Inputs the member accepted per board event it was woken for.
fn wakes_per_event(host: &Host, member: &ThreadId) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for line in host.store().read_after(member, 0).unwrap() {
        if let LogEvent::InputAccepted(input) = line.event
            && let Some(event) = event_of(&input.client_request_id)
        {
            *out.entry(event).or_default() += 1;
        }
    }
    out
}

async fn board_keys(host: &Host, owner: &ThreadId) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let board = goat2_contracts::BoardId::for_owner(owner);
    let Ok(Some(summary)) = host
        .board()
        .service()
        .summary(&BoardCaller::Person, &board)
        .await
    else {
        return out;
    };
    let mut after = 0;
    loop {
        let input = goat2_contracts::BoardReadInput {
            tail: None,
            seqs: Vec::new(),
            channel: None,
            compact: false,
            board_id: board.clone(),
            after_seq: Some(after),
            epoch: Some(summary.epoch.clone()),
            limit: Some(500),
            query: None,
        };
        let Ok(page) = host
            .board()
            .service()
            .read(&BoardCaller::Person, input)
            .await
        else {
            return out;
        };
        for e in &page.events {
            if let Some(key) = e
                .client_request_id
                .clone()
                .filter(|k| k.starts_with("c08d-"))
            {
                out.insert(key, e.event_id.as_str().to_owned());
            }
        }
        if !page.more {
            return out;
        }
        after = page.next_after_seq;
    }
}

/// Scenario D, full: the move under load (C08_D_LOAD_SECS of load on each side of the move, default 10).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Cycle 08 D: push wakes across a live Fleet Hub move"]
async fn c08_d_full() {
    let scratch = Scratch::open("d");
    let side = Duration::from_secs(env_u64("C08_D_LOAD_SECS", 10));
    const POST_EVERY: Duration = Duration::from_millis(100);
    const SAMPLE_EVERY: Duration = Duration::from_millis(50);
    let a = Arc::new(Desktop::upgrade(A, scratch.path()).await);
    let b = Arc::new(Desktop::upgrade(B, scratch.path()).await);
    let bot = b.main.clone();
    let owner_thread = bot.session_thread_id.clone();
    let board = b
        .host
        .board()
        .create_board(
            owner_thread.clone(),
            PERSONAL,
            BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
    let epoch = board.epoch.clone();
    let member = member_thread(&a.host).await;
    let (id, kid) = (board.board_id.clone(), member.clone());
    let membership = b
        .host
        .board()
        .with_store(move |s| s.add_child(&id, &kid, PERSONAL))
        .await
        .unwrap();
    let member_id = membership.member_id.as_str().to_owned();

    let (mut first, mut second) = pen::pair(&a, &b).await;
    let joined = hub_on(&a, &b, B).await;
    // B launched the member on A (its ledger), and A knows B launched it (its binding).
    let correlation = "c08d-launch".to_owned();
    b.host
        .remote_dispatch()
        .state
        .lock()
        .unwrap()
        .persisted
        .dispatched
        .insert(
            correlation.clone(),
            DispatchedThread {
                correlation_id: correlation.clone(),
                origin_thread_id: owner_thread.clone(),
                remote_peer_node_id: first.access.self_id().to_owned(),
                remote_peer_name: A.into(),
                remote_thread_id: Some(member.clone()),
                remote_device_id: None,
                work_kind: RemoteWorkKind::Launch,
                notify_on_completion: false,
                report_delivery: ReportDeliveryMode::Wake,
                created_at: "2026-12-15T00:00:00Z".into(),
            },
        );
    a.host
        .remote_dispatch()
        .state
        .lock()
        .unwrap()
        .persisted
        .origin_bindings
        .insert(
            correlation.clone(),
            RemoteOriginBinding {
                thread_id: member.clone(),
                origin_peer_node_id: second.access.self_id().to_owned(),
                origin_peer_name: B.into(),
                origin_thread_id: owner_thread.clone(),
                origin_thread_title: None,
                correlation_id: correlation,
                notify_on_completion: false,
                report_delivery: ReportDeliveryMode::Wake,
                work_kind: RemoteWorkKind::Launch,
                runtime_mode_ceiling: RuntimeMode::FullAccess,
                next_report_seq: 0,
                report_receipts: Default::default(),
                created_at: "2026-12-15T00:00:00Z".into(),
                completion_seq: None,
                personal_origin: true,
                inside_origin: false,
            },
        );
    // A push wake reaches the member before any load starts.
    // Right after pairing the Hub seals its copy for the learner and takes no Hub write yet.
    let started = Instant::now();
    loop {
        match hub_post([&b, &a], &epoch, &member_id, "c08d-warm").await {
            Ok(_) => break,
            Err(why) => assert!(
                started.elapsed() < Duration::from_secs(60),
                "no Hub write in 60 s: {why:?}"
            ),
        }
        // discipline-allow: test-fixed-sleep bounded retry (60 s) until the Hub takes writes
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    wait("the first push wake over board/1", || {
        !wakes_per_event(&a.host, &member).is_empty()
    })
    .await;

    // Load and the ownership sampler, through the move.
    let stop = Arc::new(AtomicBool::new(false));
    let (dual, samples) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    // C08_D_SAMPLER=0 / C08_D_WRITER=0 turn the sampler or the writer off (diagnosis).
    let sampling = env_u64("C08_D_SAMPLER", 1) == 1;
    let writing = env_u64("C08_D_WRITER", 1) == 1;
    let sampler = {
        let (a, b, stop, dual, samples) = (
            a.clone(),
            b.clone(),
            stop.clone(),
            dual.clone(),
            samples.clone(),
        );
        tokio::spawn(async move {
            let mut tick = interval(SAMPLE_EVERY);
            while sampling && !stop.load(Ordering::SeqCst) {
                tick.tick().await;
                // Passive: each desktop's own applied Pool-owner view (taking a Hub write here
                // would contend with the move it measures).
                let claims_a = owner(&a.host).is_some_and(|o| o.node_id == A);
                let claims_b = owner(&b.host).is_some_and(|o| o.node_id == B);
                samples.fetch_add(1, Ordering::SeqCst);
                if claims_a && claims_b {
                    dual.fetch_add(1, Ordering::SeqCst);
                }
            }
        })
    };
    let acked = Arc::new(std::sync::Mutex::new(vec!["c08d-warm".to_owned()]));
    // Which desktop (0 = B, the first Hub; 1 = A) admitted each acknowledged write, and when.
    let admitted = Arc::new(std::sync::Mutex::new(Vec::<(usize, Instant)>::new()));
    let writer = {
        let (a, b, stop, member_id) = (a.clone(), b.clone(), stop.clone(), member_id.clone());
        let (acked, admitted, epoch) = (acked.clone(), admitted.clone(), epoch.clone());
        tokio::spawn(async move {
            let (mut retries, mut n) = (0usize, 0usize);
            let mut tick = interval(POST_EVERY);
            while writing && !stop.load(Ordering::SeqCst) {
                tick.tick().await;
                let key = format!("c08d-{n}");
                match hub_post([&b, &a], &epoch, &member_id, &key).await {
                    Ok(desk) => {
                        acked.lock().unwrap().push(key);
                        admitted.lock().unwrap().push((desk, Instant::now()));
                        n += 1;
                    }
                    Err(_) => retries += 1,
                }
            }
            retries
        })
    };
    // discipline-allow: test-fixed-sleep the load's planned duration before the move, not a wait for a result
    tokio::time::sleep(side).await;
    wait("verified copy eligible for online switch", || {
        b.host
            .fleet()
            .and_then(|result| result.expect("read Fleet").control_plane)
            .and_then(|cp| cp.switchable_node_ids)
            .is_some_and(|ids| ids.iter().any(|id| id == A))
    })
    .await;
    let move_started = Instant::now();
    a.host
        .bot_runtime()
        .switch_hub(
            &a.host,
            SetHubRequest {
                node_id: A.into(),
                confirm_switch: true,
                confirm_takeover: false,
            },
        )
        .await
        .expect("online switch");
    let moved = hub_on(&a, &b, A).await;
    let transfer_done = Instant::now();
    assert!(moved.generation > joined.generation);
    // Convergence, observed from the move's return while the load keeps running: every post
    // acknowledged before the move returned is on the new Hub's board and its mention woken.
    let renamed = board_thread(&a.host, &epoch).expect("the bot's board on the new Hub");
    let before_return: Vec<String> = acked.lock().unwrap().clone();
    let converged = timeout(Duration::from_secs(60), async {
        loop {
            let keys = board_keys(&a.host, &renamed).await;
            let woken = wakes_per_event(&a.host, &member);
            let on_board = before_return.iter().all(|k| keys.contains_key(k));
            let all_woken = before_return
                .iter()
                .filter_map(|k| keys.get(k))
                .all(|event| woken.contains_key(event));
            if on_board && all_woken {
                return Instant::now();
            }
            // discipline-allow: test-fixed-sleep bounded poll (60 s) of the new Hub's board and the member's log
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let remaining = side.saturating_sub(transfer_done.elapsed());
    // discipline-allow: test-fixed-sleep the load's planned duration after the move, not a wait for a result
    tokio::time::sleep(remaining).await;
    // The load goes on until the new Hub has taken writes of its own (bounded).
    let on_new_hub = || {
        admitted
            .lock()
            .unwrap()
            .iter()
            .filter(|(d, _)| *d == 1)
            .count()
    };
    if writing {
        wait("ten writes admitted by the new Hub", || on_new_hub() >= 10).await;
    }
    stop.store(true, Ordering::SeqCst);
    let retries = writer.await.unwrap();
    sampler.await.unwrap();
    let acked_all: Vec<String> = acked.lock().unwrap().clone();
    // Every post of the whole run (before, during and after the move) lands and is woken.
    timeout(Duration::from_secs(60), async {
        loop {
            let keys = board_keys(&a.host, &renamed).await;
            let woken = wakes_per_event(&a.host, &member);
            if acked_all
                .iter()
                .all(|k| keys.get(k).is_some_and(|e| woken.contains_key(e)))
            {
                return;
            }
            // discipline-allow: test-fixed-sleep bounded poll (60 s) of the new Hub's board and the member's log
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .ok();
    let keys = board_keys(&a.host, &renamed).await;
    let woken = wakes_per_event(&a.host, &member);
    let lost = acked_all.iter().filter(|k| !keys.contains_key(*k)).count();
    let unwoken = acked_all
        .iter()
        .filter_map(|k| keys.get(k))
        .filter(|event| !woken.contains_key(*event))
        .count();
    let duplicate_wakes = woken.values().filter(|n| **n > 1).count();
    let convergence_s = converged
        .map(|at| at.saturating_duration_since(transfer_done).as_secs_f64())
        .unwrap_or(f64::INFINITY);
    let dual = dual.load(Ordering::SeqCst);
    // A write the old Hub admitted after the new Hub admitted one would be two owners writing.
    let admitted = admitted.lock().unwrap().clone();
    let first_new = admitted
        .iter()
        .find(|(desk, _)| *desk == 1)
        .map(|(_, at)| *at);
    let old_after_new = first_new.map_or(0, |t0| {
        admitted
            .iter()
            .filter(|(desk, at)| *desk == 0 && *at > t0)
            .count()
    });
    let on_old = admitted.iter().filter(|(desk, _)| *desk == 0).count();
    let first_new_write_s = first_new
        .map(|at| at.saturating_duration_since(transfer_done).as_secs_f64())
        .unwrap_or(f64::INFINITY);
    let on_new = admitted.len() - on_old;
    let samples = samples.load(Ordering::SeqCst);
    let distinct_boards: BTreeSet<_> = [owner_thread.clone(), renamed.clone()]
        .into_iter()
        .collect();
    let rows = [
        (
            "posts_acknowledged",
            acked_all.len() as f64,
            "count",
            "info",
            true,
        ),
        (
            "posts_retried_during_cutover",
            retries as f64,
            "count",
            "info",
            true,
        ),
        (
            "move_duration",
            (transfer_done - move_started).as_secs_f64(),
            "s",
            "info",
            true,
        ),
        (
            "member_wakes",
            woken.values().sum::<usize>() as f64,
            "count",
            "info",
            true,
        ),
        (
            "duplicate_wakes",
            duplicate_wakes as f64,
            "count",
            "=0",
            duplicate_wakes == 0,
        ),
        ("lost_events", lost as f64, "count", "=0", lost == 0),
        (
            "unwoken_mentions",
            unwoken as f64,
            "count",
            "=0",
            unwoken == 0,
        ),
        ("ownership_samples", samples as f64, "count", "info", true),
        ("writes_on_old_hub", on_old as f64, "count", "info", true),
        ("writes_on_new_hub", on_new as f64, "count", "info", true),
        (
            "new_hub_first_write_after_move",
            first_new_write_s,
            "s",
            "info",
            true,
        ),
        (
            "old_hub_writes_after_new_hub",
            old_after_new as f64,
            "count",
            "=0",
            old_after_new == 0,
        ),
        (
            "dual_hub_owner_samples",
            dual as f64,
            "count",
            "=0",
            dual == 0,
        ),
        (
            "post_transfer_convergence",
            convergence_s,
            "s",
            "<=10",
            convergence_s <= 10.0,
        ),
        (
            "board_renamed",
            (distinct_boards.len() == 2) as u8 as f64,
            "bool",
            "info",
            true,
        ),
    ];
    for (metric, value, unit, slo, pass) in rows {
        result("D", metric, value, unit, slo, pass);
    }
    first.assert_running();
    second.assert_running();
    drop((first, second));
    let failed: Vec<_> = rows.iter().filter(|r| !r.4).map(|r| r.0).collect();
    let (a, b) = (
        Arc::try_unwrap(a).ok().unwrap(),
        Arc::try_unwrap(b).ok().unwrap(),
    );
    tokio::join!(a.host.shutdown(), b.host.shutdown());
    drop((a.cp, b.cp, a.dir, b.dir));
    assert!(failed.is_empty(), "Scenario D SLOs missed: {failed:?}");
}
