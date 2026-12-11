//! Lane AT PR 2 (docs/design/agent-attachments.md "Remote target"): an agent's files reach a thread
//! on another machine over Pen 2, stored in that thread's blobs with the bytes the sender hashed; a
//! peer without the capability is refused before anything is sent.

use super::*;
use serde_json::json;

const LOG: &[u8] = b"remote build failed at step 3\n";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nremote-screenshot-bytes";

pub(super) fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A file in the calling thread's own `artifacts/` folder on its machine.
pub(super) fn artifact(
    host_dir: &std::path::Path,
    thread: &ThreadId,
    name: &str,
    bytes: &[u8],
) -> String {
    let dir = host_dir
        .join("threads")
        .join(thread.as_str())
        .join("artifacts");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path.to_string_lossy().into_owned()
}

pub(super) fn inputs(host: &Host, thread: &ThreadId) -> Vec<goat2_contracts::InputAccepted> {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|l| match l.event {
            LogEvent::InputAccepted(i) => Some(i),
            _ => None,
        })
        .collect()
}

pub(super) fn stored(
    dir: &std::path::Path,
    thread: &ThreadId,
    a: &goat2_contracts::ChatAttachment,
) -> Vec<u8> {
    let blob = a.blob.as_ref().expect("bound blob");
    std::fs::read(dir.join("threads").join(thread.as_str()).join(&blob.path)).unwrap()
}

#[tokio::test]
async fn files_reach_a_thread_on_another_machine_with_the_bytes_the_sender_hashed() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    let dialer_a = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer_a);
    let dialer_b = LoopbackMeshDialer::new("peer-b", "peer-b");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b);
    let (coord, caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-files",
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let log = artifact(peer_a._dir.path(), &coord, "build.log", LOG);
    let shot = artifact(peer_a._dir.path(), &coord, "shot.png", PNG);

    // A2: thread.launch on peer-b with a file and no message.
    let launch: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "Look at the log",
        "host": "peer-b",
        "cwd": "/tmp",
        "scratch": true,
        "clientRequestId": "remote-files-1",
        "attachments": [log],
    }))
    .unwrap();
    let launched = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_launch(&caller, launch.clone())
            .await,
    );
    let remote = ThreadId::new(launched["threadId"].as_str().unwrap());
    let first = inputs(&peer_b.host, &remote);
    assert_eq!(first.len(), 1, "an attachment-only launch starts its run");
    assert_eq!(first[0].attachments.len(), 1);
    let a = &first[0].attachments[0];
    assert_eq!(
        (a.name.as_str(), a.mime_type.as_str()),
        ("build.log", "text/plain")
    );
    assert_eq!(sha(&stored(peer_b._dir.path(), &remote, a)), sha(LOG));

    // A keyed retry: the peer answers that the launch happened; nothing moves, no second thread.
    let cards = peer_b.host.store().cards().len();
    let retry = unwrap_ok(peer_a.host.mcp().thread_launch(&caller, launch).await);
    assert_eq!(retry["threadId"], json!(remote));
    assert_eq!(peer_b.host.store().cards().len(), cards);
    assert_eq!(inputs(&peer_b.host, &remote).len(), 1);

    // The key is bound to the paths it was first called with (PR 2 review r2): a file changed
    // at the same path still answers the first launch, since it is not read again; another path
    // with the same name and bytes, or no files, is another call.
    std::fs::write(&log, b"rewritten since the launch\n").unwrap();
    let replay: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "Look at the log",
        "host": "peer-b",
        "cwd": "/tmp",
        "scratch": true,
        "clientRequestId": "remote-files-1",
        "attachments": [log],
    }))
    .unwrap();
    let replayed = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_launch(&caller, replay.clone())
            .await,
    );
    assert_eq!(replayed["threadId"], json!(remote));
    assert_eq!(replayed["deduplicated"], json!(true));
    let elsewhere = {
        let dir = std::path::Path::new(&shot).parent().unwrap().join("copy");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("build.log");
        std::fs::write(&path, LOG).unwrap();
        path.to_string_lossy().into_owned()
    };
    for attachments in [json!([elsewhere]), json!([])] {
        let mut other = replay.clone();
        other.attachments = serde_json::from_value(attachments).unwrap();
        match peer_a.host.mcp().thread_launch(&caller, other).await {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "idempotency_mismatch"),
            answer => panic!("expected a mismatch, got {answer:?}"),
        }
    }
    assert_eq!(peer_b.host.store().cards().len(), cards);
    assert_eq!(inputs(&peer_b.host, &remote).len(), 1);

    // thread.send to that thread with an image.
    let send: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": remote,
        "host": "peer-b",
        "text": "and the screenshot",
        "clientRequestId": "remote-files-send-1",
        "attachments": [shot],
    }))
    .unwrap();
    let sent = unwrap_ok(peer_a.host.mcp().thread_send(&caller, send).await);
    assert_eq!(sent["host"], json!("peer-b"));
    let all = inputs(&peer_b.host, &remote);
    let with_image = all
        .iter()
        .find(|i| i.attachments.iter().any(|a| a.name == "shot.png"))
        .expect("the image arrived");
    let image = &with_image.attachments[0];
    assert_eq!(image.kind, goat2_contracts::ChatAttachmentType::Image);
    assert_eq!(sha(&stored(peer_b._dir.path(), &remote, image)), sha(PNG));

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

