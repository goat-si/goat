use super::*;

use crate::api::ReportDeliveryMode;
use crate::bot::auto_hub::archive::boards::tests::{CHILD, busy_board, desk};
use goat2_host_core::mcp::remote_dispatch::{DispatchedThread, RemoteWorkKind};

#[tokio::test]
async fn hub_bot_wakes_wait_while_bot_writes_are_frozen() {
    let (_dir, host) = desk().await;
    let (owner, _, _) = busy_board(&host).await;
    {
        let svc = host.remote_dispatch();
        let mut state = svc.state.lock().unwrap();
        state.persisted.dispatched.insert(
            "corr".into(),
            DispatchedThread {
                correlation_id: "corr".into(),
                origin_thread_id: owner.clone(),
                remote_peer_node_id: "peer-x".into(),
                remote_peer_name: "peer-x".into(),
                remote_thread_id: Some(ThreadId::new(CHILD)),
                remote_device_id: None,
                work_kind: RemoteWorkKind::Launch,
                notify_on_completion: false,
                report_delivery: ReportDeliveryMode::Wake,
                created_at: "2026-12-15T00:00:00Z".into(),
            },
        );
    }
    let outbox = BoardWakeOutbox::at(&host.options().data_dir);
    super::super::barrier::freeze(&host).await.unwrap();
    assert!(host.bot_runtime().bot_writes_frozen(&host));
    pass(&host).await.unwrap();
    let held = outbox.pending().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(
        held[0].attempts, 0,
        "a frozen Hub never sends its bots' wakes"
    );
    super::super::barrier::thaw(&host);
    pass(&host).await.unwrap();
    // No dialer here: the thawed send fails and backs off, so the wake stays for the next pass.
    let tried = outbox.pending().unwrap();
    assert_eq!(tried.len(), 1);
    assert!(tried[0].attempts >= 1);
    assert!(outbox.dead().unwrap().is_empty());
    host.shutdown().await;
}
