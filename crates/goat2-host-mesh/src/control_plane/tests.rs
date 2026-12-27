use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::disk::{ClusterInfo, ControlDir};
use goat2_control::state::LineageId;
use goat2_control::wire::Dialer as _;
use goat2_control::{Command, ControlTimings, NodeId, RaftRequest, Response, VoterPath};
use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use crate::control_plane::{
    BoxedRaftStream, CONTROL_PLANE_BOOTSTRAP_ENV, CONTROL_PLANE_CAMPAIGN_ENV,
    CONTROL_PLANE_CLUSTER_ID_ENV, CONTROL_PLANE_ENV, CONTROL_PLANE_NODE_ID_ENV,
    CONTROL_PLANE_PEERS_ENV, CONTROL_PLANE_TRANSPORT_ENV, ClusterPeerConfig, ControlPlaneConfig,
    ControlPlaneError, ControlPlaneHandle, ControlPlaneMode, ControlPlaneState,
    ControlTimingsPreset, ControlTransportMode, PeerDirectory, PeerEndpoint, RaftDialFuture,
    RaftDialer, RaftServiceHealth, RaftServiceState, SwappableRaftDialer,
};
use crate::pen_links::Bindings;

use super::test_cluster::{InProcClusterRouter, InProcDialer, fast_timings};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvRestore {
    prev: Option<std::ffi::OsString>,
}

impl EnvRestore {
    fn set(val: Option<&str>) -> Self {
        let prev = std::env::var_os(CONTROL_PLANE_ENV);
        // SAFETY: Serialized across tests via ENV_LOCK.
        unsafe {
            match val {
                Some(v) => std::env::set_var(CONTROL_PLANE_ENV, v),
                None => std::env::remove_var(CONTROL_PLANE_ENV),
            }
        }
        Self { prev }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        // SAFETY: Serialized across tests via ENV_LOCK.
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var(CONTROL_PLANE_ENV, v),
                None => std::env::remove_var(CONTROL_PLANE_ENV),
            }
        }
    }
}

fn sample_prevote_request(sender: NodeId) -> RaftRequest {
    let req: RaftRequest = serde_json::from_value(serde_json::json!({
        "lineage": { "n": 1, "id": "" },
        "rpc": {
            "type": "preVote",
            "body": {
                "vote": {
                    "leader_id": { "term": 1, "node_id": sender },
                    "committed": false
                },
                "last_log_id": null
            }
        }
    }))
    .expect("valid preVote RaftRequest JSON");
    assert_eq!(req.sender(), sender);
    req
}

async fn write_wire_request<W: tokio::io::AsyncWrite + Unpin>(
    w: &mut W,
    id: u64,
    req: &RaftRequest,
) {
    let body = serde_json::to_vec(&serde_json::json!({ "id": id, "req": req })).unwrap();
    w.write_u32(body.len() as u32).await.unwrap();
    w.write_all(&body).await.unwrap();
    w.flush().await.unwrap();
}

#[test]
fn config_from_env_defaults_and_resumes_existing_cluster() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let tmp = tempfile::tempdir().unwrap();

    // Unset production mode starts the automatic control plane.
    {
        let _env = EnvRestore::set(None);
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m1".into());
        assert_eq!(cfg.mode, ControlPlaneMode::Auto);
    }

    // Explicit opt-in values => Standalone.
    for v in ["1", "true", "standalone", "ON"] {
        let _env = EnvRestore::set(Some(v));
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m1".into());
        assert_eq!(cfg.mode, ControlPlaneMode::Standalone, "env={v}");
    }

    // Create cluster.json: unset env resumes as Standalone, explicit "0"/"false"/"off" stays Disabled.
    let dir = ControlDir::open(tmp.path()).unwrap();
    dir.save_cluster(&ClusterInfo {
        v: 1,
        cluster_id: "cluster-a".into(),
        lineage: LineageId::first(),
        node_id: 1,
        machine: "m1".into(),
        superseded_by: None,
    })
    .unwrap();

    {
        let _env = EnvRestore::set(None);
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m1".into());
        assert_eq!(cfg.mode, ControlPlaneMode::Standalone);
    }

    for v in ["0", "false", "off"] {
        let _env = EnvRestore::set(Some(v));
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m1".into());
        assert_eq!(cfg.mode, ControlPlaneMode::Disabled, "env={v}");
    }
}

#[tokio::test]
async fn disabled_handle_does_zero_disk_io_and_refuses_operations() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = ControlPlaneConfig::disabled(tmp.path().to_path_buf(), "m1".into());
    let handle = ControlPlaneHandle::start(cfg).await.unwrap();

    assert_eq!(handle.state(), ControlPlaneState::Disabled);
    assert!(!handle.is_active());
    assert!(!handle.is_superseded());
    assert!(handle.node().is_none());
    assert!(
        !tmp.path().join("control").exists(),
        "disabled mode must perform zero disk IO"
    );

    let health = handle.health_snapshot().await;
    assert_eq!(health.state, ControlPlaneState::Disabled);
    assert!(!health.is_leader);
    assert_eq!(health.voters, 0);

    assert!(matches!(
        handle
            .propose(Command::SetHome {
                machine: "m1".into()
            })
            .await,
        Err(ControlPlaneError::Inactive(_))
    ));
    assert!(matches!(
        handle.add_learner(2, "m2").await,
        Err(ControlPlaneError::Inactive(_))
    ));
    assert!(matches!(
        handle.wait_for_leader(Duration::from_millis(50)).await,
        Err(ControlPlaneError::Inactive(_))
    ));

    // Incoming stream is dropped immediately when disabled.
    let (mut client, server) = tokio::io::duplex(1024);
    handle
        .serve_verified_stream(
            "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            server,
            std::future::pending(),
        )
        .await;
    let mut buf = [0u8; 8];
    assert_eq!(client.read(&mut buf).await.unwrap(), 0);
}

#[tokio::test]
async fn standalone_bootstrap_proposes_lease_and_resumes_across_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = ControlPlaneConfig::standalone(tmp.path().to_path_buf(), "machine-home".into());
    cfg.timings = fast_timings();

    let handle = ControlPlaneHandle::start(cfg.clone()).await.unwrap();
    assert!(handle.is_active());
    let leader = handle
        .wait_for_leader(Duration::from_secs(5))
        .await
        .expect("single voter elects leader");
    assert_eq!(leader, 1);

    let health = handle.health_snapshot().await;
    assert_eq!(health.state, ControlPlaneState::Active);
    assert!(health.term.unwrap_or(0) >= 1);
    assert!(health.is_leader);
    assert_eq!(health.leader_node_id, Some(1));
    assert_eq!(health.leader_machine.as_deref(), Some("machine-home"));
    assert_eq!(health.voters, 1);
    assert_eq!(health.learners, 0);
    assert_eq!(health.members.len(), 1);
    assert!(health.control_status.is_some());
    let cluster_id = health.cluster_id.clone().expect("cluster_id set");

    let (_idx, resp) = handle
        .propose(Command::LeaseAcquire {
            key: "bot:alpha".into(),
            holder: "machine-home".into(),
            ttl_ms: 60_000,
        })
        .await
        .expect("lease acquire succeeds");
    let fence = match resp {
        Response::LeaseGranted { fence, .. } => fence,
        other => panic!("expected LeaseGranted, got {other:?}"),
    };

    handle.shutdown().await;
    assert_eq!(handle.state(), ControlPlaneState::Stopped);

    // Restart on the same data_dir and verify cluster identity and lease persist.
    let resumed = ControlPlaneHandle::start(cfg).await.unwrap();
    let resumed_leader = resumed
        .wait_for_leader(Duration::from_secs(5))
        .await
        .expect("resumed voter elects leader");
    assert_eq!(resumed_leader, 1);

    let resumed_health = resumed.health_snapshot().await;
    assert_eq!(
        resumed_health.cluster_id.as_deref(),
        Some(cluster_id.as_str())
    );
    assert_eq!(resumed_health.node_id, Some(1));

    let held_fence = resumed
        .node()
        .expect("active node")
        .read(|state| state.leases.get("bot:alpha").map(|l| l.fence))
        .await;
    assert_eq!(held_fence, Some(fence));

    resumed.shutdown().await;
}