#[tokio::test]
async fn an_older_peer_is_refused_before_anything_is_sent() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{MESH_CAP_REMOTE_DISPATCH, MESH_CAP_REMOTE_SEND_MODE};
    use tokio_tungstenite::tungstenite::Message;
    struct OlderPeer(
        Arc<std::sync::atomic::AtomicUsize>,
        Arc<std::sync::atomic::AtomicBool>,
    );
    #[async_trait]
    impl PeerDialer for OlderPeer {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let frames = self.0.clone();
            let closed = self.1.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                // Dispatches and applies a send mode, but takes no agent attachments.
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            MESH_CAP_REMOTE_DISPATCH.into(),
                            MESH_CAP_REMOTE_SEND_MODE.into(),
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
                // The caller's stream ended: every frame it sent was counted.
                closed.store(true, std::sync::atomic::Ordering::SeqCst);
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
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    a.host
        .set_peer_dialer(Arc::new(OlderPeer(frames.clone(), closed.clone())));
    let (coord, caller) = create_active_thread(
        &a.host,
        &a.fake,
        "coord-older",
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let log = artifact(a._dir.path(), &coord, "build.log", LOG);
    let send: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": "thr_remote",
        "host": "peer-b",
        "text": "see attached",
        "clientRequestId": "older-1",
        "attachments": [log],
    }))
    .unwrap();
    let refused = a.host.mcp().thread_send(&caller, send).await;
    let SurfaceResult::Error { error } = &refused else {
        panic!("{refused:?}")
    };
    assert_eq!(error.reason, "remote_outdated", "{refused:?}");
    // Bounded wait for the refused call's stream to end, then count what reached the peer.
    let started = Instant::now();
    while !closed.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "stream never closed"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(
        frames.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "nothing was sent to the older peer"
    );
    a.host.shutdown().await;
}

/// Peers wired to each other over loopback Pen 2 (each host's dialer reaches the other).
pub(super) async fn linked_pair() -> (PeerNodeHarness, PeerNodeHarness, Arc<LoopbackMeshDialer>) {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    let dialer_a = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer_a.register("peer-b", "peer-b", peer_b.streams.clone());
    peer_a.host.set_peer_dialer(dialer_a);
    let dialer_b = LoopbackMeshDialer::new("peer-b", "peer-b");
    dialer_b.register("peer-a", "peer-a", peer_a.streams.clone());
    peer_b.host.set_peer_dialer(dialer_b.clone());
    (peer_a, peer_b, dialer_b)
}

pub(super) fn report(
    key: &str,
    summary: &str,
    attachments: Option<Vec<String>>,
) -> OriginReportArgs {
    OriginReportArgs {
        status: OriginReportStatus::Progress,
        summary: summary.into(),
        client_request_id: Some(key.into()),
        attachments,
    }
}

