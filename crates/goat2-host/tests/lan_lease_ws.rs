//! Connections on this network through a live host (docs/design/pen-lan-off.md rule 4 B): host_status.lanConnections,
//! "lan_lease" on the host's command path taking and ending an Add a machine lease, the status watch waking on it,
//! Windows taking it for the code join rendezvous only (relay only, TS-3), and the phone refusal.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::ClientFrame;
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::phone::phone_frame_allowed;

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

fn lease(id: &str, release: bool) -> ClientFrame {
    ClientFrame::LanLease {
        req_id: format!("req-{id}-{release}"),
        client_request_id: format!("cli-{id}-{release}"),
        lease_id: id.into(),
        release,
    }
}

#[tokio::test]
async fn an_add_a_machine_lease_opens_connections_until_it_ends_and_wakes_host_status() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_test_host(dir.path());
    let status = WsHost::lan_connections_status(&host).expect("host_status.lanConnections");
    assert!(!status.leased);
    let mut watch = WsHost::watch_lan_connections(&host).expect("a watch for host_status");
    watch.borrow_and_update();

    let taken = host.command(lease("dialog-1", false)).await;
    if cfg!(windows) {
        // Relay only: the lease opens the code join rendezvous on the relays, never a listener.
        let taken = taken
            .expect("lan_lease")
            .lan_connections
            .expect("lanConnections");
        assert!(
            taken.leased && !taken.enabled && taken.relay_only,
            "{taken:?}"
        );
        return;
    }
    let taken = taken
        .expect("lan_lease")
        .lan_connections
        .expect("lanConnections");
    assert!(taken.enabled && taken.leased, "{taken:?}");
    assert!(watch.has_changed().unwrap(), "host_status wakes on a lease");
    assert!(WsHost::lan_connections_status(&host).unwrap().leased);

    // The setting stays the person's: a lease changes only whether it is open now.
    assert_eq!(WsHost::lan_connections_status(&host).unwrap().setting, None);

    let ended = host
        .command(lease("dialog-1", true))
        .await
        .expect("lan_lease release")
        .lan_connections
        .expect("lanConnections");
    assert!(!ended.leased, "{ended:?}");
    assert!(
        !phone_frame_allowed(&lease("p", false)),
        "phones never open this computer's connections"
    );
}
