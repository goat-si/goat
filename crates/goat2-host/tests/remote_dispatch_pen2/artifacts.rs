//! Lane AT PR 4 (docs/design/agent-attachments.md section 2): artifact.pull and artifact.push move a
//! file between threads on linked machines over Pen 2, checked with SHA-256, bounded and resumable
//! for pulls; the serving machine keeps to the thread's boundary; an older peer is refused before
//! anything is sent.

use super::agent_attachments::{artifact, linked_pair, refusal, sha};
use super::*;
use goat2_host::api::{ArtifactPullArgs, ArtifactPushArgs};
use serde_json::json;

const MIB: usize = 1024 * 1024;

/// 50 MB of bytes that differ from block to block.
fn big() -> Vec<u8> {
    (0..50 * MIB).map(|i| ((i / 7) ^ (i >> 13)) as u8).collect()
}

fn pull(host: &str, thread: &ThreadId, path: &str, key: &str) -> ArtifactPullArgs {
    serde_json::from_value(json!({
        "host": host, "threadId": thread, "path": path, "clientRequestId": key,
    }))
    .unwrap()
}

fn push(host: &str, thread: &ThreadId, path: &str, key: &str) -> ArtifactPushArgs {
    serde_json::from_value(json!({
        "host": host, "threadId": thread, "path": path, "clientRequestId": key,
    }))
    .unwrap()
}

/// A coordinator on peer-a and a worker it launched on peer-b.
async fn coordinator_and_worker() -> (
    PeerNodeHarness,
    PeerNodeHarness,
    Arc<LoopbackMeshDialer>,
    ThreadId,
    Caller,
    ThreadId,
) {
    let (peer_a, peer_b, dialer_b) = linked_pair().await;
    let (coord, caller) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "coord-artifacts",
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let launch: ThreadLaunchArgs = serde_json::from_value(json!({
        "title": "Worker",
        "host": "peer-b",
        "cwd": "/tmp",
        "scratch": true,
        "message": "build it",
        "clientRequestId": "artifacts-launch",
    }))
    .unwrap();
    let launched = unwrap_ok(peer_a.host.mcp().thread_launch(&caller, launch).await);
    let worker = ThreadId::new(launched["threadId"].as_str().unwrap());
    (peer_a, peer_b, dialer_b, coord, caller, worker)
}