pub(super) fn refusal(answer: SurfaceResult) -> String {
    match answer {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_report_carries_a_screenshot_to_its_origin_on_another_machine_and_on_this_one() {
    // The host-handler test of remote_dispatch.report_attachments/1: advertised, and taken below.
    assert!(
        goat2_host::ws::peer::MESH_CAPABILITIES
            .contains(&goat2_host::ws::peer::MESH_CAP_REMOTE_REPORT_ATTACHMENTS)
    );
    let (peer_a, peer_b, _dialer_b) = linked_pair().await;
    let (coord, caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-report-files",
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let launch: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "Worker",
        "host": "peer-b",
        "cwd": "/tmp",
        "scratch": true,
        "message": "work and report back",
        "clientRequestId": "report-files-launch",
    }))
    .unwrap();
    let launched = unwrap_ok(peer_a.host.mcp().thread_launch(&caller, launch).await);
    let worker = ThreadId::new(launched["threadId"].as_str().unwrap());
    let worker_caller = wait_for_active_caller(&peer_b.host, &peer_b.fake, &worker).await;

    // A3 remote: the worker's screenshot arrives with its report in the coordinator's thread.
    let shot = artifact(peer_b._dir.path(), &worker, "shot.png", PNG);
    let sent = unwrap_ok(
        peer_b
            .host
            .mcp()
            .origin_report(
                &worker_caller,
                report(
                    "rpt-files-1",
                    "see the screenshot",
                    Some(vec![shot.clone()]),
                ),
            )
            .await,
    );
    assert_eq!(sent["delivery"], json!("origin"));
    let with_shot = |host: &Host, thread: &ThreadId| {
        inputs(host, thread)
            .into_iter()
            .filter(|i| i.attachments.iter().any(|a| a.name == "shot.png"))
            .collect::<Vec<_>>()
    };
    let arrived = with_shot(&peer_a.host, &coord);
    assert_eq!(arrived.len(), 1, "the report's wake carries the image");
    assert!(arrived[0].text.contains("see the screenshot"));
    let image = &arrived[0].attachments[0];
    assert_eq!(image.kind, goat2_contracts::ChatAttachmentType::Image);
    assert_eq!(sha(&stored(peer_a._dir.path(), &coord, image)), sha(PNG));

    // A keyed retry answers again and moves nothing; other files under the key are refused.
    let again = unwrap_ok(
        peer_b
            .host
            .mcp()
            .origin_report(
                &worker_caller,
                report(
                    "rpt-files-1",
                    "see the screenshot",
                    Some(vec![shot.clone()]),
                ),
            )
            .await,
    );
    assert_eq!(again["deduplicated"], json!(true));
    let log = artifact(peer_b._dir.path(), &worker, "build.log", LOG);
    for other in [Some(vec![log.clone()]), None] {
        let changed = peer_b
            .host
            .mcp()
            .origin_report(
                &worker_caller,
                report("rpt-files-1", "see the screenshot", other),
            )
            .await;
        assert_eq!(refusal(changed), "idempotency_mismatch");
    }
    assert_eq!(with_shot(&peer_a.host, &coord).len(), 1);

    // A3 local: a thread launched on this machine reports a file to its launcher.
    let local: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "Local worker",
        "cwd": "/tmp",
        "scratch": true,
        "message": "work and report back",
        "clientRequestId": "report-files-local",
    }))
    .unwrap();
    let launched = unwrap_ok(peer_a.host.mcp().thread_launch(&caller, local).await);
    let child = ThreadId::new(launched["threadId"].as_str().unwrap());
    let child_caller = wait_for_active_caller(&peer_a.host, &peer_a.fake, &child).await;
    let child_log = artifact(peer_a._dir.path(), &child, "build.log", LOG);
    let sent = unwrap_ok(
        peer_a
            .host
            .mcp()
            .origin_report(
                &child_caller,
                report("rpt-local-1", "the log", Some(vec![child_log])),
            )
            .await,
    );
    assert_eq!(sent["delivery"], json!("launcher"));
    let got = inputs(&peer_a.host, &coord)
        .into_iter()
        .find(|i| i.text.contains("the log") && !i.attachments.is_empty())
        .expect("the launcher's wake carries the file");
    assert_eq!(got.attachments[0].name, "build.log");
    assert_eq!(
        sha(&stored(peer_a._dir.path(), &coord, &got.attachments[0])),
        sha(LOG)
    );

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

#[tokio::test]
async fn an_origin_without_report_files_is_refused_before_the_sequence_moves() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{
        MESH_CAP_REMOTE_ATTACHMENTS, MESH_CAP_REMOTE_DISPATCH, MESH_CAP_REMOTE_SEND_MODE,
    };
    use tokio_tungstenite::tungstenite::Message;
    /// An origin on a build that takes files for sends and launches, not with reports.
    struct NoReportFiles(Arc<std::sync::atomic::AtomicUsize>);
    #[async_trait]
    impl PeerDialer for NoReportFiles {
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
                            MESH_CAP_REMOTE_SEND_MODE.into(),
                            MESH_CAP_REMOTE_ATTACHMENTS.into(),
                        ],
                        host_version: "test".into(),
                    },
                    machine: serde_json::from_value(
                        serde_json::json!({"nodeId":"peer-a", "name":"peer-a"}),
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
                peer_node_id: "peer-a".into(),
                peer_name: "peer-a".into(),
                expect_device: Some("peer-a".into()),
            })
        }
    }
    let (peer_a, peer_b, dialer_b) = linked_pair().await;
    let (_coord, caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-old-origin",
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let launch: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "Worker",
        "host": "peer-b",
        "cwd": "/tmp",
        "scratch": true,
        "message": "work and report back",
        "clientRequestId": "old-origin-launch",
    }))
    .unwrap();
    let launched = unwrap_ok(peer_a.host.mcp().thread_launch(&caller, launch).await);
    let worker = ThreadId::new(launched["threadId"].as_str().unwrap());
    let worker_caller = wait_for_active_caller(&peer_b.host, &peer_b.fake, &worker).await;
    let shot = artifact(peer_b._dir.path(), &worker, "shot.png", PNG);

    let frames = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    peer_b
        .host
        .set_peer_dialer(Arc::new(NoReportFiles(frames.clone())));
    let refused = peer_b
        .host
        .mcp()
        .origin_report(
            &worker_caller,
            report("old-1", "see the screenshot", Some(vec![shot])),
        )
        .await;
    assert_eq!(refusal(refused), "remote_outdated");
    assert_eq!(
        frames.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "nothing was sent"
    );
    // The next report (on the real origin) is the first of its sequence.
    peer_b.host.set_peer_dialer(dialer_b);
    let next = unwrap_ok(
        peer_b
            .host
            .mcp()
            .origin_report(&worker_caller, report("old-2", "plain report", None))
            .await,
    );
    assert_eq!(next["sequence"], json!(1));

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}
