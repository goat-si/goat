use super::*;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use crate::api::{CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost};
use crate::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer};
use crate::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use goat2_contracts::{BotProfile, MachineRef, ThreadId};
use std::collections::BTreeSet;

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

struct StubWsHost {
    data_dir: PathBuf,
    store: Arc<dyn goat2_host_store::ThreadStore>,
    machine: MachineRef,
    dialer: Option<Arc<dyn PeerDialer>>,
}

#[async_trait::async_trait]
impl WsHost for StubWsHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }

    fn ui_token(&self) -> String {
        "test-token".into()
    }
    fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<CardUpdate> {
        tokio::sync::broadcast::channel(1).1
    }
    fn watch_thread(
        &self,
        _: &ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<ThreadLive>,
        Vec<StreamingItem>,
    ) {
        (tokio::sync::broadcast::channel(1).1, Vec::new())
    }
    fn live_streams(&self, _: &ThreadId, _: &[u64]) -> HashSet<u64> {
        HashSet::new()
    }
    fn running_items(&self, _: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(&self, _: &ThreadId, _: &Arc<goat2_contracts::TurnItem>) -> bool {
        false
    }
    fn files_internal_dir(&self) -> Option<PathBuf> {
        Some(self.data_dir.clone())
    }
    fn this_machine(&self) -> Option<MachineRef> {
        Some(self.machine.clone())
    }
    fn peer_dialer(&self) -> Option<Arc<dyn PeerDialer>> {
        self.dialer.clone()
    }
    async fn command(&self, _: Command) -> CommandReply {
        unreachable!()
    }
}

fn make_stub_host(
    data_dir: PathBuf,
    node_id: &str,
    dialer: Option<Arc<dyn PeerDialer>>,
) -> Arc<dyn WsHost> {
    let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
    Arc::new(StubWsHost {
        data_dir,
        store: Arc::new(store),
        machine: MachineRef {
            node_id: node_id.to_owned(),
            name: node_id.to_owned(),
        },
        dialer,
    })
}

