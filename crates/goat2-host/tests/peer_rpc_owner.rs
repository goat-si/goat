//! The owner side of peer RPC (goat2-host-mcp-dispatch) with the frame executors of goat2-host-ws: neither crate may
//! depend on the other, so the tests that need both live here.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, ProviderInstanceId, ProviderProbeResult};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_testkit as _;
use serde_json::{Value, json};

async fn settings_host() -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
            .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch))
            .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript::default());
    let probe: ProviderProbeResult = serde_json::from_value(json!({
        "installed": true,
        "version": "1.0.0",
        "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": [{ "slug": "gpt-test", "name": "gpt-test", "isCustom": false, "isDefault": true, "capabilities": null }],
        "checkedAt": "2026-12-04T00:00:00Z"
    }))
    .unwrap();
    codex.set_probe(Ok(probe));
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::from([(
        "codex".to_owned(),
        Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
    )]);
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.start(&[]).await.unwrap();
    (host, codex, dir)
}

/// A peer's settings command (a provider change: peer RPC entry, settings match, serialized command
/// path, its execute part) runs on a 1.25 MiB thread stack. A debug build keeps every temporary of
/// an async fn in its stack frame, and this chain once took over 1.9 MB of a 2 MB test thread
/// (#4714); each stage now runs in its own boxed frame, on the same task. An overflow aborts the
/// test binary.
#[test]
fn a_peer_settings_command_fits_a_small_thread_stack() {
    // Measured in a debug build (macOS arm64): 1621 KiB before the split, 826 KiB after.
    const STACK: usize = 1280 * 1024;
    let run = std::thread::Builder::new().stack_size(STACK).spawn(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (host, _codex, _dir) = settings_host().await;
            let access = goat2_host_peer::access::PeerAccess::new("self-host");
            access.set_members(["self-host", "node-a"].map(str::to_owned).into());
            let peer = goat2_host_peer::peer::Peer {
                node_id: "node-a".into(),
                name: "node-a".into(),
            };
            let frame = ClientFrame::SetProviderInstance {
                req_id: "p1".into(),
                client_request_id: "p1".into(),
                create_only: false,
                machine: None,
                instance_id: ProviderInstanceId::new("codex-peer"),
                driver: "codex".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: Some("Peer".into()),
                config: Default::default(),
                environment: Vec::new(),
            };
            let request = goat2_host_peer::rpc::PeerRpcRequest {
                req_id: "r1".into(),
                body: goat2_host_peer::rpc::PeerRpcBody::UiSettings {
                    frame: Box::new(frame),
                },
                brain_fence: None,
            };
            let handled = goat2_host::mcp::remote_dispatch::handle_peer_rpc_with_access(
                &host,
                &peer,
                request.clone(),
                Some(&access),
            );
            let size = std::mem::size_of_val(&handled);
            eprintln!("peer RPC future: {size} bytes");
            assert!(size <= 16 * 1024, "peer RPC future is {size} bytes");
            drop(handled);
            // The way a peer stream runs it: through WsHost and the installed tool surface.
            let reply = WsHost::handle_peer_rpc_with_access(&host, &peer, request, &access).await;
            assert!(reply.error.is_none(), "{reply:?}");
            // The settings handler answers its own Result inside a successful RPC response.
            let answer = reply.value.expect("a settings answer");
            serde_json::from_value::<Result<Value, goat2_contracts::CommandError>>(answer)
                .expect("a settings result")
                .expect("the provider change ran");
            host.shutdown().await;
        });
    });
    run.unwrap().join().expect("the peer settings command ran");
}

