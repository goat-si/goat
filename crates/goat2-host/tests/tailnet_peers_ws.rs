//! Part 10 #2a through a live host (lane goat2_pen_connection_path_join slice 2): the "tailnetPeers" capability,
//! "tailnet_peers_list" on the host's command path with fixed Tailscale and GOAT probes, never replayed, and the phone
//! refusal.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use goat2_contracts::{ClientFrame, TailscaleState};
use goat2_fleet::naming::{TailnetDevice, TailscaleRead};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::identity::IdentityProbes;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::phone::phone_frame_allowed;
use goat2_host_core::tailnet::GoatProbe;

/// A tailnet whose devices come and go between reads.
struct Tailnet(Arc<Mutex<Vec<TailnetDevice>>>);
impl IdentityProbes for Tailnet {
    fn tailscale(&self) -> TailscaleRead {
        let peers = self.0.lock().unwrap().clone();
        TailscaleRead {
            state: TailscaleState::Running,
            status_reason: goat2_fleet::naming::TailscaleStatusReason::Running,
            self_ipv4: None,
            magic_dns: None,
            https_serve_enabled: false,
            user_display_name: None,
            peer_host_names: peers.iter().map(|p| p.host_name.clone()).collect(),
            peers,
        }
    }
    fn system_full_name(&self) -> Option<String> {
        None
    }
    fn machine_label(&self) -> String {
        "cursor".into()
    }
}

/// GOAT answers only on the Release Pen port of 100.64.0.20.
struct GoatOnStudio;
impl GoatProbe for GoatOnStudio {
    fn goat_at(&self, addr: SocketAddr) -> Pin<Box<dyn Future<Output = bool> + Send>> {
        let yes = addr == "100.64.0.20:47021".parse().unwrap();
        Box::pin(async move { yes })
    }
}

fn open_test_host(dir: &Path) -> Host {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let engine = Arc::new(FakeEngine::new(FakeScript::default()));
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "test-ui-token".into(),
        dir.display().to_string(),
    );
    let stall = StallRecorder::open(dir).unwrap();
    Host::open(opts, Arc::new(store), engine, stall).unwrap()
}

fn device(name: &str, ip: &str) -> TailnetDevice {
    TailnetDevice {
        host_name: name.into(),
        dns_name: None,
        ips: vec![ip.parse().unwrap()],
        online: true,
        os: String::new(),
    }
}

#[tokio::test]
async fn tailnet_peers_run_on_the_host_command_path_and_are_read_again_each_time() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path());
    assert!(
        WsHost::serves_tailnet_peers(&host),
        "host_status.tailnetPeers"
    );
    let devices = Arc::new(Mutex::new(vec![device("nas", "100.64.0.30")]));
    host.set_identity_probes(Arc::new(Tailnet(devices.clone())));
    host.set_goat_probe(Arc::new(GoatOnStudio));

    let list = |id: &str| ClientFrame::TailnetPeersList {
        req_id: id.into(),
        client_request_id: "peers-1".into(),
    };
    let rows = |host: &Host, id: &'static str| {
        let host = host.clone();
        async move {
            let got = host
                .command(list(id))
                .await
                .expect("tailnet_peers_list")
                .tailnet_peers
                .expect("tailnetPeers");
            assert_eq!(got.tailscale, TailscaleState::Running);
            got.peers
                .into_iter()
                .map(|p| (p.name, p.address, p.goat))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        rows(&host, "r1").await,
        vec![("nas".to_owned(), "100.64.0.30".to_owned(), false)]
    );
    // A GOAT machine turns up on the tailnet: the same request id reads Tailscale again (never replayed).
    devices
        .lock()
        .unwrap()
        .push(device("studio", "100.64.0.20"));
    assert_eq!(
        rows(&host, "r2").await,
        vec![
            ("studio".to_owned(), "100.64.0.20".to_owned(), true),
            ("nas".to_owned(), "100.64.0.30".to_owned(), false),
        ]
    );
    assert!(
        !phone_frame_allowed(&list("p1")),
        "phones never list this computer's tailnet"
    );
}

/// Blocks every probe until released, and says when the first one started.
struct Stalled {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}
impl GoatProbe for Stalled {
    fn goat_at(&self, _addr: SocketAddr) -> Pin<Box<dyn Future<Output = bool> + Send>> {
        let (started, release) = (self.started.clone(), self.release.clone());
        Box::pin(async move {
            started.notify_one();
            release.notified().await;
            false
        })
    }
}

/// Review R1 P1: listing the tailnet never holds the command lock, so a device that does not answer cannot stall
/// other commands.
#[tokio::test]
async fn a_stalled_probe_does_not_hold_other_commands() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path());
    host.set_identity_probes(Arc::new(Tailnet(Arc::new(Mutex::new(vec![device(
        "slow",
        "100.64.0.50",
    )])))));
    let (started, release) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    host.set_goat_probe(Arc::new(Stalled {
        started: started.clone(),
        release: release.clone(),
    }));
    let listing = {
        let host = host.clone();
        tokio::spawn(async move {
            host.command(ClientFrame::TailnetPeersList {
                req_id: "r1".into(),
                client_request_id: "peers-1".into(),
            })
            .await
        })
    };
    // The probe proves it is running before anything is timed.
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .expect("the probe started");
    let other = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        host.command(ClientFrame::ListScheduledTasks {
            req_id: "r2".into(),
            client_request_id: "tasks-1".into(),
            project_id: None,
            machine: None,
        }),
    )
    .await;
    assert!(
        other.is_ok(),
        "another command waited for the stalled probe"
    );
    release.notify_one();
    let got = listing.await.unwrap().expect("tailnet_peers_list");
    assert_eq!(got.tailnet_peers.expect("tailnetPeers").peers.len(), 1);
}

/// Part 10 #2b on the host path: the codeJoin capability, phones refused, and a finish for a join that is not waiting
/// here answers an error instead of hanging.
#[tokio::test]
async fn code_join_commands_are_served_locally_and_refused_to_phones() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path());
    assert!(WsHost::serves_code_join(&host), "host_status.codeJoin");
    assert!(
        WsHost::code_joins(&host).is_empty(),
        "nobody waits without Pen"
    );
    let err = host
        .command(ClientFrame::CodeJoinFinish {
            req_id: "r1".into(),
            client_request_id: "finish-1".into(),
            join_id: "JJJJJJJJJJJJJJJJ".into(),
            confirm: true,
        })
        .await
        .expect_err("no such join");
    assert_eq!(err.reason, "invalid_request");
    let start = ClientFrame::CodeJoinStart {
        req_id: "r2".into(),
        client_request_id: "start-1".into(),
        address: "100.64.0.20".into(),
        name: None,
    };
    let no_pen = host
        .command(start.clone())
        .await
        .expect_err("Pen is not running");
    assert_eq!(no_pen.reason, "not_available");
    for frame in [
        start,
        ClientFrame::CodeJoinFinish {
            req_id: "p2".into(),
            client_request_id: "p2".into(),
            join_id: "JJJJJJJJJJJJJJJJ".into(),
            confirm: true,
        },
        ClientFrame::CodeJoinAnswer {
            req_id: "p3".into(),
            client_request_id: "p3".into(),
            id: "AAAAAAAAAAAAAAAA".into(),
            accept: true,
        },
    ] {
        assert!(
            !phone_frame_allowed(&frame),
            "phones never join or admit machines: {frame:?}"
        );
    }
}
