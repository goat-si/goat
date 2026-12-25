//! Wake, path change and tunnel retirement reach the links of the process. One test, because the signal belongs to the
//! whole process: this file is a process of its own.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use goat2_client_ffi::supervisor_ffi::{FfiSupervisorLifecyclePhase, SupervisorHandle};
use goat2_client_ffi::{pen_retire_stale_tunnels, pen_retire_tunnels};
use goat2_mobile_transport::liveness::{Liveness, LivenessMode};
use goat2_mobile_transport::svc::tunnel_v2::{TunnelConfig, Tunnels};
use goat2_mobile_transport::svc::{Cancel, SystemSvcClock};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// A relay that reports every text `ping` and answers none.
async fn relay() -> (String, mpsc::UnboundedReceiver<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("ws://{}", listener.local_addr().expect("address"));
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(tcp).await.expect("upgrade");
        while let Some(Ok(message)) = ws.next().await {
            if matches!(&message, Message::Text(t) if t.as_str() == "ping") {
                let _ = tx.send(());
            }
        }
    });
    (url, rx)
}

async fn pinged(pings: &mut mpsc::UnboundedReceiver<()>) {
    tokio::time::timeout(Duration::from_secs(10), pings.recv())
        .await
        .expect("a ping")
        .expect("the relay runs");
}

#[tokio::test]
async fn every_entry_point_reaches_the_links_and_the_background_asks_nothing() {
    let (url, mut pings) = relay().await;
    let tunnels = Tunnels::new(TunnelConfig::default(), Arc::new(SystemSvcClock::new()));
    let _socket = tunnels
        .socket(&url, "node", false, &Cancel::new())
        .await
        .expect("socket");
    let handle = SupervisorHandle::new();
    let mode = || Liveness::process().mode();
    assert_eq!(mode(), LivenessMode::Quiet, "until an app says otherwise");
    assert_eq!(pen_retire_stale_tunnels().links_probed, 0);
    // A handle starts in front, and its first call may well be a path change. The links follow the handle.
    let report = handle.on_network_path_change(1_000).expect("path change");
    assert_eq!((mode(), report.links_probed), (LivenessMode::Foreground, 1));
    pinged(&mut pings).await;
    handle
        .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Background, 1_500)
        .expect("background");
    let report = handle.on_network_path_change(1_600).expect("path change");
    assert_eq!((mode(), report.links_probed), (LivenessMode::Quiet, 0));

    let report = handle.on_foreground_wake(2_000).expect("wake");
    assert_eq!((mode(), report.links_probed), (LivenessMode::Foreground, 1));
    pinged(&mut pings).await;
    assert_eq!(
        handle
            .on_network_path_change(3_000)
            .expect("path change")
            .links_probed,
        1
    );
    pinged(&mut pings).await;
    let stale = pen_retire_stale_tunnels();
    assert_eq!((stale.links_probed, stale.tunnels_retired), (1, 0));
    assert!(stale.tunnel_sets >= 1);
    pinged(&mut pings).await;
    assert!(pen_retire_tunnels() >= 1);
    pinged(&mut pings).await;

    for (phase, expected) in [
        (FfiSupervisorLifecyclePhase::Resigning, LivenessMode::Quiet),
        (
            FfiSupervisorLifecyclePhase::Foregrounding,
            LivenessMode::Foreground,
        ),
        (FfiSupervisorLifecyclePhase::Background, LivenessMode::Quiet),
    ] {
        handle.set_lifecycle_phase(phase, 4_000).expect("phase");
        assert_eq!(mode(), expected, "{phase:?}");
    }
    assert_eq!(pen_retire_stale_tunnels().links_probed, 0);
    handle
        .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Active, 5_000)
        .expect("active");
    handle.on_background_quiesce(6_000).expect("quiesce");
    assert_eq!(mode(), LivenessMode::Quiet);
}