async fn spawn_test_server(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(
        host,
        data_dir,
        "test-token".into(),
        HttpGuard::for_server(addr.port()),
    );
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn upload_and_get_bot_avatar_enforces_auth_and_magic_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let host = make_stub_host(dir.path().to_path_buf(), "home-node", None);
    let (base, handle) = spawn_test_server(host, dir.path().to_path_buf()).await;
    let client = reqwest::Client::new();

    // Unauthenticated POST is rejected.
    let unauth = client
        .post(format!("{base}/api/bots/avatars"))
        .header("content-type", "image/png")
        .body(TINY_PNG)
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // SVG upload is rejected even with valid token.
    let svg = client
        .post(format!("{base}/api/bots/avatars"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "image/svg+xml")
        .body("<svg></svg>")
        .send()
        .await
        .unwrap();
    assert_eq!(svg.status(), StatusCode::BAD_REQUEST);

    // Mismatched magic bytes are rejected.
    let mismatch = client
        .post(format!("{base}/api/bots/avatars"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "image/jpeg")
        .body(TINY_PNG)
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::BAD_REQUEST);

    // Valid PNG upload persists and serves back with strict security headers.
    let ok = client
        .post(format!("{base}/api/bots/avatars"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "image/png")
        .body(TINY_PNG)
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let val: serde_json::Value = ok.json().await.unwrap();
    let avatar_path = val["avatarPath"].as_str().unwrap();
    assert!(goat2_contracts::bot::is_valid_bot_avatar_path(avatar_path));

    let fetched = client
        .get(format!("{base}{avatar_path}"))
        .send()
        .await
        .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);
    assert_eq!(fetched.headers().get("content-type").unwrap(), "image/png");
    assert_eq!(
        fetched.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(
        fetched.headers().get("content-security-policy").unwrap(),
        "default-src 'none'; sandbox"
    );
    let fetched_bytes = fetched.bytes().await.unwrap();
    assert_eq!(&fetched_bytes[..], TINY_PNG);

    // Invalid filename is 404.
    let bad = client
        .get(format!("{base}/api/bots/avatars/not-valid.png"))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::NOT_FOUND);

    // Unauthenticated from-media is rejected.
    let unauth_media = client
        .post(format!("{base}/api/bots/avatars/from-media"))
        .header("content-type", "application/json")
        .body(r#"{"libraryItemId":"item-1"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_media.status(), StatusCode::UNAUTHORIZED);

    // Missing media item returns 404.
    let missing_media = client
        .post(format!("{base}/api/bots/avatars/from-media"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "application/json")
        .body(r#"{"libraryItemId":"nonexistent-item"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(missing_media.status(), StatusCode::NOT_FOUND);

    // Path traversal id returns 400.
    let bad_id = client
        .post(format!("{base}/api/bots/avatars/from-media"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "application/json")
        .body(r#"{"libraryItemId":"../secret"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_id.status(), StatusCode::BAD_REQUEST);

    handle.abort();
}

struct InMemoryPeerDialer {
    target_device_id: String,
    caller_node_id: String,
    tx: mpsc::Sender<(PeerIo, Peer)>,
}

#[async_trait::async_trait]
impl PeerDialer for InMemoryPeerDialer {
    async fn open_rpc_stream(
        &self,
        host: &str,
    ) -> Result<OpenedPeerStream, crate::mcp::remote_dispatch::RemoteDialError> {
        if host != self.target_device_id {
            return Err(crate::mcp::remote_dispatch::RemoteDialError::UnknownPeer(
                host.to_owned(),
            ));
        }
        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let peer = Peer {
            node_id: self.caller_node_id.clone(),
            name: "home".into(),
        };
        self.tx
            .send((peer_io(Vec::new(), server_io), peer))
            .await
            .map_err(|_| {
                crate::mcp::remote_dispatch::RemoteDialError::UnknownPeer(host.to_owned())
            })?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client_io),
            peer_node_id: "peer-pen-node".into(),
            peer_name: "remote".into(),
            expect_device: Some(self.target_device_id.clone()),
        })
    }
}

#[tokio::test]
async fn remote_machine_bot_avatar_proxies_upload_and_get_to_owning_peer() {
    let home_dir = tempfile::tempdir().unwrap();
    let remote_dir = tempfile::tempdir().unwrap();
    let remote_host = make_stub_host(remote_dir.path().to_path_buf(), "remote-node", None);

    let access = PeerAccess::new("remote-node");
    access.set_members(BTreeSet::from(["home-caller".to_owned()]));
    let (peer_tx, peer_rx) = mpsc::channel(8);
    let peer_srv = tokio::spawn(serve_peers(
        peer_rx,
        peer_router(remote_host, access, crate::ws::WsOptions::default()),
    ));

    let dialer: Arc<dyn PeerDialer> = Arc::new(InMemoryPeerDialer {
        target_device_id: "remote-node".into(),
        caller_node_id: "home-caller".into(),
        tx: peer_tx.clone(),
    });
    let home_host = make_stub_host(home_dir.path().to_path_buf(), "home-node", Some(dialer));
    let (home_base, home_srv) = spawn_test_server(home_host, home_dir.path().to_path_buf()).await;
    let client = reqwest::Client::new();

    // Upload targeting `?machine=remote-node` writes ONLY to remote_dir (not home_dir!).
    let up = client
        .post(format!("{home_base}/api/bots/avatars?machine=remote-node"))
        .header("authorization", "Bearer test-token")
        .header("content-type", "image/png")
        .body(TINY_PNG)
        .send()
        .await
        .unwrap();
    assert_eq!(up.status(), StatusCode::OK);
    let body: serde_json::Value = up.json().await.unwrap();
    let avatar_path = body["avatarPath"].as_str().unwrap();
    assert!(goat2_contracts::bot::is_valid_bot_avatar_path(avatar_path));
    let filename = avatar_path.rsplit('/').next().unwrap();
    assert!(
        remote_dir
            .path()
            .join("bots/avatars")
            .join(filename)
            .is_file()
    );
    assert!(!home_dir.path().join("bots/avatars").join(filename).exists());

    // Local GET without `?machine=` returns 404; GET with `?machine=remote-node` proxies from owning peer!
    let local_miss = client
        .get(format!("{home_base}{avatar_path}"))
        .send()
        .await
        .unwrap();
    assert_eq!(local_miss.status(), StatusCode::NOT_FOUND);

    let remote_hit = client
        .get(format!("{home_base}{avatar_path}?machine=remote-node"))
        .send()
        .await
        .unwrap();
    assert_eq!(remote_hit.status(), StatusCode::OK);
    assert_eq!(
        remote_hit.headers().get("content-type").unwrap(),
        "image/png"
    );
    assert_eq!(
        remote_hit.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(
        remote_hit.headers().get("content-security-policy").unwrap(),
        "default-src 'none'; sandbox"
    );
    assert_eq!(&remote_hit.bytes().await.unwrap()[..], TINY_PNG);

    // Revoked peer caller is denied fail-closed with 403 FORBIDDEN on peer_router.
    let denied_dialer: Arc<dyn PeerDialer> = Arc::new(InMemoryPeerDialer {
        target_device_id: "remote-node".into(),
        caller_node_id: "revoked-caller".into(),
        tx: peer_tx,
    });
    let denied_dir = tempfile::tempdir().unwrap();
    let denied_home = make_stub_host(
        denied_dir.path().to_path_buf(),
        "denied-home",
        Some(denied_dialer),
    );
    let (denied_base, denied_srv) =
        spawn_test_server(denied_home, denied_dir.path().to_path_buf()).await;
    let denied = client
        .post(format!(
            "{denied_base}/api/bots/avatars?machine=remote-node"
        ))
        .header("authorization", "Bearer test-token")
        .header("content-type", "image/png")
        .body(TINY_PNG)
        .send()
        .await
        .unwrap();
    assert!(denied.status() == StatusCode::FORBIDDEN || denied.status() == StatusCode::BAD_GATEWAY);

    home_srv.abort();
    denied_srv.abort();
    peer_srv.abort();
}
