//! Local daemon identity is the only source of mesh and account scope.
use futures_util::SinkExt;
use goat2_contracts::HostFrame;
use tokio_tungstenite::tungstenite::Message;

use super::*;

fn mesh() -> Value {
    json!({"meshId":"mesh","self":"a","members":[
        {"nodeId":"a","noisePub":"key-a"}, {"nodeId":"b","noisePub":"key-b"}
    ],"revoked":[]})
}

fn account() -> Value {
    json!({"bound":true,"signedIn":true,"meshId":"mesh","accountId":"owner",
           "sub":"subject","loginUrl":"https://login.invalid","deleting":false,"acctGen":3})
}

fn bound_mesh() -> Value {
    let mut ls = mesh();
    ls["account"] = json!({"accountId":"owner","sub":"subject","loginUrl":"https://login.invalid",
                           "loginKey":{"kid":"one","pub":"public"}});
    ls
}

fn scope(ls: &Value, status: &Value) -> Option<String> {
    pen_scope(ls, status, "mesh", "a", "b", "key-b")
}

#[test]
fn fleet_hub_rejects_mismatched_missing_or_signed_out_account() {
    let ls = bound_mesh();
    let status = account();
    for (key, value) in [
        ("bound", json!(false)),
        ("signedIn", json!(false)),
        ("deleting", json!(true)),
        ("accountId", json!("another")),
        ("meshId", json!("other")),
        ("sub", json!("wrong")),
        ("loginUrl", json!("https://other.invalid")),
    ] {
        let mut invalid = status.clone();
        invalid[key] = value;
        assert!(scope(&ls, &invalid).is_none(), "{key}");
    }
    assert!(scope(&ls, &Value::Null).is_none());
    assert!(scope(&mesh(), &status).is_none());
    let digest = scope(&ls, &status).unwrap();
    assert_eq!(digest.len(), 64);
    let mut changed = ls.clone();
    changed["account"]["loginKey"]["pub"] = json!("another");
    assert_ne!(scope(&changed, &status).unwrap(), digest);
}

#[test]
fn fleet_hub_checks_mesh_self_peer_noise_and_revocation_in_both_directions() {
    let status =
        json!({"bound":false,"signedIn":false,"deleting":false,"meshId":"mesh","acctGen":0});
    let mut ls = mesh();
    for (key, value) in [
        ("self", json!("b")),
        ("meshId", json!("other")),
        ("revoked", json!([{"nodeId":"b"}])),
        ("members", json!([])),
        ("saveError", json!("failed")),
    ] {
        let mut invalid = ls.clone();
        invalid[key] = value;
        assert!(scope(&invalid, &status).is_none(), "{key}");
    }
    let mut duplicate = ls.clone();
    duplicate["members"]
        .as_array_mut()
        .unwrap()
        .push(ls["members"][1].clone());
    assert!(scope(&duplicate, &status).is_none());
    let digest = scope(&ls, &status).unwrap();
    assert_ne!(digest, scope(&bound_mesh(), &account()).unwrap());
    ls["self"] = json!("b");
    assert_eq!(
        pen_scope(&ls, &status, "mesh", "b", "a", "key-a").unwrap(),
        digest
    );
    ls["self"] = json!("a");
    ls["members"][1]["noisePub"] = json!("changed");
    assert!(scope(&ls, &status).is_none());
}

#[tokio::test]
async fn fleet_hub_rechecks_device_switch_alert_binding_key_and_revocation() {
    use crate::pen_links::{Bindings, IdentityAlerts, PeerTransport, Refusal, TransportFuture};
    use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
    struct Offline;
    impl PeerTransport for Offline {
        fn open(&self, _: ServiceTarget) -> TransportFuture {
            Box::pin(std::future::pending())
        }
    }
    const PEER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let bindings = Arc::new(Bindings::in_memory());
    let alerts = Arc::new(IdentityAlerts::default());
    let links = PenLinks::with_transport(
        Arc::new(Offline),
        "here".into(),
        goat2_host_mesh::remote_links::RemoteLinks::new(),
        bindings.clone(),
        alerts.clone(),
        None,
    );
    let access = PeerAccess::new("here");
    access.set_members([PEER.to_owned()].into_iter().collect());
    access.set_fleet_hub_mesh(Some("mesh"));
    let mut member = SnapshotMember {
        node_id: PEER.into(),
        noise_pub: "key".into(),
        name: "there".into(),
        online: false,
    };
    links.sync(std::slice::from_ref(&member));
    let route = || Route::bound(&links, &access, PEER, "device-a".into());
    assert!(route().is_none());
    bindings
        .check_and_bind("device-b", PEER, "2026-12-14T00:00:00Z")
        .unwrap();
    let grant = route().unwrap();
    assert_eq!(grant.device, "device-b");
    use goat2_mesh::pen::{ServiceCaller, ServiceFrom, ServiceIdentity};
    let mut delivery = ServiceIdentity {
        mesh: "mesh".into(),
        self_id: "here".into(),
        stream: "goat2".into(),
        from: ServiceFrom::Member(ServiceCaller {
            node_id: PEER.into(),
            sign_pub: "sign".into(),
            noise_pub: "key".into(),
            name: "there".into(),
        }),
    };
    assert!(grant.matches_delivery(&access, &delivery));
    delivery.mesh = "other".into();
    assert!(!grant.matches_delivery(&access, &delivery));
    delivery.mesh = "mesh".into();
    assert!(Route::bound(&links, &access, PEER, "device-b".into()).is_none());
    let changes = links.watch_bindings();
    links.set_machine_enabled("device-b", false).unwrap();
    assert!(route().is_none());
    links.set_machine_enabled("device-b", true).unwrap();
    assert!(changes.has_changed().unwrap());
    alerts.raise(
        PEER,
        "other",
        Refusal::NodeChanged {
            before: "device-b".into(),
        },
        None,
    );
    assert!(route().is_none());
    alerts.clear(PEER);
    member.noise_pub = "new-key".into();
    links.sync(&[member]);
    assert!(route().unwrap() != grant);
    assert!(!route().unwrap().matches_delivery(&access, &delivery));
    access.revoke_member(PEER);
    assert!(route().is_none());
    access.clear_revocation(PEER);
    bindings.forget_device("device-b");
    assert!(route().is_none());
    links.stop();
}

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