#[tokio::test]
async fn a_50_mb_artifact_is_pulled_resumed_and_pushed_between_machines() {
    // The host-handler test of remote_dispatch.artifacts/1: advertised, and served below.
    assert!(
        goat2_host::ws::peer::MESH_CAPABILITIES
            .contains(&goat2_host::ws::peer::MESH_CAP_REMOTE_ARTIFACTS)
    );
    let (peer_a, peer_b, _dialer_b, coord, caller, worker) = coordinator_and_worker().await;
    let bytes = big();
    let digest = sha(&bytes);
    let remote = artifact(peer_b._dir.path(), &worker, "big.bin", &bytes);

    // A4: 50 MB over the peer link into the coordinator's artifacts/ folder.
    let pulled = unwrap_ok(
        peer_a
            .host
            .mcp()
            .artifact_pull(&caller, pull("peer-b", &worker, &remote, "pull-1"))
            .await,
    );
    assert_eq!(pulled["sha256"], json!(digest));
    assert_eq!(pulled["sizeBytes"], json!(bytes.len()));
    let local = std::path::PathBuf::from(pulled["path"].as_str().unwrap());
    assert!(local.starts_with(
        std::fs::canonicalize(peer_a._dir.path().join("threads").join(coord.as_str())).unwrap()
    ));
    assert_eq!(sha(&std::fs::read(&local).unwrap()), digest);
    // The same key answers again without moving anything.
    let again = unwrap_ok(
        peer_a
            .host
            .mcp()
            .artifact_pull(&caller, pull("peer-b", &worker, &remote, "pull-1"))
            .await,
    );
    assert_eq!(again["deduplicated"], json!(true));
    assert_eq!(again["path"], pulled["path"]);
    // The same key with another path is another call.
    assert_eq!(
        refusal(
            peer_a
                .host
                .mcp()
                .artifact_pull(&caller, pull("peer-b", &worker, "/etc/hosts", "pull-1"))
                .await
        ),
        "idempotency_mismatch"
    );

    // A stopped pull resumes from its part: 7 chunks already here finish to the same file.
    let folder = local.parent().unwrap().to_path_buf();
    let part = folder.join(format!(".{digest}.part"));
    std::fs::write(&part, &bytes[..7 * MIB]).unwrap();
    let resumed = unwrap_ok(
        peer_a
            .host
            .mcp()
            .artifact_pull(&caller, pull("peer-b", &worker, &remote, "pull-2"))
            .await,
    );
    assert_eq!(
        resumed["path"], pulled["path"],
        "the same bytes answer the file already here"
    );
    assert!(!part.exists(), "the part is published or removed");
    // A part that does not hold the file's bytes is the resumed start: the digest check refuses
    // the result, removes the part, and the next call copies it whole.
    std::fs::write(&part, vec![0u8; 7 * MIB]).unwrap();
    assert_eq!(
        refusal(
            peer_a
                .host
                .mcp()
                .artifact_pull(&caller, pull("peer-b", &worker, &remote, "pull-3"))
                .await
        ),
        "artifact_changed"
    );
    assert!(!part.exists());
    let whole = unwrap_ok(
        peer_a
            .host
            .mcp()
            .artifact_pull(&caller, pull("peer-b", &worker, &remote, "pull-4"))
            .await,
    );
    assert_eq!(whole["sha256"], json!(digest));
    // A pull resumed from a part that is already whole still ends its session on the other machine
    // (PR 4 review r2): five in a row never meet its limit of four.
    for n in 0..5 {
        std::fs::write(&part, &bytes).unwrap();
        let resumed = unwrap_ok(
            peer_a
                .host
                .mcp()
                .artifact_pull(
                    &caller,
                    pull("peer-b", &worker, &remote, &format!("whole-{n}")),
                )
                .await,
        );
        assert_eq!(resumed["path"], pulled["path"]);
    }

    // The serving machine keeps to the thread's boundary.
    // A pull that failed after its key was reserved keeps the key's arguments (PR 4 review r1).
    let missing = format!(
        "{}/missing.bin",
        std::path::Path::new(&remote).parent().unwrap().display()
    );
    assert_eq!(
        refusal(
            peer_a
                .host
                .mcp()
                .artifact_pull(&caller, pull("peer-b", &worker, &missing, "miss-1"))
                .await
        ),
        "attachment_not_found"
    );
    assert_eq!(
        refusal(
            peer_a
                .host
                .mcp()
                .artifact_pull(&caller, pull("peer-b", &worker, &remote, "miss-1"))
                .await
        ),
        "idempotency_mismatch"
    );
    let secret = artifact(peer_b._dir.path(), &worker, ".env", b"TOKEN=1\n");
    for (path, reason) in [
        ("/etc/hosts".to_owned(), "attachment_outside_boundary"),
        (secret, "attachment_secret_path"),
        (
            std::path::Path::new(&remote)
                .parent()
                .unwrap()
                .display()
                .to_string(),
            "not_a_file",
        ),
    ] {
        assert_eq!(
            refusal(
                peer_a
                    .host
                    .mcp()
                    .artifact_pull(
                        &caller,
                        pull("peer-b", &worker, &path, &format!("bad-{reason}"))
                    )
                    .await
            ),
            reason,
            "{path}"
        );
    }
    // A full peer (this harness's) may read any thread there, as its thread.read may.
    let (other, _) = create_active_thread(
        &peer_b.host,
        &peer_b.fake,
        "not-theirs",
        "Other",
        RuntimeMode::FullAccess,
    )
    .await;
    let theirs = artifact(peer_b._dir.path(), &other, "x.log", b"x");
    let read = unwrap_ok(
        peer_a
            .host
            .mcp()
            .artifact_pull(&caller, pull("peer-b", &other, &theirs, "full-peer"))
            .await,
    );
    assert_eq!(read["sha256"], json!(sha(b"x")));

    // A4 push: the coordinator's 50 MB file into the worker's artifacts/ folder.
    let outgoing = artifact(peer_a._dir.path(), &coord, "upload.bin", &bytes);
    let pushed = unwrap_ok(
        peer_a
            .host
            .mcp()
            .artifact_push(&caller, push("peer-b", &worker, &outgoing, "push-1"))
            .await,
    );
    assert_eq!(pushed["sha256"], json!(digest));
    let there = std::path::PathBuf::from(pushed["path"].as_str().unwrap());
    assert!(there.starts_with(
        std::fs::canonicalize(peer_b._dir.path().join("threads").join(worker.as_str())).unwrap()
    ));
    assert_eq!(sha(&std::fs::read(&there).unwrap()), digest);
    // The same bytes again answer the file there; other bytes under the name get -2.
    let same = unwrap_ok(
        peer_a
            .host
            .mcp()
            .artifact_push(&caller, push("peer-b", &worker, &outgoing, "push-2"))
            .await,
    );
    assert_eq!(same["path"], pushed["path"]);
    std::fs::create_dir_all(
        peer_a
            ._dir
            .path()
            .join("threads")
            .join(coord.as_str())
            .join("artifacts/small"),
    )
    .unwrap();
    let other_bytes = artifact(
        peer_a._dir.path(),
        &coord,
        "small/upload.bin",
        b"other bytes",
    );
    let renamed = unwrap_ok(
        peer_a
            .host
            .mcp()
            .artifact_push(&caller, push("peer-b", &worker, &other_bytes, "push-3"))
            .await,
    );
    assert_eq!(renamed["name"], json!("upload-2.bin"));
    // A hidden file is never sent; no part is left on the other machine.
    let hidden = artifact(peer_a._dir.path(), &coord, ".hidden", b"h");
    assert_eq!(
        refusal(
            peer_a
                .host
                .mcp()
                .artifact_push(&caller, push("peer-b", &worker, &hidden, "push-4"))
                .await
        ),
        "invalid_params"
    );
    let leftovers: Vec<_> = std::fs::read_dir(there.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".agent-put-"))
        .collect();
    assert!(leftovers.is_empty(), "no part left behind");

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

