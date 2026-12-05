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
use goat2_host::tailnet::GoatProbe;
use goat2_host::ws::phone::phone_frame_allowed;

/// A tailnet whose devices come and go between reads.
struct Tailnet(Arc<Mutex<Vec<TailnetDevice>>>);
impl IdentityProbes for Tailnet {
    fn tailscale(&self) -> TailscaleRead {
        let peers = self.0.lock().unwrap().clone();
        TailscaleRead {
            state: TailscaleState::Running,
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
        ips: vec![ip.parse().unwrap()],
        online: true,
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
