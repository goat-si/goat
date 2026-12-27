//! #6312: a machine outside the automatic Hub's record (a non-voter of a larger fleet: its own solo
//! record) received the Pool main bot's fenced dispatches and refused every one with
//! "brain_fenced": it has no copy of the sender's lease to check. It now asks the sending machine
//! to confirm the fence with that record's quorum, and runs nothing the record does not confirm.
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle, ControlPlaneMode};
use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;
use async_trait::async_trait;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_contracts::{BotProfile, BotRole, HostFrame, MachineRef, MeshHello};
use goat2_host_bot::bot::HostBots as _;
use goat2_host_bot::bot::pool_brain as brain;
use goat2_host_peer::peer::{MESH_CAPABILITIES, Peer, peer_io};
use goat2_host_peer::rpc::{OpenedPeerStream, PeerDialer, PeerRpcRequest, RemoteDialError};
use tokio_tungstenite::tungstenite::Message;

/// The outside machine's Pen view: it dials the Hub owner, which sees it as Pen node `pen-outside`
/// and has its own device bound to Pen node `pen-first`.
struct ToOwner {
    owner: Host,
    caps: Vec<String>,
}

#[async_trait]
impl PeerDialer for ToOwner {
    async fn open_rpc_stream(&self, wanted: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if wanted != "first" && wanted != "pen-first" {
            return Err(RemoteDialError::UnknownPeer(wanted.into()));
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        let (owner, caps) = (self.owner.clone(), self.caps.clone());
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: caps,
                    host_version: "test".into(),
                },
                machine: MachineRef {
                    node_id: "first".into(),
                    name: "first".into(),
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: PeerRpcRequest = serde_json::from_str(&text).unwrap();
                let from = Peer {
                    node_id: "pen-outside".into(),
                    name: "outside".into(),
                };
                let resp = crate::mcp::remote_dispatch::handle_peer_rpc(&owner, &from, req).await;
                let _ = ws
                    .send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                    .await;
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "pen-first".into(),
            peer_name: "first".into(),
            expect_device: Some("first".into()),
        })
    }

    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        (device_id == "first").then(|| "pen-first".to_owned())
    }

    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == "pen-first"
    }

    fn bound_peer_identity(&self, node_id: &str) -> Option<(String, String)> {
        (node_id == "pen-first").then(|| ("first".to_owned(), "first".to_owned()))
    }
}

async fn solo_host(dir: &Path, name: &str) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(goat2_host_bot::BotService::FACTORY);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_machine(MachineRef {
        node_id: name.into(),
        name: name.into(),
    });
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.bot_services().pool_switch.set(true).unwrap();
    host.start(&[]).await.unwrap();
    let cp = ControlPlaneHandle::start(ControlPlaneConfig {
        mode: ControlPlaneMode::Auto,
        ..ControlPlaneConfig::standalone(dir.to_owned(), name.into())
    })
    .await
    .unwrap();
    assert!(host.control_plane_slot().set(cp).is_ok());
    let start = Instant::now();
    while brain::held(&host).is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for: solo Hub lease"
        );
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved from goat2-host-bot)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    host
}

fn main_of(host: &Host) -> Option<BotProfile> {
    host.bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
}

#[tokio::test]
async fn a_machine_outside_the_hub_record_confirms_the_owners_fence_with_the_owner() {
    let (dir_first, dir_outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hosts = BTreeMap::from([
        ("first", solo_host(dir_first.path(), "first").await),
        ("outside", solo_host(dir_outside.path(), "outside").await),
    ]);
    let (owner, outside) = (&hosts["first"], &hosts["outside"]);
    let all = MESH_CAPABILITIES.iter().map(|c| (*c).to_owned()).collect();
    outside.set_peer_dialer(Arc::new(ToOwner {
        owner: owner.clone(),
        caps: all,
    }));
    let thread = main_of(owner).unwrap().session_thread_id;
    brain::output_allowed(owner, &thread).await.unwrap();
    let fence = brain::dispatch_fence(owner, &thread).unwrap().unwrap();
    assert_eq!(fence.machine, "first");
    let record = outside.control_plane().node().unwrap();
    assert!(
        !record.metrics_view().voters.contains(&"first".to_owned()),
        "the outside machine keeps its own record"
    );

    // The owner reaches the outside machine as Pen node pen-first, bound to device "first".
    let confirmed = brain::verify_peer_fence(outside, "pen-first", Some(&fence)).await;
    let deadline = confirmed
        .expect("the owner's live fence is confirmed outside its record")
        .expect("a fenced write runs inside a deadline");
    // discipline-allow: test-wall-clock the confirmed deadline is about 115 s ahead (one lease minus the margin), so this read cannot race it
    assert!(deadline.until > Instant::now());
    assert!(
        deadline.until <= Instant::now() + Duration::from_millis(brain::AUTO_BRAIN_TTL_MS),
        "the deadline never outlasts one lease"
    );

    let stale = goat2_host_peer::rpc::PeerBrainFence {
        fence: fence.fence + 1_000,
        ..fence.clone()
    };
    assert!(matches!(
        brain::verify_peer_fence(outside, "pen-first", Some(&stale)).await,
        Err(brain::PeerFenceRefusal::Fenced { .. })
    ));
    // A Pen node without a binding cannot claim the owner's fence: refused before anyone is asked.
    assert!(matches!(
        brain::verify_peer_fence(outside, "pen-stranger", Some(&fence)).await,
        Err(brain::PeerFenceRefusal::Mismatch { .. })
    ));
    for host in hosts.values() {
        host.shutdown().await;
        host.control_plane().shutdown().await;
    }
}