#[tokio::test]
async fn superseded_cluster_json_fails_closed_on_start() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = ControlDir::open(tmp.path()).unwrap();
    let newer = LineageId {
        n: 2,
        id: "new-home-promotion".into(),
    };
    dir.save_cluster(&ClusterInfo {
        v: 1,
        cluster_id: "cluster-old".into(),
        lineage: LineageId::first(),
        node_id: 1,
        machine: "m1".into(),
        superseded_by: Some(newer.clone()),
    })
    .unwrap();

    let cfg = ControlPlaneConfig::standalone(tmp.path().to_path_buf(), "m1".into());
    let handle = ControlPlaneHandle::start(cfg).await.unwrap();

    assert_eq!(handle.state(), ControlPlaneState::Superseded);
    assert!(handle.is_superseded());
    assert!(!handle.is_active());
    assert!(handle.node().is_none());

    let health = handle.health_snapshot().await;
    assert_eq!(health.state, ControlPlaneState::Superseded);
    assert_eq!(health.superseded_by.as_ref(), Some(&newer));
    assert_eq!(health.cluster_id.as_deref(), Some("cluster-old"));

    let err = handle
        .propose(Command::SetHome {
            machine: "m1".into(),
        })
        .await
        .expect_err("superseded node must refuse writes");
    assert!(matches!(err, ControlPlaneError::Superseded(ref id) if id == &newer));
}

#[tokio::test]
async fn peer_directory_resolves_targets_senders_and_fails_closed_on_departure() {
    let peers = PeerDirectory::new();
    let bindings = Bindings::in_memory();
    let pen_a = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let pen_b = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let pen_c = "cccccccccccccccccccccccccc";
    let key_old = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
    let key_new = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";

    // Explicit peer endpoint without snapshot attached falls back to endpoint noise_pub.
    peers.upsert_peer(PeerEndpoint {
        node_id: 2,
        machine_id: "dev-a".into(),
        pen_node_id: pen_a.into(),
        noise_pub: Some(key_old.into()),
    });
    assert_eq!(
        peers.resolve_target(2, "dev-a", Some(&bindings)),
        Some(ServiceTarget {
            node_id: pen_a.into(),
            noise_pub: key_old.into(),
        })
    );

    // Replacing endpoint cleans up old pen_node_id/machine_id indexes.
    peers.upsert_peer(PeerEndpoint {
        node_id: 2,
        machine_id: "dev-a-renamed".into(),
        pen_node_id: pen_b.into(),
        noise_pub: Some(key_old.into()),
    });
    assert_eq!(
        peers.resolve_sender_node_id(pen_a, None, |_| None),
        None,
        "stale pen_node_id mapping must be cleared"
    );
    assert_eq!(peers.resolve_sender_node_id(pen_b, None, |_| None), Some(2));

    // Bindings fallback works for both target and sender resolution.
    bindings
        .check_and_bind("dev-c", pen_c, "2026-12-01T00:00:00Z")
        .unwrap();
    assert_eq!(
        peers.resolve_sender_node_id(pen_c, Some(&bindings), |dev| {
            (dev == "dev-c").then_some(3)
        }),
        Some(3)
    );
    assert_eq!(
        peers.resolve_sender_node_id("zzzzzzzzzzzzzzzzzzzzzzzzzz", Some(&bindings), |_| Some(9)),
        None,
        "unknown Pen node must fail closed"
    );

    // Live snapshot refreshes noise_pub and enforces active membership (fail closed on departure).
    peers.sync_snapshot_members(
        &[
            SnapshotMember {
                node_id: pen_b.into(),
                noise_pub: key_new.into(),
                name: "Peer B".into(),
                online: true,
            },
            SnapshotMember {
                node_id: pen_c.into(),
                noise_pub: key_new.into(),
                name: "Peer C".into(),
                online: true,
            },
        ],
        &bindings,
    );
    assert_eq!(
        peers.resolve_target(2, "dev-a-renamed", Some(&bindings)),
        Some(ServiceTarget {
            node_id: pen_b.into(),
            noise_pub: key_new.into(),
        })
    );
    assert_eq!(
        peers.resolve_target(3, "dev-c", Some(&bindings)),
        Some(ServiceTarget {
            node_id: pen_c.into(),
            noise_pub: key_new.into(),
        })
    );

    // Peer B leaves snapshot -> fail closed even though PeerEndpoint still exists.
    peers.sync_snapshot_members(
        &[SnapshotMember {
            node_id: pen_c.into(),
            noise_pub: key_new.into(),
            name: "Peer C".into(),
            online: true,
        }],
        &bindings,
    );
    assert_eq!(
        peers.resolve_target(2, "dev-a-renamed", Some(&bindings)),
        None,
        "departed member must fail closed while snapshot is attached"
    );

    // Detaching snapshot restores fallback to PeerEndpoint; removing pen node clears it.
    peers.clear_snapshot_members();
    assert!(
        peers
            .resolve_target(2, "dev-a-renamed", Some(&bindings))
            .is_some()
    );
    peers.remove_pen_node(pen_b);
    assert_eq!(
        peers.resolve_target(2, "dev-a-renamed", Some(&bindings)),
        None
    );

    // SwappableRaftDialer returns NotConnected when detached and delegates when attached.
    struct DummyDialer;
    impl RaftDialer for DummyDialer {
        fn dial(&self, _target: NodeId, _addr: &str) -> RaftDialFuture {
            Box::pin(async move {
                let (a, _b) = tokio::io::duplex(64);
                Ok(Box::pin(a) as BoxedRaftStream)
            })
        }
    }
    let swappable = SwappableRaftDialer::new();
    assert!(!swappable.is_attached());
    let err = match swappable.dial(2, "dev-a").await {
        Ok(_) => panic!("expected NotConnected when detached"),
        Err(err) => err,
    };
    assert_eq!(err.kind(), io::ErrorKind::NotConnected);
    swappable.set(Arc::new(DummyDialer));
    assert!(swappable.is_attached());
    assert!(swappable.dial(2, "dev-a").await.is_ok());
    swappable.clear();
    assert!(!swappable.is_attached());
}