#[tokio::test]
async fn a_peer_without_artifacts_is_refused_before_anything_is_sent() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{MESH_CAP_REMOTE_ATTACHMENTS, MESH_CAP_REMOTE_DISPATCH};
    use tokio_tungstenite::tungstenite::Message;
    struct NoArtifacts(Arc<std::sync::atomic::AtomicUsize>);
    #[async_trait]
    impl PeerDialer for NoArtifacts {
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
                            MESH_CAP_REMOTE_ATTACHMENTS.into(),
                        ],
                        host_version: "test".into(),
                    },
                    machine: serde_json::from_value(json!({"nodeId":"peer-b", "name":"peer-b"}))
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
    a.host
        .set_peer_dialer(Arc::new(NoArtifacts(frames.clone())));
    let (coord, caller) = create_active_thread(
        &a.host,
        &a.fake,
        "coord-old-peer",
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let file = artifact(a._dir.path(), &coord, "out.log", b"log");
    let worker = ThreadId::new("thr_remote");
    assert_eq!(
        refusal(
            a.host
                .mcp()
                .artifact_pull(&caller, pull("peer-b", &worker, "/x/y.log", "old-pull"))
                .await
        ),
        "remote_outdated"
    );
    assert_eq!(
        refusal(
            a.host
                .mcp()
                .artifact_push(&caller, push("peer-b", &worker, &file, "old-push"))
                .await
        ),
        "remote_outdated"
    );
    assert_eq!(
        frames.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "nothing was sent"
    );
    a.host.shutdown().await;
}
