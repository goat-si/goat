//! mark_read_many for threads of another machine: one request to it, or none when it is too old.

use super::*;

fn batch(key: &str, entries: serde_json::Value) -> ClientFrame {
    serde_json::from_value(serde_json::json!({
        "type": "mark_read_many", "reqId": key, "clientRequestId": key,
        "machine": {"nodeId": "peer-b", "name": "Studio"}, "entries": entries
    }))
    .unwrap()
}

/// Counts the streams a host opens to its peers.
struct Counting(Arc<LoopbackMeshDialer>, Arc<std::sync::atomic::AtomicUsize>);

#[async_trait]
impl PeerDialer for Counting {
    fn bound_peers(&self) -> Vec<String> {
        self.0.bound_peers()
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        self.0.is_bound_peer(node_id)
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.0.open_rpc_stream(host).await
    }
}

#[tokio::test]
async fn one_request_marks_every_thread_of_the_machine() {
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    let opened = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    a.host
        .set_peer_dialer(Arc::new(Counting(dialer, opened.clone())));
    let mut entries = Vec::new();
    for key in ["many-1", "many-2", "many-3"] {
        let (id, _) =
            create_active_thread(&b.host, &b.fake, key, "Remote", RuntimeMode::Auto).await;
        let seq = b.host.store().card(&id).unwrap().applied_seq;
        entries.push(serde_json::json!({"threadId": id, "seq": seq}));
    }
    entries.push(serde_json::json!({"threadId": "missing", "seq": 1}));
    let head = b.host.store().card_head();
    let before = opened.load(std::sync::atomic::Ordering::SeqCst);
    let value = a
        .host
        .command(batch("ui-many", entries.into()))
        .await
        .unwrap();
    let failed = value.mark_read_many.expect("a per-thread result").failed;
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].thread_id.as_str(), "missing");
    assert_eq!(b.host.read_refreshed_since(head).len(), 3);
    let after = opened.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(after - before, 1, "one request for the whole batch");
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// The machine takes single read marks only: the person's client sends those instead.
#[tokio::test]
async fn an_older_machine_is_refused_before_sending() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{
        MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_MARK_READ, MESH_CAP_UI_THREAD_CONTROL,
    };
    use tokio_tungstenite::tungstenite::Message;
    struct OlderPeer(Arc<std::sync::atomic::AtomicUsize>);
    #[async_trait]
    impl PeerDialer for OlderPeer {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let frames = self.0.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_REMOTE_DISPATCH.into(),
                            MESH_CAP_UI_THREAD_CONTROL.into(),
                            MESH_CAP_UI_MARK_READ.into(),
                        ],
                        host_version: "test".into(),
                    },
                    machine: serde_json::from_value(
                        serde_json::json!({"nodeId":"peer-b", "name":"peer-b"}),
                    )
                    .unwrap(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if matches!(message, Message::Text(_)) {
                        frames.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "peer-b".into(),
                peer_name: "peer-b".into(),
                expect_device: Some("peer-b".into()),
            })
        }
    }
    let frames = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    a.host.set_peer_dialer(Arc::new(OlderPeer(frames.clone())));
    let entries = serde_json::json!([{"threadId": "t", "seq": 3}]);
    let error = a
        .host
        .command(batch("older-many", entries))
        .await
        .unwrap_err();
    assert_eq!(error.reason, "remote_outdated", "{error:?}");
    // discipline-allow: test-fixed-sleep time for a wrongly sent frame to arrive; nothing to wait for otherwise
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        frames.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "nothing was sent"
    );
    a.host.shutdown().await;
}
