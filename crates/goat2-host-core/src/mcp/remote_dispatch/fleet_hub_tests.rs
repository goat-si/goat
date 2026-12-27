//! What the other machine has to say before a Fleet Hub request goes to it.
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::HostFrame;
use tokio_tungstenite::tungstenite::Message;

use super::*;

#[tokio::test]
async fn fleet_hub_handshake_rejects_old_peers_and_wrong_devices_before_sending() {
    use goat2_host_peer::rpc::{OpenedPeerStream, PeerDialer, RemoteDialError};
    use tokio_tungstenite::tungstenite::handshake::server::{
        Callback, ErrorResponse, Request, Response,
    };
    struct VerifyScope;
    impl Callback for VerifyScope {
        fn on_request(self, request: &Request, reply: Response) -> Result<Response, ErrorResponse> {
            assert_eq!(
                request.headers()[goat2_host_peer::peer::FLEET_HUB_HEADER]
                    .to_str()
                    .unwrap(),
                "a".repeat(64)
            );
            Ok(reply)
        }
    }
    struct Once(Mutex<Option<tokio::io::DuplexStream>>);
    #[async_trait::async_trait]
    impl PeerDialer for Once {
        async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            assert_eq!(host, "remote-node");
            Ok(OpenedPeerStream {
                stream: goat2_host_peer::peer::peer_io(
                    Vec::new(),
                    self.0.lock().unwrap().take().unwrap(),
                ),
                peer_node_id: host.into(),
                peer_name: "Remote".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }
    for (upgraded, device, boards, accepted) in [
        (false, "device-b", true, false),
        (true, "other", true, false),
        (true, "device-b", false, true),
        (true, "device-b", true, true),
    ] {
        let (client, server) = tokio::io::duplex(65536);
        let service =
            RemoteDispatchService::open(None, Some(Arc::new(Once(Mutex::new(Some(client))))));
        let remote = async {
            let mut socket = tokio_tungstenite::accept_hdr_async(server, VerifyScope)
                .await
                .unwrap();
            let mut hello = goat2_host_peer::hello::this_hello();
            if !boards {
                hello
                    .capabilities
                    .retain(|c| c != goat2_host_peer::peer::MESH_CAP_BOARD);
            }
            if upgraded {
                hello.capabilities.push(MESH_CAP_FLEET_HUB.into());
            }
            let first = HostFrame::MeshHello {
                hello,
                machine: MachineRef {
                    node_id: device.into(),
                    name: "Remote".into(),
                },
            };
            socket
                .send(Message::Text(serde_json::to_string(&first).unwrap().into()))
                .await
                .unwrap();
            assert!(matches!(
                socket.next().await,
                None | Some(Ok(Message::Close(_))) | Some(Err(_))
            ));
        };
        let local = async {
            let client = hub_handshake(&service, "remote-node", "device-b", &"a".repeat(64)).await;
            assert_eq!(client.is_ok(), accepted);
            if let Ok(client) = client {
                assert_eq!(
                    client.supports(goat2_host_peer::peer::MESH_CAP_BOARD),
                    boards
                );
            }
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(remote, local)
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn fleet_hub_single_handshake_serves_multiple_sequential_rpcs_and_advertises_transfer_zstd() {
    use goat2_host_peer::peer::MESH_CAP_HUB_TRANSFER_ZSTD;
    use goat2_host_peer::rpc::{OpenedPeerStream, PeerDialer, PeerRpcRequest, RemoteDialError};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingDialer {
        dials: AtomicUsize,
        stream: Mutex<Option<tokio::io::DuplexStream>>,
    }
    #[async_trait::async_trait]
    impl PeerDialer for CountingDialer {
        async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            self.dials.fetch_add(1, Ordering::SeqCst);
            Ok(OpenedPeerStream {
                stream: goat2_host_peer::peer::peer_io(
                    Vec::new(),
                    self.stream.lock().unwrap().take().unwrap(),
                ),
                peer_node_id: host.into(),
                peer_name: "Remote".into(),
                expect_device: Some("device-b".into()),
            })
        }
    }

    let (client_io, server_io) = tokio::io::duplex(65536);
    let dialer = Arc::new(CountingDialer {
        dials: AtomicUsize::new(0),
        stream: Mutex::new(Some(client_io)),
    });
    let service = RemoteDispatchService::open(None, Some(dialer.clone()));
    let scope = "b".repeat(64);
    let scope_for_server = scope.clone();

    let server = async move {
        let mut socket = tokio_tungstenite::accept_async(server_io).await.unwrap();
        let mut hello = goat2_host_peer::hello::this_hello();
        hello.capabilities.push(MESH_CAP_FLEET_HUB.into());
        let first = HostFrame::MeshHello {
            hello,
            machine: MachineRef {
                node_id: "device-b".into(),
                name: "Remote".into(),
            },
        };
        socket
            .send(Message::Text(serde_json::to_string(&first).unwrap().into()))
            .await
            .unwrap();
        for expected_seq in 0..4u32 {
            let msg = socket.next().await.unwrap().unwrap();
            let Message::Text(text) = msg else {
                panic!("expected text frame");
            };
            let req: PeerRpcRequest = serde_json::from_str(&text).unwrap();
            let PeerRpcBody::FleetHub { v, scope, request } = req.body else {
                panic!("expected FleetHub body");
            };
            assert_eq!(v, 1);
            assert_eq!(scope, scope_for_server);
            assert_eq!(request["seq"], expected_seq);
            let resp = PeerRpcResponse::ok(
                req.req_id,
                json!({"v": 1, "scope": scope, "reply": {"ack": expected_seq}}),
            );
            socket
                .send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                .await
                .unwrap();
        }
        let _ = socket.next().await;
    };

    let client_side = async {
        let mut client = hub_handshake(&service, "remote-node", "device-b", &scope)
            .await
            .expect("single handshake succeeds");
        let features = hub_features(|cap| client.supports(cap));
        assert!(
            features.transfer_zstd,
            "this_hello advertises {MESH_CAP_HUB_TRANSFER_ZSTD}"
        );
        for seq in 0..4u32 {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            let body = PeerRpcBody::FleetHub {
                v: 1,
                scope: scope.clone(),
                request: json!({"kind": "transfer", "seq": seq}),
            };
            let resp = rpc_round_trip(&mut client, body, deadline)
                .await
                .expect("sequential round trip on reused client");
            assert!(resp.ok);
            assert_eq!(resp.value.unwrap()["reply"]["ack"], seq);
        }
        let _ = client.socket.close(None).await;
    };

    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(server, client_side)
    })
    .await
    .unwrap();
    assert_eq!(
        dialer.dials.load(Ordering::SeqCst),
        1,
        "all sequential FleetHub RPCs must reuse one Pen dial"
    );
}
