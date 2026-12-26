//! Online Fleet Hub move of a bot's busy board (Board W2 C05, P0-04), on the production Fleet Hub
//! RPC and Raft services of `fleet_auto_hub.rs` (its fixture, copied, and its Pen daemon module).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BotProfile, BotRole, ClientFrame, InputMode, LogEvent, MachineRef, PoolMainBot, PoolOwner,
    PoolOwnerPhase,
};
use goat2_host::api::WsHost;
use goat2_host::bot::{HostBots as _, registry, runtime::BotService};
use goat2_host::control_plane::{
    ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode, SetHubRequest,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::FakeEngine;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_testkit as _;
use serde_json::{Value, json};
use tokio::time::{interval, timeout};

#[path = "../fleet_auto_hub/pen.rs"]
mod pen;

const A: &str = "desktop-a";
const B: &str = "desktop-b";

async fn wait(what: &str, ready: impl FnMut() -> bool) {
    wait_for(what, Duration::from_secs(60), ready).await;
}

async fn wait_for(what: &str, budget: Duration, mut ready: impl FnMut() -> bool) {
    let mut poll = interval(Duration::from_millis(50));
    timeout(budget, async {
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

struct Desktop {
    host: Host,
    cp: Arc<ControlPlaneHandle>,
    main: BotProfile,
    planner: Option<BotProfile>,
    solo: PoolOwner,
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
    async fn upgrade(device: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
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
        let planner = if device == B {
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
            Some(member)
        } else {
            None
        };

        // As in server startup, install the plane after the host has started.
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
        let solo = host
            .host_status_for_feed(true)
            .await
            .unwrap()
            .pool_owner
            .unwrap();
        assert_eq!(solo.roster.len(), 1 + usize::from(planner.is_some()));
        Self {
            host,
            cp,
            main,
            planner,
            solo,
            dir,
        }
    }

    async fn list_on(&self, remote: &Desktop) -> Vec<BotProfile> {
        let machine = remote.host.this_machine().unwrap();
        let (reply, responder) = self
            .host
            .remote_settings_rpc(
                &machine,
                ClientFrame::ListBots {
                    req_id: "list".into(),
                    client_request_id: "list".into(),
                    machine: Some(machine.clone()),
                },
            )
            .await
            .expect("remote list_bots");
        assert_eq!(responder.node_id, machine.node_id);
        *serde_json::from_value::<goat2_contracts::CommandValue>(reply)
            .unwrap()
            .bots
            .unwrap()
    }
}

async fn assert_projection(local: &Desktop, remote: &Desktop, expected: &str) -> PoolOwner {
    // Only an explicit transfer waits for the old lease and takeover interval.
    let limit = Duration::from_secs(if expected == A { 300 } else { 60 });
    wait_for(
        &format!("both Pool owners ready on {expected}"),
        limit,
        || {
            owner(&local.host)
                .is_some_and(|o| o.node_id == expected && Some(o) == owner(&remote.host))
        },
    )
    .await;
    let here = local.host.host_status_for_feed(true).await.unwrap();
    let there = remote.host.host_status_for_feed(true).await.unwrap();
    let applied = here.pool_owner.unwrap();
    assert_eq!(applied, there.pool_owner.unwrap());
    assert_eq!(applied.phase, PoolOwnerPhase::Ready);
    assert_eq!(applied.node_id, expected);
    assert_eq!(applied.roster.len(), 2);
    assert_eq!(
        here.pool_main,
        PoolMainBot::new(&applied.roster["desktop-b/goat"], expected)
    );
    assert!(there.pool_main.is_none());
    let secondary = local.host.this_machine().unwrap();
    for cp in [&local.cp, &remote.cp] {
        let node = cp.node().unwrap();
        assert_eq!(node.lineage().id, applied.cluster_id);
        let view = node.metrics_view();
        assert_eq!(view.voters, [expected]);
        assert_eq!(view.learners, [secondary.node_id.as_str()]);
        assert_eq!(
            node.read(|s| s.home.clone()).await.as_deref(),
            Some(expected)
        );
    }
    applied
}

use goat2_contracts::{
    BoardAttachmentId, BoardEpoch, BoardEventKind, BoardId, BoardMembersInput, BoardPostInput,
    BoardReadInput, BoardTrustPartition, BoardWaitInput, BoardWaitResult, ThreadId,
    attachment_upload::AttachmentUploadRequest,
};
use goat2_host_ports::board::{
    BoardCaller, BoardEffectiveWakePolicy, BoardService as _, BoardStore as _,
};

use goat2_host::api::ReportDeliveryMode;
use goat2_host::mcp::remote_dispatch::{DispatchedThread, RemoteWorkKind};
use goat2_host_peer::board_wake::BoardWakeOutbox;

const KID: &str = "thr_member_elsewhere";
const PLAN: &[u8] = b"Board-only delivery notes";

async fn upload_plan(host: &Host, owner: &ThreadId) -> BoardAttachmentId {
    let uploads = host.attachment_uploads();
    let request = AttachmentUploadRequest::File {
        name: "plan.txt".into(),
        mime_type: "text/plain".into(),
        size_bytes: PLAN.len() as u64,
    };
    let url = uploads.create(Some(owner), "plan-upload", request).unwrap();
    let token = url.relative_url.rsplit('/').next().unwrap().to_owned();
    uploads
        .put(token, Some(PLAN.len() as u64), axum::body::Body::from(PLAN))
        .await
        .unwrap();
    assert_eq!(
        host.asset_service()
            .read_thread_blob(owner, &url.attachment_id)
            .unwrap()
            .0,
        PLAN
    );
    BoardAttachmentId::new(url.attachment_id)
}

async fn board_events(
    host: &Host,
    owner: &ThreadId,
    epoch: &BoardEpoch,
) -> Vec<goat2_contracts::BoardEvent> {
    let input = BoardReadInput {
        tail: None,
        seqs: Vec::new(),
        channel: None,
        compact: false,
        board_id: BoardId::for_owner(owner),
        after_seq: Some(0),
        epoch: Some(epoch.clone()),
        limit: None,
        query: None,
    };
    let read = host.board().service().read(&BoardCaller::Person, input);
    read.await.unwrap().events
}

async fn kid(host: &Host, owner: &ThreadId) -> goat2_contracts::BoardMembership {
    let input = BoardMembersInput {
        board_id: BoardId::for_owner(owner),
        include_inactive: true,
    };
    let members = host.board().service().members(&BoardCaller::Person, input);
    let members = members.await.unwrap().members;
    members
        .into_iter()
        .find(|m| m.thread_key.as_str() == KID)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn online_hub_move_carries_a_busy_board_and_fences_the_old_hub() {
    let a = Desktop::upgrade(A).await;
    let b = Desktop::upgrade(B).await;
    assert!(a.planner.is_none() && b.planner.is_some() && a.solo.node_id == A);
    // B's main bot keeps a board with a member on another machine parked on it and a post
    // after the wait: committed events, a membership and a due wake.
    let owner = b.main.session_thread_id.clone();
    let personal = BoardTrustPartition::Personal;
    let board = b
        .host
        .board()
        .create_board(owner.clone(), personal, BoardEffectiveWakePolicy::Always)
        .await
        .unwrap();
    let (id, member) = (board.board_id.clone(), ThreadId::new(KID));
    let joined_member = member.clone();
    b.host
        .board()
        .with_store(move |s| s.add_child(&id, &joined_member, personal))
        .await
        .unwrap();
    let service = b.host.board().service();
    let high = service
        .summary(&BoardCaller::Person, &board.board_id)
        .await
        .unwrap()
        .unwrap()
        .high_water;
    let parked = BoardWaitInput {
        board_id: board.board_id.clone(),
        epoch: board.epoch.clone(),
        after_seq: high,
        filter: Default::default(),
        timeout_ms: Some(30 * 60 * 1000),
        until_answer_to: None,
    };
    let waiter = match service
        .wait(&BoardCaller::thread(member, personal), parked)
        .await
        .unwrap()
    {
        BoardWaitResult::Parked { waiter } => waiter,
        other => panic!("expected a parked waiter, got {other:?}"),
    };
    // This upload never appears in a chat input or turn item.
    let attachment = upload_plan(&b.host, &owner).await;
    let post = BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: board.board_id.clone(),
        kind: BoardEventKind::Instruction,
        text: "ship the plan".into(),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: vec![attachment.clone()],
        client_request_id: "plan".into(),
    };
    let me = BoardCaller::thread(owner.clone(), personal);
    service.post(&me, post).await.unwrap();
    let before = board_events(&b.host, &owner, &board.epoch).await;
    let kept = kid(&b.host, &owner).await;

    let (mut first, mut second) = pen::pair(&a, &b).await;
    let joined = assert_projection(&a, &b, B).await;
    wait("verified copy eligible for online switch", || {
        b.host
            .fleet()
            .and_then(|result| result.expect("read Fleet").control_plane)
            .and_then(|cp| cp.switchable_node_ids)
            .is_some_and(|ids| ids.iter().any(|id| id == A))
    })
    .await;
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
    let moved = assert_projection(&b, &a, A).await;
    assert!(moved.generation > joined.generation);

    // The new Hub has the board under its renamed conversation, whole.
    let main = b
        .list_on(&a)
        .await
        .into_iter()
        .find(|bot| bot.role == BotRole::Main)
        .unwrap();
    let renamed = main.session_thread_id;
    assert_ne!(renamed, owner);
    let after = board_events(&a.host, &renamed, &board.epoch).await;
    assert_eq!(after.len(), before.len());
    for (x, y) in before.iter().zip(&after) {
        assert_eq!((x.seq, &x.event_id, &x.text), (y.seq, &y.event_id, &y.text));
    }
    assert_eq!(kid(&a.host, &renamed).await, kept);
    let key = BoardId::for_owner(&renamed);
    let pending = a.host.board().with_store(move |s| s.pending_wakes(&key));
    assert!(
        pending
            .await
            .unwrap()
            .iter()
            .any(|(w, t)| w.waiter_id == waiter.waiter_id && t.as_str() == KID)
    );
    // One authoritative owner: the old Hub takes no Hub write (so no remote write lands on its old
    // copy), and a wake it still holds for its old bot board is never attempted.
    assert!(b.host.bot_runtime().begin_bot_write(&b.host).await.is_err());
    let started = std::time::Instant::now();
    loop {
        match a.host.bot_runtime().begin_bot_write(&a.host).await {
            Ok(_) => break,
            Err(reason) if started.elapsed() > Duration::from_secs(60) => {
                panic!("the new Hub never took a Hub write: {reason}")
            }
            // discipline-allow: test-fixed-sleep bounded poll (60 s) for the new Hub's write admission
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
    {
        let svc = b.host.remote_dispatch();
        let mut state = svc.state.lock().unwrap();
        state.persisted.dispatched.insert(
            "corr-old-hub".into(),
            DispatchedThread {
                correlation_id: "corr-old-hub".into(),
                origin_thread_id: owner.clone(),
                remote_peer_node_id: first.access.self_id().to_owned(),
                remote_peer_name: A.into(),
                remote_thread_id: Some(ThreadId::new(KID)),
                remote_device_id: None,
                work_kind: RemoteWorkKind::Launch,
                notify_on_completion: false,
                report_delivery: ReportDeliveryMode::Wake,
                created_at: "2026-12-15T00:00:00Z".into(),
            },
        );
    }
    let outbox = BoardWakeOutbox::at(b.dir.path());
    wait(
        "the old Hub offers its old board's wake to its outbox",
        || !outbox.pending().unwrap().is_empty(),
    )
    .await;
    // discipline-allow: test-fixed-sleep absence check: longer than one 5 s pump pass, which would try the send
    tokio::time::sleep(Duration::from_secs(7)).await;
    let held = outbox.pending().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(
        held[0].attempts, 0,
        "the old Hub never sends its old bots' wakes"
    );
    assert!(outbox.dead().unwrap().is_empty());
    first.assert_running();
    second.assert_running();
    drop((
        a.cp.clone(),
        a.dir.path().to_owned(),
        b.cp.clone(),
        b.dir.path().to_owned(),
    ));
    tokio::join!(a.host.shutdown(), b.host.shutdown());
    drop((first, second, a.cp, a.host));

    let path = a.dir.path();
    let (store, report) = LaneAStore::open(path).unwrap();
    let mut opts = HostOptions::new(path.into(), 1, "test".into(), path.display().to_string());
    opts.bot_runtime = Some(BotService::FACTORY);
    let restarted = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(Default::default())),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    assert!(report.settled.is_empty());
    restarted.start(&[]).await.unwrap();
    let events = board_events(&restarted, &renamed, &board.epoch).await;
    let post = events.iter().find(|e| e.text == "ship the plan").unwrap();
    assert_eq!(post.attachment_ids, [attachment]);
    let id = post.attachment_ids[0].as_str();
    assert_eq!(
        restarted
            .asset_service()
            .read_thread_blob(&renamed, id)
            .expect("Board-only attachment bytes after Hub move and restart")
            .0,
        PLAN
    );
    assert!(
        restarted
            .attachment_uploads()
            .stored_upload(&renamed, id)
            .is_some()
    );
    restarted.shutdown().await;
}
