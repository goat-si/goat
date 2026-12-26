//! Rolling desktop upgrades over the production Fleet Hub RPC and Raft services.
//! The fixture uses private Unix control sockets and loopback Pen deliveries.
#![cfg(unix)]

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::{
    BotProfile, BotRole, ClientFrame, ExpectedPoolOwner, InputMode, LogEvent, MachineRef,
    PoolMainBot, PoolOwner, PoolOwnerPhase, RunOutcome,
};
use goat2_host::api::WsHost;
use goat2_host::bot::{HostBots as _, registry, runtime::BotService};
use goat2_host::control_plane::{
    ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode, SetHubRequest,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::FakeEngine;
use goat2_host::mcp::remote_dispatch::fleet_hub_rpc;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::peer::PeerRole;
use goat2_host_testkit as _;
use serde_json::{Value, json};
use tokio::time::{interval, timeout};

#[path = "fleet_auto_hub/pen.rs"]
mod pen;
#[path = "fleet_auto_hub/phone_bot_model.rs"]
mod phone_bot_model;
#[path = "fleet_auto_hub/ready.rs"]
mod ready;
#[path = "fleet_auto_hub/replace_device.rs"]
mod replace_device;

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

fn input(bot: &BotProfile, text: &str, expected: Option<&PoolOwner>) -> ClientFrame {
    ClientFrame::SendInput {
        machine: None,
        req_id: "talk".into(),
        client_request_id: format!("talk-{}-{}", bot.bot_id, expected.map_or("seed", |_| text)),
        context_records: None,
        thread_id: bot.session_thread_id.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: expected.map(|o| {
            Box::new(ExpectedPoolOwner {
                cluster_id: o.cluster_id.clone(),
                node_id: o.node_id.clone(),
                generation: o.generation,
                roster_revision: o.roster_revision,
            })
        }),
        model_override: None,
        quoted_message: None,
    }
}

async fn talk(host: &Host, bot: &BotProfile, text: &str, expected: Option<&PoolOwner>) {
    let thread = &bot.session_thread_id;
    let ack = timeout(
        Duration::from_secs(60),
        host.command(input(bot, text, expected)),
    )
    .await
    .expect("SendInput timed out")
    .unwrap_or_else(|e| panic!("SendInput {text} to {} refused: {e:?}", bot.bot_id));
    assert_eq!(ack.thread_id.as_ref(), Some(thread));
    let id = ack.input_id.expect("accepted input");
    // A seeded or restored thread already has finished runs. Require this input's own run.
    wait(&format!("bot turn for {text} to finish"), || {
        let lines = host.store().read_after(thread, 0).unwrap();
        let Some(run) = lines.iter().find_map(|line| match &line.event {
            LogEvent::RunStarted(r) if r.input_ids.contains(&id) => Some(&r.run_id),
            _ => None,
        }) else {
            return false;
        };
        lines.iter().any(|line| match &line.event {
            LogEvent::RunFinished(r) if &r.run_id == run => {
                assert_eq!(r.outcome, RunOutcome::Completed, "{r:?}");
                true
            }
            _ => false,
        })
    })
    .await;
}

fn owner(host: &Host) -> Option<PoolOwner> {
    host.host_status()?
        .pool_owner
        .filter(|o| o.phase == PoolOwnerPhase::Ready)
}

impl Desktop {
    async fn open(device: &str, path: &std::path::Path, generation: u64) -> Host {
        let id = goat2_fleet::identity::device_id(path, || device.into()).unwrap();
        let (store, report) = LaneAStore::open(path).unwrap();
        assert!(
            report.settled.is_empty(),
            "all bot turns should have finished"
        );
        let mut opts = HostOptions::new(
            path.into(),
            generation,
            "test".into(),
            path.display().to_string(),
        )
        .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch))
        .with_slack_runtime(Arc::new(goat2_host_slack::SlackDispatch))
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
            node_id: id,
            name: device.into(),
        });
        host.bot_services().pool_switch.set(true).unwrap();
        host.bot_services().pool_role.set(None).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host
    }

    async fn upgrade(device: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let host = Self::open(device, dir.path(), 1).await;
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
            None,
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
            talk(&host, &member, "Latest plan", None).await;
            Some(member)
        } else {
            None
        };

        Self::install(host, main, planner, dir).await
    }

    /// A new installation nobody has talked to yet.
    async fn fresh(device: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let host = Self::open(device, dir.path(), 1).await;
        let main = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        Self::install(host, main, None, dir).await
    }

    async fn install(
        host: Host,
        main: BotProfile,
        planner: Option<BotProfile>,
        dir: tempfile::TempDir,
    ) -> Self {
        // As in server startup, install the plane after the host has started.
        let device = host.this_machine().unwrap().node_id;
        let config = ControlPlaneConfig {
            mode: ControlPlaneMode::Auto,
            ..ControlPlaneConfig::standalone(dir.path().into(), device.clone())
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

    fn history(&self, bot: &BotProfile, text: &str) {
        assert!(
            self.host
                .store()
                .read_after(&bot.session_thread_id, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text == text))
        );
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

async fn describe(from: &Desktop, to: &str) -> Result<Value, String> {
    fleet_hub_rpc(&from.host, to, json!({"kind":"describe"}))
        .await
        .map(|(value, _)| value)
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn earlier_founder_joins_richer_desktop_over_proved_pen_deliveries() {
    let a = Desktop::upgrade(A).await;
    let b = Desktop::upgrade(B).await;
    assert_ne!(a.solo.cluster_id, b.solo.cluster_id);
    let (mut first, mut second) = pen::pair(&a, &b).await;
    let report = describe(&a, B)
        .await
        .expect("authorized Fleet Hub discovery");
    assert_eq!(report["cluster"], b.solo.cluster_id);
    assert_eq!(report["rank"]["members"], 1);
    assert!(report["rank"]["latest"].as_u64().unwrap() > 0);
    assert!(report.get("roster").is_none());
    assert!(report.get("bots").is_none());
    first.wrong_noise.store(true, Ordering::SeqCst);
    assert!(describe(&a, B).await.is_err());
    first.wrong_noise.store(false, Ordering::SeqCst);
    second
        .access
        .set_member_role(first.access.self_id(), PeerRole::Worker);
    assert!(describe(&a, B).await.is_err());
    second
        .access
        .set_member_role(first.access.self_id(), PeerRole::Peer);
    first.access.set_fleet_hub_mesh(None);
    assert!(describe(&a, B).await.is_err());
    first.access.set_fleet_hub_mesh(Some(&first.mesh));
    assert!(describe(&a, B).await.is_ok());

    let joined = assert_projection(&a, &b, B).await;
    assert_eq!(joined.cluster_id, b.solo.cluster_id);
    assert_eq!(joined.roster, b.solo.roster);
    let listed = a.list_on(&b).await;
    assert_eq!(listed.len(), 2);
    for bot in [&b.main, b.planner.as_ref().unwrap()] {
        assert!(listed.iter().any(|p| p.bot_id == bot.bot_id
            && p.session_thread_id == bot.session_thread_id
            && p.archived_at.is_none()));
    }
    a.history(&a.main, "Old plan");
    assert!(a.host.bot(&a.main.bot_id).unwrap().archived_at.is_some());

    wait("verified copy eligible for online switch", || {
        b.host
            .fleet()
            .and_then(|result| result.expect("read Fleet").control_plane)
            .and_then(|cp| cp.switchable_node_ids)
            .is_some_and(|ids| ids.iter().any(|id| id == A))
    })
    .await;
    // Even on a valid, fully authorized route a stale selection cannot move Home.
    let stale = json!({"kind":"switch", "cluster":joined.cluster_id,
        "generation":joined.generation + 1, "target":A, "takeover":false});
    assert_eq!(
        fleet_hub_rpc(&a.host, B, stale).await.unwrap_err(),
        "Fleet Hub request declined"
    );
    assert_eq!(
        b.host.host_status_for_feed(true).await.unwrap().pool_owner,
        Some(joined.clone())
    );
    let change = a
        .host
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
        .expect("learner requests online switch over Fleet Hub RPC");
    assert!(change.handover_pending);
    let moved = assert_projection(&b, &a, A).await;
    assert_eq!(moved.cluster_id, joined.cluster_id);
    assert!(moved.generation > joined.generation);
    assert!(moved.roster.keys().eq(joined.roster.keys()));
    let listed = b.list_on(&a).await;
    assert_eq!(listed.len(), 2);
    let main = listed.iter().find(|bot| bot.role == BotRole::Main).unwrap();
    assert_ne!(main.session_thread_id, a.main.session_thread_id);
    a.history(main, "Current plan");
    a.history(
        listed.iter().find(|bot| bot.name == "Planner").unwrap(),
        "Latest plan",
    );
    a.history(&a.main, "Old plan");
    ready::check_owner(&a, &moved, "moved").await;
    second.access.revoke_member(first.access.self_id());
    assert!(describe(&a, B).await.is_err());
    assert!(describe(&b, A).await.is_err());
    first.assert_running();
    second.assert_running();
    tokio::join!(a.host.shutdown(), b.host.shutdown());
}

#[path = "fleet_auto_hub/bot_settings.rs"]
mod bot_settings;
#[path = "fleet_auto_hub/chat_tabs.rs"]
mod chat_tabs;
mod remote_settings_support;
