//! What the other machine has to say before a Fleet Hub request goes to it.
use futures_util::SinkExt;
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