/// Lane RP (moved from `goat2-host-core/src/mcp/remote_dispatch_security_tests.rs`, P16-1 C1.3):
/// a full peer's Add project runs on this host: browse lists this host's folders, and open/create
/// make this host's project, under a request key bound to the Pen-proved sender.
#[tokio::test]
async fn ui_projects_browse_open_and_create_run_here_for_a_full_peer() {
    use goat2_host::mcp::remote_dispatch::handle_peer_rpc_with_access;
    use goat2_host_peer::access::PeerAccess;
    use goat2_host_peer::peer::Peer;
    use goat2_host_peer::rpc::{PeerRpcBody, PeerRpcRequest, PeerRpcResponse};

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            "/tmp".into(),
        )
        .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch)),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let full_peer = Peer {
        node_id: "full-peer".into(),
        name: "full-peer".into(),
    };
    let access = PeerAccess::new("self-host");
    access.set_members(["self-host", "full-peer"].map(str::to_owned).into());

    let existing = dir.path().join("existing-app");
    std::fs::create_dir(&existing).unwrap();
    let run = |frame: serde_json::Value| {
        let req = PeerRpcRequest::new(
            "req",
            PeerRpcBody::UiProjects {
                frame: Box::new(serde_json::from_value(frame).unwrap()),
            },
        );
        handle_peer_rpc_with_access(&host, &full_peer, req, Some(&access))
    };
    let ok = |resp: PeerRpcResponse| -> serde_json::Value {
        assert!(resp.ok, "{resp:?}");
        let value = resp.value.expect("value");
        value
            .get("Ok")
            .cloned()
            .unwrap_or_else(|| panic!("{value}"))
    };

    let browse = ok(run(serde_json::json!({
        "type": "browse_directory", "reqId": "b", "clientRequestId": "b",
        "partialPath": format!("{}/", dir.path().display())
    }))
    .await);
    let names: Vec<&str> = browse["directoryBrowse"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert!(names.contains(&"existing-app"), "{browse}");

    let open = serde_json::json!({
        "type": "open_project_folder", "reqId": "o", "clientRequestId": "open-1",
        "workspaceRoot": existing.to_string_lossy()
    });
    let opened = ok(run(open.clone()).await);
    assert_eq!(opened["projectOpened"]["created"], true, "{opened}");
    let id = opened["projectOpened"]["project"]["id"].clone();
    let again = ok(run(open).await);
    assert_eq!(again["projectOpened"]["project"]["id"], id);

    let fresh = dir.path().join("fresh-app");
    let created = ok(run(serde_json::json!({
        "type": "create_project", "reqId": "c", "clientRequestId": "create-1",
        "title": "fresh-app", "workspaceRoot": fresh.to_string_lossy(),
        "createWorkspaceRootIfMissing": true
    }))
    .await);
    assert_eq!(created["projectCreated"]["title"], "fresh-app", "{created}");
    assert!(fresh.is_dir());
    assert_eq!(host.watch_projects().unwrap().borrow().len(), 2);

    let wire = |frame: serde_json::Value| {
        serde_json::from_value::<PeerRpcRequest>(serde_json::json!({
            "reqId": "r",
            "body": {"op": "ui_projects", "frame": frame}
        }))
    };
    let browse = serde_json::json!({
        "type": "browse_directory", "reqId": "b", "clientRequestId": "b", "partialPath": "~/"
    });
    assert!(wire(browse.clone()).is_ok());
    let mut two_hop = browse;
    two_hop["machine"] = serde_json::json!({"nodeId": "elsewhere", "name": "elsewhere"});
    assert!(wire(two_hop).is_err());

    host.shutdown().await;
}

/// A Fleet Hub request needs its own negotiated session: on an ordinary peer RPC stream it closes the stream, as the
/// first request and after an answered one. Moved from goat2-host-ws (`ws/peer/rpc.rs`).
#[tokio::test]
async fn fleet_hub_requires_negotiation_for_first_and_subsequent_requests() {
    use std::collections::BTreeSet;

    use futures_util::{SinkExt, StreamExt};
    use goat2_host::ws::WsOptions;
    use goat2_host::ws::peer::{Peer, PeerAccess, peer_io, peer_router, serve_peers};
    use goat2_host_peer::peer::{FLEET_HUB_HEADER, MESH_CAP_FLEET_HUB, PEER_RPC_PATH};
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::{Message as Frame, client::IntoClientRequest};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (store, _) = LaneAStore::open_unsynced(path).unwrap();
    let host = Arc::new(
        Host::open(
            HostOptions::new(
                path.to_path_buf(),
                1,
                "test".into(),
                path.display().to_string(),
            )
            .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch)),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(path).unwrap(),
        )
        .unwrap(),
    );
    host.set_machine(goat2_contracts::MachineRef {
        node_id: "desktop".into(),
        name: "Desktop".into(),
    });
    let access = PeerAccess::new("local-node");
    access.set_members(BTreeSet::from(["peer".into()]));
    access.set_fleet_hub_mesh(Some("mesh"));
    let (tx, rx) = mpsc::channel(4);
    let router = peer_router(host.clone(), access, WsOptions::default());
    let server = tokio::spawn(serve_peers(rx, router));
    for prior_request in [false, true] {
        let (client, stream) = tokio::io::duplex(65536);
        tx.send((
            peer_io(Vec::new(), stream),
            Peer {
                node_id: "peer".into(),
                name: "Peer".into(),
            },
        ))
        .await
        .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://peer{PEER_RPC_PATH}"), client)
                .await
                .unwrap();
        let hello: Value =
            serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert!(
            !hello["hello"]["capabilities"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == MESH_CAP_FLEET_HUB)
        );
        if prior_request {
            ws.send(Frame::Text(
                json!({"reqId":"prior","body":{"op":"ui_list_refs","request":{"cwd":""}}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            let reply: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(reply["reqId"], "prior");
            assert_eq!(reply["error"]["reason"], "invalid_request");
        }
        let request = json!({"reqId":"hub","body":{"op":"fleet_hub","v":1,"scope":"a".repeat(64),"request":{"kind":"describe"}}});
        ws.send(Frame::Text(request.to_string().into()))
            .await
            .unwrap();
        let reply = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
            .await
            .unwrap();
        assert!(matches!(
            reply,
            None | Some(Err(_)) | Some(Ok(Frame::Close(_)))
        ));
    }
    let (client, stream) = tokio::io::duplex(65536);
    tx.send((
        peer_io(Vec::new(), stream),
        Peer {
            node_id: "peer".into(),
            name: "Peer".into(),
        },
    ))
    .await
    .unwrap();
    let mut upgrade = format!("ws://peer{PEER_RPC_PATH}")
        .into_client_request()
        .unwrap();
    upgrade
        .headers_mut()
        .insert(FLEET_HUB_HEADER, "a".repeat(64).parse().unwrap());
    let outcome = tokio_tungstenite::client_async(upgrade, client).await;
    assert!(
        matches!(outcome, Err(tokio_tungstenite::tungstenite::Error::Http(ref response)) if response.status() == 403)
    );
    server.abort();
    host.shutdown().await;
}
