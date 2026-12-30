//! Two desktops on the production Fleet Hub RPC and Raft services, with private control sockets and
//! loopback Pen deliveries. Only the Pen daemon is simulated.
#![allow(dead_code)] // Each test binary uses a part of this fixture.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BotProfile, BotRole, ClientFrame, ExpectedPoolOwner, InputMode, LogEvent, MachineRef,
    PoolMainBot, PoolOwner, PoolOwnerPhase, RunOutcome,
};
use goat2_host::api::WsHost;
use goat2_host::bot::{HostBots as _, registry, runtime::BotService};
use goat2_host::control_plane::{ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::FakeEngine;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};
use tokio::time::{interval, timeout};

#[path = "../fleet_auto_hub/pen.rs"]
pub mod pen;

pub const A: &str = "desktop-a";
pub const B: &str = "desktop-b";

pub async fn wait(what: &str, ready: impl FnMut() -> bool) {
    wait_for(what, Duration::from_secs(60), ready).await;
}

pub async fn wait_for(what: &str, budget: Duration, mut ready: impl FnMut() -> bool) {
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

pub struct Desktop {
    pub host: Host,
    pub cp: Arc<ControlPlaneHandle>,
    pub main: BotProfile,
    pub planner: Option<BotProfile>,
    pub solo: PoolOwner,
    pub dir: tempfile::TempDir,
}

pub fn input(bot: &BotProfile, text: &str, expected: Option<&PoolOwner>) -> ClientFrame {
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

pub async fn talk(host: &Host, bot: &BotProfile, text: &str, expected: Option<&PoolOwner>) {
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

pub fn owner(host: &Host) -> Option<PoolOwner> {
    host.host_status()?
        .pool_owner
        .filter(|o| o.phase == PoolOwnerPhase::Ready)
}

impl Desktop {
    pub async fn open(device: &str, path: &std::path::Path, generation: u64) -> Host {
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

    pub async fn upgrade(device: &str) -> Self {
        Self::upgrade_in(device, tempfile::tempdir().unwrap()).await
    }

    /// [Self::upgrade] with its data in `dir`.
    pub async fn upgrade_in(device: &str, dir: tempfile::TempDir) -> Self {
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
    pub async fn fresh(device: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let host = Self::open(device, dir.path(), 1).await;
        let main = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == BotRole::Main)
            .unwrap();
        Self::install(host, main, None, dir).await
    }

    pub async fn install(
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

    pub fn history(&self, bot: &BotProfile, text: &str) {
        assert!(
            self.host
                .store()
                .read_after(&bot.session_thread_id, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.text == text))
        );
    }

    pub async fn list_on(&self, remote: &Desktop) -> Vec<BotProfile> {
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

pub async fn assert_projection(local: &Desktop, remote: &Desktop, expected: &str) -> PoolOwner {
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