#[tokio::test]
async fn serve_verified_stream_drops_on_sender_spoof_and_revocation() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = ControlPlaneConfig::standalone(tmp.path().to_path_buf(), "m1".into());
    cfg.timings = fast_timings();
    let handle = ControlPlaneHandle::start(cfg).await.unwrap();
    handle
        .wait_for_leader(Duration::from_secs(5))
        .await
        .expect("leader elected");

    let caller_pen = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    handle.peers().upsert_peer(PeerEndpoint {
        node_id: 2,
        machine_id: "m2".into(),
        pen_node_id: caller_pen.into(),
        noise_pub: None,
    });

    // 1. Sender spoofing (verified caller is node 2, request claims sender 99) -> immediate drop, zero bytes replied.
    let (mut client, server) = tokio::io::duplex(4096);
    let serve_task = {
        let handle = handle.clone();
        tokio::spawn(async move {
            handle
                .serve_verified_stream(caller_pen.into(), server, std::future::pending())
                .await;
        })
    };
    write_wire_request(&mut client, 1, &sample_prevote_request(99)).await;

    let mut reply_buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), client.read_to_end(&mut reply_buf))
        .await
        .expect("stream must close promptly on sender spoof")
        .unwrap();
    assert!(
        reply_buf.is_empty(),
        "spoofed request must get zero reply bytes"
    );
    tokio::time::timeout(Duration::from_secs(2), serve_task)
        .await
        .expect("serve_verified_stream must exit")
        .unwrap();

    // 2. Valid sender (node 2) receives a framed response, and then revocation closes the stream immediately.
    let (mut client, server) = tokio::io::duplex(4096);
    let (revoke_tx, revoke_rx) = oneshot::channel::<()>();
    let serve_task = {
        let handle = handle.clone();
        tokio::spawn(async move {
            handle
                .serve_verified_stream(caller_pen.into(), server, async move {
                    let _ = revoke_rx.await;
                })
                .await;
        })
    };
    write_wire_request(&mut client, 7, &sample_prevote_request(2)).await;
    let resp_len = tokio::time::timeout(Duration::from_secs(2), client.read_u32())
        .await
        .expect("valid sender gets framed reply")
        .unwrap() as usize;
    let mut resp_body = vec![0u8; resp_len];
    client.read_exact(&mut resp_body).await.unwrap();
    let frame: serde_json::Value = serde_json::from_slice(&resp_body).unwrap();
    assert_eq!(frame["id"], 7);
    assert!(frame["res"].is_object());

    // Revoke peer -> stream closes promptly.
    revoke_tx.send(()).unwrap();
    let mut tail = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), client.read_to_end(&mut tail))
        .await
        .expect("revocation must close stream promptly")
        .unwrap();
    assert!(tail.is_empty());
    tokio::time::timeout(Duration::from_secs(2), serve_task)
        .await
        .expect("serve_verified_stream must exit on revoke")
        .unwrap();

    handle.shutdown().await;
}

#[tokio::test]
async fn shutdown_is_idempotent_and_transitions_to_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = ControlPlaneConfig::standalone(tmp.path().to_path_buf(), "m1".into());
    cfg.timings = fast_timings();
    let handle = ControlPlaneHandle::start(cfg).await.unwrap();
    handle
        .wait_for_leader(Duration::from_secs(5))
        .await
        .expect("leader elected");

    let caller_pen = "cccccccccccccccccccccccccc";
    handle.peers().upsert_peer(PeerEndpoint {
        node_id: 2,
        machine_id: "m2".into(),
        pen_node_id: caller_pen.into(),
        noise_pub: None,
    });
    let (mut client, server) = tokio::io::duplex(1024);
    let serve_task = {
        let handle = handle.clone();
        tokio::spawn(async move {
            handle
                .serve_verified_stream(caller_pen.into(), server, std::future::pending())
                .await;
        })
    };

    handle.shutdown().await;
    assert_eq!(handle.state(), ControlPlaneState::Stopped);
    assert!(!handle.is_active());
    assert!(handle.node().is_none());
    assert_eq!(
        handle.health_snapshot().await.state,
        ControlPlaneState::Stopped
    );

    // Active incoming stream closed by shutdown.
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), client.read_to_end(&mut buf))
        .await
        .expect("shutdown closes open stream")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), serve_task)
        .await
        .expect("serve task ends on shutdown")
        .unwrap();

    // Second shutdown is a clean no-op.
    handle.shutdown().await;
    assert_eq!(handle.state(), ControlPlaneState::Stopped);
}

#[tokio::test]
async fn peer_bound_to_local_device_id_is_refused_and_cannot_spoof_self_node() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = ControlPlaneConfig::standalone(tmp.path().to_path_buf(), "local-dev-1".into());
    cfg.timings = fast_timings();
    let handle = ControlPlaneHandle::start(cfg).await.unwrap();
    handle
        .wait_for_leader(Duration::from_secs(5))
        .await
        .expect("leader elected");

    // Simulate a compromised mesh member claiming this host's own device id in TOFU Bindings
    // (review P2-1). Resolution must refuse self-machine/self-node bindings and drop the stream.
    let rogue_pen = "dddddddddddddddddddddddddd";
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind("local-dev-1", rogue_pen, "2026-12-01T00:00:00Z")
        .unwrap();
    handle.set_bindings(Some(bindings));

    assert_eq!(
        handle.resolve_caller_node_id(rogue_pen),
        None,
        "peer bound to local device id must never resolve to local Raft node id"
    );

    let (mut client, server) = tokio::io::duplex(4096);
    let serve_task = {
        let handle = handle.clone();
        tokio::spawn(async move {
            handle
                .serve_verified_stream(rogue_pen.into(), server, std::future::pending())
                .await;
        })
    };

    let _ = write_wire_request(&mut client, 1, &sample_prevote_request(1)).await;
    let mut reply = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(2), client.read_to_end(&mut reply))
        .await
        .expect("rogue stream closes promptly")
        .unwrap();
    assert_eq!(read, 0, "rogue peer posing as self node must get no reply");
    tokio::time::timeout(Duration::from_secs(2), serve_task)
        .await
        .expect("serve task ends")
        .unwrap();

    // Even an explicit PeerEndpoint matching local node_id must be refused.
    handle.peers().upsert_peer(PeerEndpoint {
        node_id: 1,
        machine_id: "other-machine".into(),
        pen_node_id: rogue_pen.into(),
        noise_pub: None,
    });
    assert_eq!(
        handle.resolve_caller_node_id(rogue_pen),
        None,
        "explicit endpoint claiming local Raft node id must be refused"
    );

    handle.shutdown().await;
}

