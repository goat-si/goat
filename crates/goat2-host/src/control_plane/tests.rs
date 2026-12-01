use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::disk::{ClusterInfo, ControlDir};
use goat2_control::state::LineageId;
use goat2_control::wire::Dialer as _;
use goat2_control::{Command, ControlTimings, NodeId, RaftRequest, Response};
use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use crate::control_plane::{
    BoxedRaftStream, CONTROL_PLANE_ENV, ControlPlaneConfig, ControlPlaneError, ControlPlaneHandle,
    ControlPlaneMode, ControlPlaneState, PeerDirectory, PeerEndpoint, RaftDialFuture, RaftDialer,
    SwappableRaftDialer,
};
use crate::pen_links::Bindings;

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

fn fast_timings() -> ControlTimings {
    ControlTimings {
        heartbeat_ms: 80,
        election_min_ms: 200,
        election_max_ms: 350,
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

    // Unset env & no cluster.json => Disabled.
    {
        let _env = EnvRestore::set(None);
        let cfg = ControlPlaneConfig::from_env(tmp.path().to_path_buf(), "m1".into());
        assert_eq!(cfg.mode, ControlPlaneMode::Disabled);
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
