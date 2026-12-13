//! #5517: `provider.list { host }` on a headless Mac whose Pen 2 link was connected (other reads answered) failed as
//! `peer_unreachable`, "<name> is offline or unreachable", when the machine took its request and did not answer in
//! time. A read that reached the machine and timed out says so.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::MachineRef;
use goat2_host_peer::peer::{MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_REMOTE_SETTINGS, peer_io};
use goat2_host_peer::rpc::{OpenedPeerStream, PeerDialer, RemoteDialError};
use tokio_tungstenite::tungstenite::Message;

use crate::api::{ErrorCode, SurfaceResult};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

const REMOTE: &str = "macmini-device";

/// A peer that opens, answers the handshake, takes the request (counted) and then stays silent, its handler still
/// running.
struct SilentPeer(Arc<std::sync::atomic::AtomicUsize>);

#[async_trait]
impl PeerDialer for SilentPeer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        (device_id == REMOTE).then(|| REMOTE.to_owned())
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == REMOTE
    }
    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let requests = self.0.clone();
        tokio::spawn(async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                return;
            };
            let hello = goat2_contracts::HostFrame::MeshHello {
                hello: goat2_contracts::MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        MESH_CAP_REMOTE_DISPATCH.to_owned(),
                        MESH_CAP_UI_REMOTE_SETTINGS.to_owned(),
                    ],
                    host_version: "test".into(),
                },
                machine: MachineRef {
                    node_id: REMOTE.into(),
                    name: "macmini".into(),
                },
            };
            let _ = ws
                .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await;
            if let Some(Ok(Message::Text(_))) = ws.next().await {
                requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            // Silent from here on, the stream held open until the test ends.
            std::future::pending::<()>().await;
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: REMOTE.into(),
            peer_name: "macmini".into(),
            expect_device: Some(REMOTE.into()),
        })
    }
}

#[tokio::test]
async fn a_connected_machine_that_does_not_answer_a_read_in_time_is_not_called_offline() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "t".into(),
            dir.path().display().to_string(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_machine(MachineRef {
        node_id: "primary-device".into(),
        name: "Primary".into(),
    });
    host.start(&[]).await.unwrap();
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    host.set_peer_dialer(Arc::new(SilentPeer(requests.clone())));
    // Long enough for the in-memory handshake on a loaded machine; the request must reach the peer.
    host.remote_dispatch()
        .set_rpc_timeout(Duration::from_secs(2));
    let machine = MachineRef {
        node_id: REMOTE.into(),
        name: "macmini".into(),
    };

    let read = super::fetch_remote_providers_with_drivers(&host, &machine).await;

    let Err(SurfaceResult::Error { error }) = read else {
        panic!("expected an error, got {read:?}");
    };
    assert_eq!(
        requests.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the request reached the machine before its deadline ran out"
    );
    assert_eq!(error.reason, "timeout", "{error:?}");
    assert_eq!(error.code, ErrorCode::Timeout, "{error:?}");
    assert!(
        error
            .message
            .contains("macmini is reachable but did not answer within 2s"),
        "{error:?}"
    );
    assert!(!error.message.contains("offline"), "{error:?}");
    assert!(error.retryable);
}