struct MultiEnvRestore {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl MultiEnvRestore {
    fn set(pairs: &[(&'static str, Option<&str>)]) -> Self {
        let mut saved = Vec::with_capacity(pairs.len());
        for &(key, val) in pairs {
            saved.push((key, std::env::var_os(key)));
            // SAFETY: Serialized across tests via ENV_LOCK.
            unsafe {
                match val {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
        Self { saved }
    }
}

impl Drop for MultiEnvRestore {
    fn drop(&mut self) {
        // SAFETY: Serialized across tests via ENV_LOCK.
        unsafe {
            for (key, prev) in &self.saved {
                match prev {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

#[test]
fn config_from_env_supports_cluster_mode_peers_and_dynamic_direct_vs_relay_timings() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let tmp = tempfile::tempdir().unwrap();

    // 1. Cluster mode with direct voters + relay learner => Auto selects direct timings.
    {
        let _env = MultiEnvRestore::set(&[
            (CONTROL_PLANE_ENV, Some("cluster")),
            (CONTROL_PLANE_CLUSTER_ID_ENV, Some("cluster-prod")),
            (CONTROL_PLANE_NODE_ID_ENV, Some("2")),
            (CONTROL_PLANE_BOOTSTRAP_ENV, Some("cluster")),
            (
                CONTROL_PLANE_PEERS_ENV,
                Some(
                    "1:m1:aaaaaaaaaaaaaaaaaaaaaaaaaa:direct:voter,3:m3:cccccccccccccccccccccccccc:direct:voter,4:m4:dddddddddddddddddddddddddd:relay:learner",
                ),
            ),
            (CONTROL_PLANE_TRANSPORT_ENV, Some("auto")),
            (CONTROL_PLANE_CAMPAIGN_ENV, Some("witness")),
        ]);
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m2".into());
        assert_eq!(
            cfg.mode,
            ControlPlaneMode::ClusterMember {
                node_id: 2,
                cluster_id: "cluster-prod".into(),
                bootstrap_single_voter: false,
            }
        );
        assert!(cfg.bootstrap_initial_voters);
        assert!(!cfg.campaign, "witness disables campaigning");
        assert_eq!(cfg.initial_peers.len(), 3);
        assert_eq!(
            cfg.timings,
            ControlTimings::direct(),
            "relay learner must not force relay timings when all voters are direct"
        );
    }

    // 2. Any relay voter in Auto mode selects ControlTimings::relay() via ControlTimings::for_voter_paths.
    {
        let _env = MultiEnvRestore::set(&[
            (CONTROL_PLANE_ENV, Some("cluster")),
            (CONTROL_PLANE_CLUSTER_ID_ENV, Some("cluster-relay")),
            (CONTROL_PLANE_NODE_ID_ENV, Some("1")),
            (CONTROL_PLANE_BOOTSTRAP_ENV, Some("single")),
            (
                CONTROL_PLANE_PEERS_ENV,
                Some(
                    "2:m2:bbbbbbbbbbbbbbbbbbbbbbbbbb:direct:voter,3:m3:cccccccccccccccccccccccccc:relay:voter",
                ),
            ),
            (CONTROL_PLANE_TRANSPORT_ENV, Some("auto")),
            (CONTROL_PLANE_CAMPAIGN_ENV, None),
        ]);
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m1".into());
        assert_eq!(
            cfg.mode,
            ControlPlaneMode::ClusterMember {
                node_id: 1,
                cluster_id: "cluster-relay".into(),
                bootstrap_single_voter: true,
            }
        );
        assert!(!cfg.bootstrap_initial_voters);
        assert!(cfg.campaign);
        assert_eq!(cfg.timings, ControlTimings::relay());
    }

    // 3. Explicit transport override (`relay` vs `direct`) overrides Auto.
    {
        let _env = MultiEnvRestore::set(&[
            (CONTROL_PLANE_ENV, Some("standalone")),
            (CONTROL_PLANE_TRANSPORT_ENV, Some("relay")),
            (CONTROL_PLANE_PEERS_ENV, None),
        ]);
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m1".into());
        assert_eq!(cfg.transport_mode, ControlTransportMode::Relay);
        assert_eq!(cfg.timings, ControlTimings::relay());
    }
    {
        let _env = MultiEnvRestore::set(&[
            (CONTROL_PLANE_ENV, Some("cluster")),
            (CONTROL_PLANE_NODE_ID_ENV, Some("1")),
            (
                CONTROL_PLANE_PEERS_ENV,
                Some("2:m2:bbbbbbbbbbbbbbbbbbbbbbbbbb:relay:voter"),
            ),
            (CONTROL_PLANE_TRANSPORT_ENV, Some("direct")),
        ]);
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m1".into());
        assert_eq!(cfg.config_error, None);
        assert_eq!(cfg.transport_mode, ControlTransportMode::Direct);
        assert_eq!(cfg.timings, ControlTimings::direct());
    }
}

#[tokio::test]
async fn multi_node_bootstrap_leadership_failover_and_dynamic_timings_health() {
    let dir1 = tempfile::tempdir().unwrap();
    let dir2 = tempfile::tempdir().unwrap();
    let dir3 = tempfile::tempdir().unwrap();

    // Even voter count fails closed during initial multi-voter bootstrap.
    let bad_dir = tempfile::tempdir().unwrap();
    let bad_cfg = ControlPlaneConfig::cluster_member(
        bad_dir.path().to_path_buf(),
        "m1".into(),
        1,
        "c-bad",
        false,
    )
    .with_peers(vec![
        ClusterPeerConfig::new(2, "m2").with_pen_node_id("bbbbbbbbbbbbbbbbbbbbbbbbbb"),
    ])
    .with_bootstrap_initial_voters(true);
    assert!(matches!(
        ControlPlaneHandle::start(bad_cfg).await,
        Err(ControlPlaneError::Initialize(_))
    ));

    let router = Arc::new(InProcClusterRouter::default());
    let pen1 = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let pen2 = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let pen3 = "cccccccccccccccccccccccccc";

    let all_peers = vec![
        ClusterPeerConfig::new(1, "m1")
            .with_pen_node_id(pen1)
            .with_path(VoterPath::Direct),
        ClusterPeerConfig::new(2, "m2")
            .with_pen_node_id(pen2)
            .with_path(VoterPath::Direct),
        ClusterPeerConfig::new(3, "m3")
            .with_pen_node_id(pen3)
            .with_path(VoterPath::Direct),
    ];

    let mut cfg1 = ControlPlaneConfig::cluster_member(
        dir1.path().to_path_buf(),
        "m1".into(),
        1,
        "cluster-multi",
        false,
    )
    .with_peers(all_peers.clone())
    .with_bootstrap_initial_voters(true);
    cfg1.timings = fast_timings();

    let mut cfg2 = ControlPlaneConfig::cluster_member(
        dir2.path().to_path_buf(),
        "m2".into(),
        2,
        "cluster-multi",
        false,
    )
    .with_peers(all_peers.clone());
    cfg2.timings = fast_timings();

    let mut cfg3 = ControlPlaneConfig::cluster_member(
        dir3.path().to_path_buf(),
        "m3".into(),
        3,
        "cluster-multi",
        false,
    )
    .with_peers(all_peers);
    cfg3.timings = fast_timings();

    // Start followers 2 and 3 first, then register all three before bootstrapping node 1.
    let node2 = ControlPlaneHandle::start_with_dialer(
        cfg2,
        Arc::new(InProcDialer {
            caller_pen_node_id: pen2.into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();
    let node3 = ControlPlaneHandle::start_with_dialer(
        cfg3,
        Arc::new(InProcDialer {
            caller_pen_node_id: pen3.into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();
    router.register(2, node2.clone());
    router.register(3, node3.clone());

    let node1 = ControlPlaneHandle::start_with_dialer(
        cfg1,
        Arc::new(InProcDialer {
            caller_pen_node_id: pen1.into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();
    router.register(1, node1.clone());

    let initial_leader = node1
        .wait_for_leader(Duration::from_secs(10))
        .await
        .expect("3-node cluster elects a leader");
    assert!(matches!(initial_leader, 1..=3));

    // Wait for all 3 nodes to agree on leader and 3 voters.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let h1 = node1.health_snapshot().await;
        let h2 = node2.health_snapshot().await;
        let h3 = node3.health_snapshot().await;
        if h1.voters == 3
            && h2.voters == 3
            && h3.voters == 3
            && h1.leader_node_id.is_some()
            && h2.leader_node_id == h1.leader_node_id
            && h3.leader_node_id == h1.leader_node_id
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "3-node cluster did not converge: h1={h1:?}, h2={h2:?}, h3={h3:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // Verify voter_pen_node_ids resolves remote voters and dynamic peer path updates recommended timings.
    let remote_voters = node1.voter_pen_node_ids(None);
    assert!(remote_voters.contains(pen2));
    assert!(remote_voters.contains(pen3));
    assert!(!remote_voters.contains(pen1));

    assert_eq!(node1.recommended_timings(), ControlTimings::direct());
    node1.observe_peer_paths([(pen3.to_owned(), VoterPath::Relay)]);
    assert_eq!(node1.recommended_timings(), ControlTimings::relay());
    assert!(node1.restart_required_for_timings());

    node1.set_raft_service_health(Some(RaftServiceHealth::registered(1)));
    let h1 = node1.health_snapshot().await;
    assert_eq!(h1.timings_preset, Some(ControlTimingsPreset::Custom));
    assert_eq!(
        h1.recommended_timings_preset,
        Some(ControlTimingsPreset::Relay)
    );
    assert_eq!(
        h1.raft_service
            .as_ref()
            .map(|r| (r.state, r.reconnect_attempts)),
        Some((RaftServiceState::Registered, 1))
    );

    // Propose a command on the current leader and verify failover when that leader shuts down.
    let leader_id = h1.leader_node_id.expect("leader");
    let leader_handle = match leader_id {
        1 => &node1,
        2 => &node2,
        _ => &node3,
    };
    let (_, resp) = leader_handle
        .propose(Command::SetHome {
            machine: "m1".into(),
        })
        .await
        .expect("propose on leader succeeds");
    assert_eq!(resp, Response::HomeSet);

    // Shut down the leader and confirm the remaining 2 voters elect a new leader.
    router.unregister(leader_id);
    leader_handle.shutdown().await;

    let survivors: Vec<(NodeId, &Arc<ControlPlaneHandle>)> =
        [(1u64, &node1), (2u64, &node2), (3u64, &node3)]
            .into_iter()
            .filter(|(id, _)| *id != leader_id)
            .collect();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let new_leader = loop {
        let mut elected = None;
        for (_, h) in &survivors {
            let snap = h.health_snapshot().await;
            if let Some(lid) = snap.leader_node_id
                && lid != leader_id
            {
                elected = Some(lid);
                break;
            }
        }
        if let Some(lid) = elected {
            break lid;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "remaining 2 voters did not elect a new leader after node {leader_id} shutdown"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    };
    assert_ne!(new_leader, leader_id);

    for (_, h) in survivors {
        h.shutdown().await;
    }
}

#[tokio::test]
async fn cluster_mode_missing_node_id_fails_closed_and_unjoined_follower_has_no_fabricated_voters()
{
    let tmp = tempfile::tempdir().unwrap();

    // 1. Missing GOAT2_CONTROL_PLANE_NODE_ID in cluster mode without cluster.json fails closed
    //    and writes no cluster.json.
    let cfg = {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = MultiEnvRestore::set(&[
            (CONTROL_PLANE_ENV, Some("cluster")),
            (CONTROL_PLANE_CLUSTER_ID_ENV, Some("c-missing-id")),
            (CONTROL_PLANE_NODE_ID_ENV, None),
            (CONTROL_PLANE_BOOTSTRAP_ENV, None),
            (CONTROL_PLANE_PEERS_ENV, None),
        ]);
        ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m-fresh".into())
    };
    assert!(cfg.config_error.is_some());
    assert!(matches!(
        ControlPlaneHandle::start(cfg).await,
        Err(ControlPlaneError::Initialize(_))
    ));
    assert!(
        !tmp.path().join("control").join("cluster.json").exists(),
        "fail-closed missing node id must not write cluster.json"
    );

    // 2. An existing cluster.json resumes cleanly even when GOAT2_CONTROL_PLANE_NODE_ID is unset.
    let dir = ControlDir::open(tmp.path()).unwrap();
    dir.save_cluster(&ClusterInfo {
        v: 1,
        cluster_id: "c-existing".into(),
        lineage: LineageId::first(),
        node_id: 2,
        machine: "m-existing".into(),
        superseded_by: None,
    })
    .unwrap();
    let mut resume_cfg = {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = MultiEnvRestore::set(&[
            (CONTROL_PLANE_ENV, Some("cluster")),
            (CONTROL_PLANE_NODE_ID_ENV, None),
            (
                CONTROL_PLANE_PEERS_ENV,
                Some(
                    "1:m1:aaaaaaaaaaaaaaaaaaaaaaaaaa:direct:voter,3:m3:cccccccccccccccccccccccccc:direct:voter",
                ),
            ),
        ]);
        ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m-existing".into())
    };
    assert_eq!(resume_cfg.config_error, None);
    resume_cfg.timings = fast_timings();
    let resumed = ControlPlaneHandle::start(resume_cfg).await.unwrap();
    // Unjoined follower must NOT fabricate voter_ids from configured env peers before real Raft membership commits.
    assert!(
        resumed.voter_node_ids().is_empty(),
        "unjoined follower must not pre-seed voter_ids from env peers: {:?}",
        resumed.voter_node_ids()
    );
    resumed.shutdown().await;
}

#[tokio::test]
async fn leader_background_peer_sync_converges_three_node_cluster_automatically() {
    let dir1 = tempfile::tempdir().unwrap();
    let dir2 = tempfile::tempdir().unwrap();
    let dir3 = tempfile::tempdir().unwrap();

    let router = Arc::new(InProcClusterRouter::default());
    let pen1 = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let pen2 = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let pen3 = "cccccccccccccccccccccccccc";

    let all_peers = vec![
        ClusterPeerConfig::new(1, "m1")
            .with_pen_node_id(pen1)
            .with_path(VoterPath::Direct),
        ClusterPeerConfig::new(2, "m2")
            .with_pen_node_id(pen2)
            .with_path(VoterPath::Direct),
        ClusterPeerConfig::new(3, "m3")
            .with_pen_node_id(pen3)
            .with_path(VoterPath::Direct),
    ];

    // Node 1 bootstraps as a single voter with configured peers; background leader peer sync
    // must automatically add nodes 2 & 3 as learners and promote all 3 to voters with zero manual calls.
    let mut cfg1 = ControlPlaneConfig::cluster_member(
        dir1.path().to_path_buf(),
        "m1".into(),
        1,
        "cluster-auto-sync",
        true,
    )
    .with_peers(all_peers.clone());
    cfg1.timings = fast_timings();

    let mut cfg2 = ControlPlaneConfig::cluster_member(
        dir2.path().to_path_buf(),
        "m2".into(),
        2,
        "cluster-auto-sync",
        false,
    )
    .with_peers(all_peers.clone());
    cfg2.timings = fast_timings();

    let mut cfg3 = ControlPlaneConfig::cluster_member(
        dir3.path().to_path_buf(),
        "m3".into(),
        3,
        "cluster-auto-sync",
        false,
    )
    .with_peers(all_peers);
    cfg3.timings = fast_timings();

    let node2 = ControlPlaneHandle::start_with_dialer(
        cfg2,
        Arc::new(InProcDialer {
            caller_pen_node_id: pen2.into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();
    let node3 = ControlPlaneHandle::start_with_dialer(
        cfg3,
        Arc::new(InProcDialer {
            caller_pen_node_id: pen3.into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();
    router.register(2, node2.clone());
    router.register(3, node3.clone());

    let node1 = ControlPlaneHandle::start_with_dialer(
        cfg1,
        Arc::new(InProcDialer {
            caller_pen_node_id: pen1.into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();
    router.register(1, node1.clone());

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let h1 = node1.health_snapshot().await;
        let h2 = node2.health_snapshot().await;
        let h3 = node3.health_snapshot().await;
        if h1.voters == 3 && h2.voters == 3 && h3.voters == 3 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "background leader peer sync did not converge to 3 voters: h1={h1:?}, h2={h2:?}, h3={h3:?}"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    node1.shutdown().await;
    node2.shutdown().await;
    node3.shutdown().await;
}

fn auto_config(tmp: &tempfile::TempDir, machine: &str) -> ControlPlaneConfig {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let _env = EnvRestore::set(None);
    let mut cfg = ControlPlaneConfig::from_env(tmp.path().to_owned(), machine.into());
    cfg.timings = fast_timings();
    cfg
}

#[test]
fn auto_opt_out_never_opens_the_control_directory() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    for mode in ["0", "FALSE", " Off "] {
        let tmp = tempfile::tempdir().unwrap();
        let _env = EnvRestore::set(Some(mode));
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_owned(), "m1".into());
        assert_eq!(cfg.mode, ControlPlaneMode::Disabled);
        assert!(!tmp.path().join("control").exists());
    }
}

async fn await_home(cp: &ControlPlaneHandle, machine: &str) {
    tokio::time::timeout(Duration::from_secs(8), async {
        let mut retry = tokio::time::interval(Duration::from_millis(20));
        while cp.fleet_home_device_id().as_deref() != Some(machine) {
            retry.tick().await;
        }
    })
    .await
    .expect("applied Home");
}

#[tokio::test]
async fn auto_solo_has_cluster_bound_home_and_restarts() {
    let tmp = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(auto_config(&tmp, "m1"))
        .await
        .unwrap();
    assert!(cp.is_active());
    await_home(&cp, "m1").await;
    let health = cp.health_snapshot().await;
    let node = cp.node().unwrap();
    assert_eq!(node.lineage().id, health.cluster_id.clone().unwrap());
    assert_eq!(&node.read(|s| s.lineage.clone()).await, node.lineage());
    assert_eq!(health.voters, 1);
    cp.shutdown().await;
    let resumed = ControlPlaneHandle::start(auto_config(&tmp, "m1"))
        .await
        .unwrap();
    await_home(&resumed, "m1").await;
    assert_eq!(resumed.node().unwrap().lineage(), node.lineage());
    resumed.shutdown().await;
}

#[tokio::test]
async fn auto_adopt_replaces_solo_in_place_then_restarts_as_a_learner() {
    let a_dir = tempfile::tempdir().unwrap();
    let b_dir = tempfile::tempdir().unwrap();
    let router = Arc::new(InProcClusterRouter::default());
    let dial = |caller: &str| {
        Arc::new(InProcDialer {
            caller_pen_node_id: caller.to_owned(),
            router: router.clone(),
        })
    };
    let a = ControlPlaneHandle::start_with_dialer(auto_config(&a_dir, "A"), dial("pen-a"))
        .await
        .unwrap();
    let b = ControlPlaneHandle::start_with_dialer(auto_config(&b_dir, "B"), dial("pen-b"))
        .await
        .unwrap();
    await_home(&a, "A").await;
    await_home(&b, "B").await;
    let old = b.node().unwrap();
    let leader = a.node().unwrap();
    let cluster = &leader.lineage().id;
    assert_ne!(old.lineage(), leader.lineage());
    let id = ControlPlaneHandle::auto_node_id(cluster, "B");
    let peer = ClusterPeerConfig::new(leader.id(), "A").with_pen_node_id("pen-a");
    let mut changed = b.watch_membership();
    let pool = b_dir.path().join("pool");
    std::fs::create_dir_all(&pool).unwrap();
    std::fs::write(pool.join("join.json"), b"old journal").unwrap();
    std::fs::write(pool.join("replica.json"), b"old replica").unwrap();
    b.adopt_learner(cluster, id, peer.clone()).await.unwrap();
    assert!(b.is_auto());
    assert_eq!(b.node().unwrap().lineage(), leader.lineage());
    assert!(b.voter_node_ids().is_empty());
    assert!(b.fleet_home_device_id().is_none());
    assert!(changed.has_changed().unwrap());
    changed.borrow_and_update();
    assert_eq!(b.resolve_caller_node_id("pen-a"), Some(leader.id()));
    assert!(
        old.propose(Command::SetHome {
            machine: "stale".into()
        })
        .await
        .is_err()
    );
    assert!(!pool.join("join.json").exists());
    assert!(!pool.join("replica.json").exists());
    b.adopt_learner(cluster, id, peer.clone()).await.unwrap();
    router.register(leader.id(), a.clone());
    router.register(id, b.clone());
    a.peers().upsert_peer(PeerEndpoint {
        node_id: id,
        machine_id: "B".into(),
        pen_node_id: "pen-b".into(),
        noise_pub: None,
    });
    tokio::time::timeout(Duration::from_secs(10), a.add_learner(id, "B"))
        .await
        .unwrap()
        .unwrap();
    await_home(&b, "A").await;
    assert_eq!(b.health_snapshot().await.learners, 1);
    assert!(changed.has_changed().unwrap());
    tokio::time::timeout(Duration::from_secs(8), async {
        let mut retry = tokio::time::interval(Duration::from_millis(20));
        while leader.read(|s| s.entry_format_of(id)).await != goat2_control::state::ENTRY_VERSION {
            retry.tick().await;
        }
    })
    .await
    .expect("the original dialer carries the learner's format acknowledgement");
    assert_eq!(
        std::fs::read(b_dir.path().join("control/replica.json")).unwrap(),
        b"old replica"
    );
    assert_eq!(
        std::fs::read(b_dir.path().join("control/join.json")).unwrap(),
        b"old journal"
    );
    std::fs::write(pool.join("join.json"), b"new journal").unwrap();
    b.shutdown().await;
    let resumed = ControlPlaneHandle::start_with_dialer(auto_config(&b_dir, "B"), dial("pen-b"))
        .await
        .unwrap();
    router.register(id, resumed.clone());
    await_home(&resumed, "A").await;
    assert_eq!(resumed.node().unwrap().id(), id);
    assert_eq!(
        std::fs::read(pool.join("join.json")).unwrap(),
        b"new journal"
    );
    assert_eq!(resumed.voter_node_ids(), [leader.id()].into());
    assert!(
        resumed
            .adopt_learner(&uuid::Uuid::new_v4().to_string(), id, peer)
            .await
            .is_err()
    );
    resumed.shutdown().await;
    a.shutdown().await;
    router.unregister(id);
    router.unregister(leader.id());
}

#[tokio::test]
async fn auto_restart_before_first_append_never_bootstraps_the_learner() {
    let tmp = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(auto_config(&tmp, "B"))
        .await
        .unwrap();
    await_home(&cp, "B").await;
    let cluster = uuid::Uuid::new_v4().to_string();
    let leader = ClusterPeerConfig::new(3, "A").with_pen_node_id("pen-a");
    cp.adopt_learner(&cluster, 4, leader).await.unwrap();
    cp.shutdown().await;
    let resumed = ControlPlaneHandle::start(auto_config(&tmp, "B"))
        .await
        .unwrap();
    assert_eq!(resumed.node().unwrap().lineage().id, cluster);
    assert!(
        !resumed
            .node()
            .unwrap()
            .raft()
            .is_initialized()
            .await
            .unwrap()
    );
    assert_eq!(resumed.resolve_caller_node_id("pen-a"), Some(3));
    assert!(resumed.fleet_home_device_id().is_none());
    resumed.shutdown().await;
}

#[tokio::test]
async fn auto_fake_and_invalid_identity_do_not_form_a_voter() {
    let tmp = tempfile::tempdir().unwrap();
    let fake_config = || {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = EnvRestore::set(None);
        ControlPlaneConfig::for_host(tmp.path().to_owned(), "A".into(), false)
    };
    let fake = ControlPlaneHandle::start(fake_config()).await.unwrap();
    assert_eq!(fake.state(), ControlPlaneState::Disabled);
    for invalid in ["", "local", " A", "A\nB"] {
        assert!(
            ControlPlaneHandle::start(auto_config(&tmp, invalid))
                .await
                .is_err()
        );
    }
    assert!(!tmp.path().join("control").exists());
    let dir = ControlDir::open(tmp.path()).unwrap();
    std::fs::write(dir.root().join("cluster.json"), b"{").unwrap();
    assert!(ControlPlaneHandle::start(fake_config()).await.is_err());
    assert!(
        ControlPlaneHandle::start(auto_config(&tmp, "A"))
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read(dir.root().join("cluster.json")).unwrap(),
        b"{"
    );
}

#[tokio::test]
async fn auto_retirement_recovers_forward_and_missing_selection_stays_fenced() {
    let tmp = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(auto_config(&tmp, "B"))
        .await
        .unwrap();
    await_home(&cp, "B").await;
    let cluster = uuid::Uuid::new_v4().to_string();
    let peer = ClusterPeerConfig::new(3, "A").with_pen_node_id("pen-a");
    assert!(cp.adopt_learner(&cluster, 3, peer.clone()).await.is_err());
    assert!(
        cp.adopt_learner("../invalid", 4, peer.clone())
            .await
            .is_err()
    );
    assert!(cp.is_active());
    let retired = tmp.path().join("control");
    let pool = tmp.path().join("pool");
    std::fs::create_dir(&pool).unwrap();
    std::fs::write(pool.join("join.json"), b"original").unwrap();
    // Force a failure after retirement but before the archive rename.
    std::fs::write(retired.join("join.json"), b"conflict").unwrap();
    assert!(cp.adopt_learner(&cluster, 4, peer).await.is_err());
    assert_eq!(cp.state(), ControlPlaneState::Failed);
    assert!(cp.node().is_none());
    assert!(
        cp.propose(Command::SetHome {
            machine: "B".into()
        })
        .await
        .is_err()
    );
    assert!(
        ControlPlaneHandle::start(auto_config(&tmp, "B"))
            .await
            .is_err()
    );
    std::fs::remove_file(retired.join("join.json")).unwrap();
    let resumed = ControlPlaneHandle::start(auto_config(&tmp, "B"))
        .await
        .unwrap();
    assert_eq!(resumed.node().unwrap().lineage().id, cluster);
    assert_eq!(
        std::fs::read(retired.join("join.json")).unwrap(),
        b"original"
    );
    assert!(retired.join("raft/log/log.jsonl").metadata().unwrap().len() > 0);
    resumed.shutdown().await;
    let selected = tmp
        .path()
        .join("auto-raft")
        .join(cluster)
        .join("control/cluster.json");
    let log = selected.parent().unwrap().join("raft/log/log.jsonl");
    std::fs::remove_file(&log).unwrap();
    assert!(
        ControlPlaneHandle::start(auto_config(&tmp, "B"))
            .await
            .is_err()
    );
    assert!(!log.exists(), "do not recreate a selected record's log");
    std::fs::remove_file(&selected).unwrap();
    assert!(
        ControlPlaneHandle::start(auto_config(&tmp, "B"))
            .await
            .is_err()
    );
    assert!(!selected.exists());
    assert!(
        ControlPlaneHandle::start(ControlPlaneConfig::standalone(
            tmp.path().to_owned(),
            "B".into()
        ))
        .await
        .is_err()
    );
}

#[tokio::test]
async fn auto_raft_stream_binds_both_ids_lineage_and_live_binding() {
    use super::transport::bind_auto;
    let tmp = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(auto_config(&tmp, "B"))
        .await
        .unwrap();
    await_home(&cp, "B").await;
    let cluster = uuid::Uuid::new_v4().to_string();
    let pen = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let peer = ClusterPeerConfig::new(3, "A").with_pen_node_id(pen);
    cp.adopt_learner(&cluster, 4, peer).await.unwrap();
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind("A", pen, "2026-12-14T00:00:00Z")
        .unwrap();
    cp.set_bindings(Some(bindings.clone()));
    cp.sync_pen_snapshot(
        &[SnapshotMember {
            node_id: pen.into(),
            noise_pub: "fixture".into(),
            name: "A".into(),
            online: true,
        }],
        &bindings,
    );
    let dial = || {
        let (client, server) = tokio::io::duplex(8192);
        let cp = cp.clone();
        tokio::spawn(async move {
            cp.serve_verified_stream(pen.into(), server, std::future::pending())
                .await;
        });
        client
    };
    let lineage = cp.node().unwrap().lineage().clone();
    let other = LineageId {
        n: 1,
        id: uuid::Uuid::new_v4().to_string(),
    };
    for (source, target, expected) in [(3, 5, &lineage), (6, 4, &lineage), (3, 4, &other)] {
        assert!(
            bind_auto(&mut dial(), expected, source, target, true)
                .await
                .is_err()
        );
    }
    for invalid in [other, LineageId { n: 2, id: cluster }] {
        let mut stream = dial();
        bind_auto(&mut stream, &lineage, 3, 4, true).await.unwrap();
        let mut request = sample_prevote_request(3);
        request.lineage = invalid;
        write_wire_request(&mut stream, 1, &request).await;
        let mut response = [0u8; 1];
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), stream.read(&mut response))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert!(cp.node().unwrap().superseded().borrow().is_none());
    }
    let (policy, _) =
        tokio::sync::watch::channel(std::collections::BTreeSet::from(["A".to_owned()]));
    let policy_check = policy.clone();
    cp.set_auto_peer_policy(move |machine| {
        policy_check
            .borrow()
            .contains(machine)
            .then(|| policy_check.subscribe())
    });
    let mut denied = dial();
    bind_auto(&mut denied, &lineage, 3, 4, true).await.unwrap();
    policy.send_modify(|peers| peers.clear());
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), denied.read(&mut [0u8; 1]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert_eq!(cp.resolve_caller_node_id(pen), None);
    policy.send_modify(|peers| {
        peers.insert("A".into());
    });
    let mut stream = dial();
    bind_auto(&mut stream, &lineage, 3, 4, true).await.unwrap();
    bindings.forget_device("A");
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), stream.read(&mut [0u8; 1]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert_eq!(cp.resolve_caller_node_id(pen), None);
    cp.shutdown().await;
}

#[tokio::test]
async fn auto_hub_cold_start_has_relay_budget_before_pen_reports_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _env = MultiEnvRestore::set(&[
            (CONTROL_PLANE_ENV, None),
            (CONTROL_PLANE_TRANSPORT_ENV, None),
            (CONTROL_PLANE_PEERS_ENV, None),
        ]);
        ControlPlaneConfig::from_env(tmp.path().to_owned(), "cold-node".into())
    };
    assert_eq!(cfg.mode, ControlPlaneMode::Auto);
    assert!(cfg.voter_paths().is_empty());
    assert_eq!(
        cfg.clone().with_voter_paths([VoterPath::Direct; 3]).timings,
        ControlTimings::direct()
    );
    assert_eq!(
        cfg.clone()
            .with_voter_paths([VoterPath::Direct, VoterPath::Relay])
            .timings,
        ControlTimings::relay()
    );
    assert_eq!(
        cfg.clone()
            .with_transport_mode(ControlTransportMode::Direct)
            .timings,
        ControlTimings::direct()
    );
    let cp = ControlPlaneHandle::start(cfg).await.unwrap();
    let node = cp.node().unwrap();
    let timings = node.status().await.unwrap().timings;
    assert_eq!(timings.heartbeat_ms * 3 / 4, 2250);
    assert_eq!(cp.configured_timings(), ControlTimings::relay());
    assert_eq!(cp.recommended_timings(), ControlTimings::relay());
    cp.shutdown().await;
}

#[tokio::test]
async fn policy_6212_refuses_join_before_membership() {
    let dir = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(auto_config(&dir, "A"))
        .await
        .unwrap();
    await_home(&cp, "A").await;
    let node = cp.node().unwrap();
    let id = ControlPlaneHandle::auto_node_id(&node.lineage().id, "B");
    cp.set_auto_peer_policy(|_| None);
    let result = tokio::time::timeout(Duration::from_secs(2), cp.add_learner(id, "B")).await;
    assert!(
        node.metrics_view().learners.is_empty(),
        "unauthorized learner appended"
    );
    assert!(
        result
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("automatic Raft peer not authorized")
    );
    cp.shutdown().await;
}

#[tokio::test]
async fn cancelled_6212_join_still_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(auto_config(&dir, "A"))
        .await
        .unwrap();
    await_home(&cp, "A").await;
    let node = cp.node().unwrap();
    let id = ControlPlaneHandle::auto_node_id(&node.lineage().id, "B");
    let wait = node.raft().wait(Some(Duration::from_secs(5)));
    tokio::select! {
        result = cp.add_learner(id, "B") => panic!("unexpected join: {result:?}"),
        result = wait.metrics(|m| m.committed_membership_config.membership().get_node(&id).is_some(),
            "committed learner") => { result.unwrap(); }
    }
    assert!(
        node.raft()
            .wait(Some(Duration::from_secs(28)))
            .metrics(
                |m| m
                    .committed_membership_config
                    .membership()
                    .get_node(&id)
                    .is_none(),
                "rolled back"
            )
            .await
            .is_ok(),
        "cancelled join left committed learner"
    );
    cp.shutdown().await;
}

/// Audit #6 P1-3 + liveness invariant: when the attached live Pen snapshot marks a member offline
/// (`online == false`), `PeerDirectory::resolve_dial_target` allows one cold-start / bounded
/// recovery probe per `OFFLINE_PROBE_INTERVAL` (preventing Learner/cold-start blackholes),
/// fast-fails intermediate dials without touching Pen, and immediately resets on `came_online`
/// or `mark_member_online` (even if an older offline snapshot arrives afterward).
#[tokio::test(start_paused = true)]
async fn peer_directory_offline_probe_gate_fast_fails_allows_bounded_probe_and_wakes_on_came_online()
 {
    use super::transport::{DialTarget, OFFLINE_PROBE_INTERVAL};

    let peers = PeerDirectory::new();
    let bindings = Bindings::in_memory();
    let pen_b = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let key = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
    let expected = ServiceTarget {
        node_id: pen_b.into(),
        noise_pub: key.into(),
    };

    peers.upsert_peer(PeerEndpoint {
        node_id: 2,
        machine_id: "travel-mbp".into(),
        pen_node_id: pen_b.into(),
        noise_pub: Some(key.into()),
    });

    let off_snapshot = [SnapshotMember {
        node_id: pen_b.into(),
        noise_pub: key.into(),
        name: "travel-mbp".into(),
        online: false,
    }];
    let on_snapshot = [SnapshotMember {
        node_id: pen_b.into(),
        noise_pub: key.into(),
        name: "travel-mbp".into(),
        online: true,
    }];

    // Offline in live Pen snapshot => first probe allowed (cold-start / add_learner / direct LAN),
    // then immediate follow-ups fast-fail without dialing Pen.
    let off = peers.sync_snapshot_members(&off_snapshot, &bindings);
    assert!(off.came_online.is_empty());
    assert_eq!(
        peers.resolve_dial_target(2, "travel-mbp", Some(&bindings)),
        DialTarget::Ready(expected.clone()),
        "initial offline probe must be allowed to avoid cold-start and Learner blackholes"
    );
    assert_eq!(
        peers.resolve_dial_target(2, "travel-mbp", Some(&bindings)),
        DialTarget::OfflineFastFail {
            pen_node_id: pen_b.into(),
        },
        "immediate follow-up dials while offline must fast-fail without touching Pen"
    );

    // After OFFLINE_PROBE_INTERVAL elapses, one bounded unannounced recovery probe is allowed.
    tokio::time::advance(OFFLINE_PROBE_INTERVAL).await;
    assert_eq!(
        peers.resolve_dial_target(2, "travel-mbp", Some(&bindings)),
        DialTarget::Ready(expected.clone()),
        "bounded recovery probe must open after OFFLINE_PROBE_INTERVAL"
    );
    assert_eq!(
        peers.resolve_dial_target(2, "travel-mbp", Some(&bindings)),
        DialTarget::OfflineFastFail {
            pen_node_id: pen_b.into(),
        }
    );

    // Coming back online => came_online reports the peer and clears the probe gate immediately.
    let on = peers.sync_snapshot_members(&on_snapshot, &bindings);
    assert_eq!(on.came_online, vec![pen_b.to_owned()]);
    assert_eq!(
        peers.resolve_dial_target(2, "travel-mbp", Some(&bindings)),
        DialTarget::Ready(expected.clone())
    );

    // Going offline again and exhausting the probe gate, then proving reachability via
    // `mark_member_online` clears the gate immediately even if a stale offline snapshot arrives.
    peers.sync_snapshot_members(&off_snapshot, &bindings);
    assert_eq!(
        peers.resolve_dial_target(2, "travel-mbp", Some(&bindings)),
        DialTarget::Ready(expected.clone())
    );
    assert_eq!(
        peers.resolve_dial_target(2, "travel-mbp", Some(&bindings)),
        DialTarget::OfflineFastFail {
            pen_node_id: pen_b.into(),
        }
    );
    peers.mark_member_online(pen_b);
    // Even if a stale snapshot flips online back to false, the cleared gate permits the next dial.
    peers.sync_snapshot_members(&off_snapshot, &bindings);
    assert_eq!(
        peers.resolve_dial_target(2, "travel-mbp", Some(&bindings)),
        DialTarget::Ready(expected)
    );
}
