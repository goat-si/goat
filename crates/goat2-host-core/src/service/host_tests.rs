//! The fleet updater test that drives a whole host (`Host::command`), kept in the facade when
//! `service/` moved to goat2-host-service (PART_HOT Wave 2, W2-service). The fake backend it drives is
//! goat2-host-service's `fleet_updater::test_support`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::Notify;

use crate::service::fleet_updater::FleetUpdater;
use crate::service::fleet_updater::test_support::*;

#[tokio::test]
async fn distinct_command_ids_share_discovery_and_probe() {
    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let mut backend = MockFleetBackend::new(vec![MockTargetBehavior {
        target: mk_target("one", "one", "One", false, &[]),
        servers: Ok(vec![]),
        runtimes: Ok(vec![]),
        probe_delay: None,
        hang_probe: false,
    }]);
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    backend.discovery_pause = Some((entered.clone(), release.clone()));
    let backend = Arc::new(backend);
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_fleet_updater(Arc::new(FleetUpdater::new(backend.clone())));
    let frame = |key: &str| {
        serde_json::from_value(serde_json::json!({
            "type":"fleet_update_check", "reqId":"r", "clientRequestId":key,
            "includeRuntimes":false
        }))
        .unwrap()
    };
    let first_host = host.clone();
    let first = tokio::spawn(async move { first_host.command(frame("fleet-first")).await });
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .unwrap();
    let mut second = Box::pin(host.command(frame("fleet-second")));
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    assert_eq!(backend.discovery_count.load(Ordering::SeqCst), 1);
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), first)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), second)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(backend.discovery_count.load(Ordering::SeqCst), 1);
    assert_eq!(backend.probe_count("one"), 1);
    host.shutdown().await;
}
