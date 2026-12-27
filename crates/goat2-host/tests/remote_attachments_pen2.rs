//! A person's attachments for a thread on another machine (Pen 2 peer link, `/mesh/rpc`).
//!
//! Two real hosts on the loopback peer harness of `remote_dispatch_pen2.rs`: `peer-a` owns the
//! thread, `peer-b` is the machine the person's app is paired to. The composer uploads the files to
//! `peer-b` as drafts; the send carries their bytes to `peer-a` (crates/goat2-host-core/src/mcp/
//! remote_attachments.rs) and the message there names `peer-a`'s own uploads.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    AttachmentImageMimeType, AttachmentUploadRequest, ChatAttachment, ChatAttachmentType,
    ClientFrame, InputMode, LogEvent, MachineRef, ModelSelection, RuntimeMode, ThreadId,
    ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, PeerRole, peer_io, peer_router, serve_peers};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-remote-attachment-image-bytes";

struct Node {
    dir: tempfile::TempDir,
    host: Host,
    access: Arc<PeerAccess>,
    streams: mpsc::Sender<(PeerIo, Peer)>,
    _server: tokio::task::JoinHandle<()>,
}

type PeerAccept = mpsc::Sender<(PeerIo, Peer)>;

/// Connects the caller to other hosts' real peer routers over in-memory streams.
struct Loopback {
    caller: Peer,
    peers: Mutex<HashMap<String, (String, PeerAccept)>>,
}

impl Loopback {
    fn new(caller: &str) -> Arc<Self> {
        Arc::new(Self {
            caller: Peer {
                node_id: caller.into(),
                name: caller.into(),
            },
            peers: Mutex::new(HashMap::new()),
        })
    }
    fn register(&self, node: &str, streams: PeerAccept) {
        self.peers
            .lock()
            .unwrap()
            .insert(node.into(), (node.into(), streams));
    }
}

#[async_trait]
impl PeerDialer for Loopback {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (node, tx) = self
            .peers
            .lock()
            .unwrap()
            .get(host)
            .cloned()
            .ok_or_else(|| RemoteDialError::UnknownPeer(host.into()))?;
        let (client, server) = tokio::io::duplex(1 << 16);
        tx.send((peer_io(Vec::new(), server), self.caller.clone()))
            .await
            .map_err(|_| RemoteDialError::Unreachable(format!("peer '{host}' closed")))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: node.clone(),
            peer_name: host.into(),
            expect_device: Some(node),
        })
    }
}

async fn node(node_id: &str) -> Node {
    node_with_clock(node_id, None).await
}

/// A host whose upload clock (URL expiry, sweep) is §clock§ when given.
async fn node_with_clock(node_id: &str, clock: Option<Arc<AtomicU64>>) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    if let Some(clock) = clock {
        opts.upload_clock = Some(Arc::new(move || clock.load(Ordering::SeqCst)));
    }
    opts.memory_sample = Duration::from_secs(3600);
    opts.child_coalesce = Duration::from_millis(10);
    opts.collect_window = Duration::from_millis(10);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: true,
        turn_ms: 10,
        ..FakeScript::default()
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_machine(machine(node_id));
    host.start(&[]).await.unwrap();
    let access = PeerAccess::new(node_id);
    access.set_members(
        ["peer-a", "peer-b"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>(),
    );
    let (streams, rx) = mpsc::channel(32);
    let router = peer_router(Arc::new(host.clone()), access.clone(), WsOptions::default());
    Node {
        dir,
        host,
        access,
        streams,
        _server: tokio::spawn(serve_peers(rx, router)),
    }
}

fn machine(node_id: &str) -> MachineRef {
    serde_json::from_value(serde_json::json!({"nodeId": node_id, "name": node_id})).unwrap()
}

async fn thread(host: &Host) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: "start".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: Some("Owner thread".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::Auto),
        cwd: Some("/tmp".into()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

/// What the composer does for a thread on another machine: a draft upload on its own host.
async fn draft(
    host: &Host,
    key: &str,
    request: AttachmentUploadRequest,
    bytes: &[u8],
) -> ChatAttachment {
    let url = host
        .command(ClientFrame::CreateAttachmentUploadUrl {
            req_id: key.into(),
            client_request_id: key.into(),
            thread_id: None,
            attachment: request,
        })
        .await
        .unwrap()
        .attachment_upload
        .unwrap();
    let token = url
        .relative_url
        .strip_prefix("/api/attachments/upload/")
        .unwrap()
        .to_owned();
    host.attachment_uploads()
        .put(
            token,
            Some(bytes.len() as u64),
            axum::body::Body::from(bytes.to_vec()),
        )
        .await
        .unwrap()
}

fn image(bytes: &[u8]) -> AttachmentUploadRequest {
    AttachmentUploadRequest::Image {
        name: "shot.png".into(),
        mime_type: AttachmentImageMimeType::Png,
        size_bytes: bytes.len() as u64,
    }
}

fn file(name: &str, bytes: &[u8]) -> AttachmentUploadRequest {
    AttachmentUploadRequest::File {
        name: name.into(),
        mime_type: "application/pdf".into(),
        size_bytes: bytes.len() as u64,
    }
}

fn send(key: &str, thread: &ThreadId, to: &str, attachments: Vec<ChatAttachment>) -> ClientFrame {
    ClientFrame::SendInput {
        machine: Some(machine(to)),
        context_records: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        text: format!("see attached ({key})"),
        mode: InputMode::Followup,
        attachments: Some(attachments),
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    }
}

/// The inputs in the owner's thread log that name attachments.
fn inputs(node: &Node, thread: &ThreadId) -> Vec<(String, Vec<ChatAttachment>)> {
    node.host
        .store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) => Some((input.text, input.attachments)),
            _ => None,
        })
        .filter(|(text, _)| text.starts_with("see attached"))
        .collect()
}

fn blob_bytes(node: &Node, thread: &ThreadId, attachment: &ChatAttachment) -> Vec<u8> {
    let blob = attachment
        .blob
        .as_ref()
        .expect("a stored attachment names its blob");
    std::fs::read(
        node.dir
            .path()
            .join("threads")
            .join(thread.as_str())
            .join(&blob.path),
    )
    .unwrap()
}

/// Uploads the owner's thread record holds (0 when it has none).
fn owner_uploads(node: &Node, thread: &ThreadId) -> usize {
    let path = node
        .dir
        .path()
        .join("threads")
        .join(thread.as_str())
        .join("uploads")
        .join("uploads.json");
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["uploads"]
            .as_object()
            .map_or(0, |u| u.len()),
        Err(_) => 0,
    }
}

fn big_file() -> Vec<u8> {
    // Three full chunks and a partial one.
    (0..(3 * 1024 * 1024 + 12_345))
        .map(|i| (i % 251) as u8)
        .collect()
}

async fn pair() -> (Node, Node, Arc<Loopback>) {
    let a = node("peer-a").await;
    let b = node("peer-b").await;
    let dialer = Loopback::new("peer-b");
    dialer.register("peer-a", a.streams.clone());
    b.host.set_peer_dialer(dialer.clone());
    (a, b, dialer)
}

/// Attach on B for a thread A owns: A's log has the message with A's own attachments, whose bytes
/// and types are the ones uploaded on B; a repeat is the same message, and the same file sent again
/// in another message reuses A's copy.
#[tokio::test]
async fn attachments_reach_the_thread_on_its_own_machine() {
    let (a, b, _dialer) = pair().await;
    let tid = thread(&a.host).await;
    let pdf = big_file();
    let shot = draft(&b.host, "up-img", image(PNG), PNG).await;
    let report = draft(&b.host, "up-pdf", file("Report.pdf", &pdf), &pdf).await;
    let frame = send(
        "ui-send",
        &tid,
        "peer-a",
        vec![shot.clone(), report.clone()],
    );
    b.host.command(frame.clone()).await.unwrap();

    let sent = inputs(&a, &tid);
    assert_eq!(sent.len(), 1, "one message on the owner");
    let got = &sent[0].1;
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].kind, ChatAttachmentType::Image);
    assert_eq!(
        (
            got[0].name.as_str(),
            got[0].mime_type.as_str(),
            got[0].size_bytes
        ),
        ("shot.png", "image/png", PNG.len() as u64)
    );
    assert_eq!(got[1].kind, ChatAttachmentType::File);
    assert_eq!(
        (
            got[1].name.as_str(),
            got[1].mime_type.as_str(),
            got[1].size_bytes
        ),
        ("Report.pdf", "application/pdf", pdf.len() as u64)
    );
    assert_ne!(got[0].id, shot.id, "the owner names its own upload");
    assert_ne!(got[1].id, report.id);
    assert_eq!(blob_bytes(&a, &tid, &got[0]), PNG);
    assert_eq!(blob_bytes(&a, &tid, &got[1]), pdf);
    assert_eq!(owner_uploads(&a, &tid), 2);
    assert_eq!(
        a.host.remote_dispatch().attachment_receiver().transfers(),
        0
    );

    // The same send again is the same message.
    b.host.command(frame).await.unwrap();
    assert_eq!(inputs(&a, &tid).len(), 1);
    // The same file in another message: a second message, no second copy on the owner.
    b.host
        .command(send("ui-send-2", &tid, "peer-a", vec![report]))
        .await
        .unwrap();
    let sent = inputs(&a, &tid);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].1[0].id, got[1].id);
    assert_eq!(owner_uploads(&a, &tid), 2);
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// The owner is offline: the send is refused with a reason the person can act on, nothing reaches
/// the owner, and the drafts stay, so the same send works once the owner is back.
#[tokio::test]
async fn an_offline_owner_refuses_the_send_and_keeps_the_files() {
    let a = node("peer-a").await;
    let b = node("peer-b").await;
    let dialer = Loopback::new("peer-b");
    b.host.set_peer_dialer(dialer.clone());
    let tid = thread(&a.host).await;
    let shot = draft(&b.host, "up-img", image(PNG), PNG).await;
    let frame = send("ui-offline", &tid, "peer-a", vec![shot]);
    let error = b.host.command(frame.clone()).await.unwrap_err();
    assert_eq!(error.reason, "peer_unreachable");
    assert!(error.retryable);
    assert!(error.message.contains("peer-a"), "{}", error.message);
    assert!(inputs(&a, &tid).is_empty());
    assert_eq!(owner_uploads(&a, &tid), 0);

    dialer.register("peer-a", a.streams.clone());
    b.host.command(frame).await.unwrap();
    let sent = inputs(&a, &tid);
    assert_eq!(sent.len(), 1);
    assert_eq!(blob_bytes(&a, &tid, &sent[0].1[0]), PNG);
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// A file larger than the owner takes is refused from the offer: no upload, no bytes, no message
/// on the owner, and the person is told which file and why.
#[tokio::test]
async fn a_file_larger_than_the_owner_takes_is_refused_before_any_byte() {
    let (a, b, _dialer) = pair().await;
    let tid = thread(&a.host).await;
    a.host
        .remote_dispatch()
        .attachment_receiver()
        .set_size_limit_for_tests(1024);
    let small = draft(&b.host, "up-img", image(PNG), PNG).await;
    let pdf = big_file();
    let report = draft(&b.host, "up-pdf", file("Report.pdf", &pdf), &pdf).await;
    let error = b
        .host
        .command(send("ui-big", &tid, "peer-a", vec![small, report]))
        .await
        .unwrap_err();
    assert_eq!(error.reason, "payload_too_large");
    assert!(!error.retryable);
    assert!(
        error.message.contains("Report.pdf") && error.message.contains("peer-a"),
        "{}",
        error.message
    );
    assert!(inputs(&a, &tid).is_empty(), "no partial message");
    // The small image went over first; the big file never got an upload or a transfer.
    assert_eq!(owner_uploads(&a, &tid), 1);
    assert_eq!(
        a.host.remote_dispatch().attachment_receiver().transfers(),
        0
    );
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// Relays B's peer stream to A's router. `drop_first_send_reply`: A's answer to the first
/// `send_input` is dropped and the stream closed, as a link that fails right after the owner
/// applied the message. `reply_delay`: every answer of A waits this long (a slow link).
struct Relay {
    caller: Peer,
    owner: PeerAccept,
    drop_first_send_reply: Option<Arc<AtomicBool>>,
    reply_delay: Duration,
    /// This many streams close right after the owner answered an offer (the sender goes away
    /// before its first chunk).
    cut_after_offer: Arc<AtomicUsize>,
}

impl Relay {
    fn new(owner: PeerAccept) -> Self {
        Self {
            caller: Peer {
                node_id: "peer-b".into(),
                name: "peer-b".into(),
            },
            owner,
            drop_first_send_reply: None,
            reply_delay: Duration::ZERO,
            cut_after_offer: Arc::new(AtomicUsize::new(0)),
        }
    }
}

#[async_trait]
impl PeerDialer for Relay {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (b_side, proxy_b) = tokio::io::duplex(1 << 20);
        let (proxy_a, a_side) = tokio::io::duplex(1 << 20);
        self.owner
            .send((peer_io(Vec::new(), a_side), self.caller.clone()))
            .await
            .map_err(|_| RemoteDialError::Unreachable("owner closed".into()))?;
        let dropped = self.drop_first_send_reply.clone();
        let delay = self.reply_delay;
        let cuts = self.cut_after_offer.clone();
        tokio::spawn(async move {
            let Ok(mut from_b) = tokio_tungstenite::accept_async(proxy_b).await else {
                return;
            };
            let Ok((mut to_a, _)) =
                tokio_tungstenite::client_async("ws://goat2/mesh/rpc", proxy_a).await
            else {
                return;
            };
            let mut drop_reply = false;
            let mut cut = false;
            loop {
                tokio::select! {
                    m = from_b.next() => {
                        let Some(Ok(m)) = m else { break };
                        if let (Message::Text(t), Some(dropped)) = (&m, &dropped)
                            && t.contains("\"op\":\"ui_thread_control\"")
                            && !dropped.swap(true, Ordering::SeqCst)
                        {
                            drop_reply = true;
                        }
                        if let Message::Text(t) = &m
                            && t.contains("\"op\":\"ui_attachment_offer\"")
                            && cuts.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
                        {
                            cut = true;
                        }
                        if to_a.send(m).await.is_err() { break; }
                    }
                    m = to_a.next() => {
                        let Some(Ok(m)) = m else { break };
                        let reply = matches!(&m, Message::Text(t) if t.contains("\"reqId\""));
                        if drop_reply && reply {
                            break;
                        }
                        if reply && !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        if from_b.send(m).await.is_err() { break; }
                        if cut && reply {
                            let _ = from_b.close(None).await;
                            break;
                        }
                    }
                }
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), b_side),
            peer_node_id: "peer-a".into(),
            peer_name: "peer-a".into(),
            expect_device: Some("peer-a".into()),
        })
    }
}

/// The answer to the message is lost after the owner applied it: the person's retry with the same
/// request key finds the owner's uploads and its message, and nothing is stored or sent twice.
#[tokio::test]
async fn a_retry_after_a_lost_answer_sends_nothing_twice() {
    let a = node("peer-a").await;
    let b = node("peer-b").await;
    b.host.set_peer_dialer(Arc::new(Relay {
        drop_first_send_reply: Some(Arc::new(AtomicBool::new(false))),
        ..Relay::new(a.streams.clone())
    }));
    let tid = thread(&a.host).await;
    let pdf = big_file();
    let report = draft(&b.host, "up-pdf", file("Report.pdf", &pdf), &pdf).await;
    let frame = send("ui-lost", &tid, "peer-a", vec![report]);
    let error = b.host.command(frame.clone()).await.unwrap_err();
    assert_eq!(error.reason, "unknown_outcome", "{error:?}");
    assert!(error.retryable);
    assert_eq!(inputs(&a, &tid).len(), 1, "the owner applied it");

    let retried = b.host.command(frame).await.unwrap();
    assert_eq!(
        retried.deduped,
        Some(true),
        "the owner's command cache answered"
    );
    let sent = inputs(&a, &tid);
    assert_eq!(sent.len(), 1);
    assert_eq!(blob_bytes(&a, &tid, &sent[0].1[0]), pdf);
    assert_eq!(owner_uploads(&a, &tid), 1, "one copy of the file");
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// A transfer longer than one round-trip timeout: each answer comes within it, and the message
/// after the files gets a full timeout of its own (not what the dial left of it).
#[tokio::test]
async fn a_transfer_longer_than_one_timeout_still_sends_the_message() {
    let a = node("peer-a").await;
    let b = node("peer-b").await;
    b.host.set_peer_dialer(Arc::new(Relay {
        reply_delay: Duration::from_millis(400),
        ..Relay::new(a.streams.clone())
    }));
    // Offer, four chunks and the message: six answers of 400 ms against a 1.5 s timeout each.
    b.host
        .remote_dispatch()
        .set_rpc_timeout(Duration::from_millis(1500));
    let tid = thread(&a.host).await;
    let pdf = big_file();
    let report = draft(&b.host, "up-pdf", file("Report.pdf", &pdf), &pdf).await;
    b.host
        .command(send("ui-slow", &tid, "peer-a", vec![report]))
        .await
        .unwrap();
    let sent = inputs(&a, &tid);
    assert_eq!(sent.len(), 1);
    assert_eq!(blob_bytes(&a, &tid, &sent[0].1[0]), pdf);
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// The sender goes away after each offer, more times than an owner would keep keys for, each time
/// after the upload URL expired: the same file still goes over on the next send, and no abandoned
/// transfer holds the owner's upload slots.
#[tokio::test]
async fn a_file_interrupted_many_times_still_goes_over() {
    let clock = Arc::new(AtomicU64::new(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64,
    ));
    let a = node_with_clock("peer-a", Some(clock.clone())).await;
    let b = node("peer-b").await;
    let relay = Relay::new(a.streams.clone());
    let cuts = relay.cut_after_offer.clone();
    b.host.set_peer_dialer(Arc::new(relay));
    let tid = thread(&a.host).await;
    let pdf = big_file();
    let report = draft(&b.host, "up-pdf", file("Report.pdf", &pdf), &pdf).await;
    for round in 0..10 {
        cuts.store(1, Ordering::SeqCst);
        let error = b
            .host
            .command(send(
                &format!("ui-cut-{round}"),
                &tid,
                "peer-a",
                vec![report.clone()],
            ))
            .await
            .unwrap_err();
        assert_eq!(error.reason, "peer_unreachable", "round {round}: {error:?}");
        // The owner's upload URL for this try expires.
        clock.fetch_add(11 * 60_000, Ordering::SeqCst);
    }
    b.host
        .command(send("ui-after-cuts", &tid, "peer-a", vec![report]))
        .await
        .unwrap();
    let sent = inputs(&a, &tid);
    assert_eq!(sent.len(), 1);
    assert_eq!(blob_bytes(&a, &tid, &sent[0].1[0]), pdf);
    assert_eq!(
        owner_uploads(&a, &tid),
        11,
        "one upload per expired try, then the sent one"
    );
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// The stream closes right after the last chunk, while the owner is still storing the bytes: the
/// owner finishes the upload and forgets the transfer.
#[tokio::test]
async fn a_stream_closed_after_the_last_chunk_leaves_no_transfer_behind() {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};
    let a = node("peer-a").await;
    let tid = thread(&a.host).await;
    let (client, server) = tokio::io::duplex(1 << 22);
    a.streams
        .send((
            peer_io(Vec::new(), server),
            Peer {
                node_id: "peer-b".into(),
                name: "peer-b".into(),
            },
        ))
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::client_async("ws://goat2/mesh/rpc", peer_io(Vec::new(), client))
            .await
            .unwrap();
    let hello = ws.next().await.unwrap().unwrap();
    assert!(hello.to_text().unwrap().contains("mesh_hello"));
    let bytes: Vec<u8> = (0..1024 * 1024).map(|i| (i % 253) as u8).collect();
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let offer = serde_json::json!({"reqId": "offer", "body": {"op": "ui_attachment_offer", "threadId": tid,
        "sourceId": "att_raw", "attachment": {"type": "file", "name": "raw.bin",
        "mimeType": "application/octet-stream", "sizeBytes": bytes.len()}, "sha256": digest}});
    ws.send(Message::Text(offer.to_string().into()))
        .await
        .unwrap();
    let attachment_id = loop {
        let text = ws.next().await.unwrap().unwrap().into_text().unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        if value["reqId"] == "offer" {
            break value["value"]["attachmentId"].as_str().unwrap().to_owned();
        }
    };
    let chunk = serde_json::json!({"reqId": "chunk", "body": {"op": "ui_attachment_chunk", "threadId": tid,
        "attachmentId": attachment_id, "offset": 0,
        "data": base64::engine::general_purpose::STANDARD.encode(&bytes), "last": true}});
    ws.send(Message::Text(chunk.to_string().into()))
        .await
        .unwrap();
    drop(ws);
    let receiver = a.host.remote_dispatch();
    let deadline = Instant::now() + Duration::from_secs(10);
    while receiver.attachment_receiver().transfers() > 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(receiver.attachment_receiver().transfers(), 0);
    a.host.shutdown().await;
}

/// An owner from before this change controls threads but has no receiver: the send keeps today's
/// reason (update that machine) and nothing is sent to it.
#[tokio::test]
async fn an_older_owner_keeps_the_update_reason_and_gets_nothing() {
    use goat2_contracts::{HostFrame, MeshHello};
    use goat2_host::ws::peer::{MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_THREAD_CONTROL};
    struct OlderOwner(Arc<AtomicUsize>);
    #[async_trait]
    impl PeerDialer for OlderOwner {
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
                        ],
                        host_version: "test".into(),
                    },
                    machine: machine("peer-a"),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if matches!(message, Message::Text(_)) {
                        frames.fetch_add(1, Ordering::SeqCst);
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
    let frames = Arc::new(AtomicUsize::new(0));
    let b = node("peer-b").await;
    b.host.set_peer_dialer(Arc::new(OlderOwner(frames.clone())));
    let shot = draft(&b.host, "up-img", image(PNG), PNG).await;
    let error = b
        .host
        .command(send(
            "ui-old",
            &ThreadId::from("t-remote"),
            "peer-a",
            vec![shot],
        ))
        .await
        .unwrap_err();
    assert_eq!(error.reason, "remote_outdated");
    assert!(
        error.message.contains("attachments") && error.message.contains("peer-a"),
        "{}",
        error.message
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    b.host.shutdown().await;
}

/// A member the owner lets dispatch work but not control its threads (a worker) cannot put files
/// into them: the owner closes the stream at the offer and keeps nothing.
#[tokio::test]
async fn a_peer_without_thread_control_cannot_upload_into_the_owners_thread() {
    let (a, b, _dialer) = pair().await;
    a.access.set_member_role("peer-b", PeerRole::Worker);
    let tid = thread(&a.host).await;
    let shot = draft(&b.host, "up-img", image(PNG), PNG).await;
    let error = b
        .host
        .command(send("ui-worker", &tid, "peer-a", vec![shot]))
        .await
        .unwrap_err();
    assert_eq!(error.reason, "peer_unreachable", "{error:?}");
    // The owner took the stream (a worker may dispatch work) and closed it at the offer.
    assert!(
        error.message.contains("while it received the attachments"),
        "{}",
        error.message
    );
    assert_eq!(owner_uploads(&a, &tid), 0);
    assert!(inputs(&a, &tid).is_empty());
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// ui_thread_control.branch/1: an edited message with a file, sent for a thread on another machine. The owner's log has
/// its own upload with the same bytes, never this host's draft id.
#[tokio::test]
async fn a_remote_rewind_carries_its_attachments_to_the_owner() {
    let (a, b, _dialer) = pair().await;
    let tid = thread(&a.host).await;
    a.host
        .command(
            serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"first","clientRequestId":"first","threadId":tid,"text":"first","mode":"followup"}))
                .unwrap(),
        )
        .await
        .unwrap();
    let start = std::time::Instant::now();
    let run = loop {
        let fold = a.host.store().fold(&tid).unwrap();
        let started = a
            .host
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .find_map(|line| match line.event {
                LogEvent::RunStarted(run) => Some(run.run_id),
                _ => None,
            });
        if let (Some(run), None) = (started, fold.active_run_id) {
            break run;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the first run ends"
        );
        // discipline-allow: test-fixed-sleep one step of a poll bounded to 10 s by the assert above
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let shot = draft(&b.host, "up-img", image(PNG), PNG).await;
    let rewind: ClientFrame = serde_json::from_value(serde_json::json!({
        "type":"rewind_branch","reqId":"rw","clientRequestId":"rw","threadId":tid,"targetRunId":run,
        "newText":"see attached (edited)","attachments":[shot],"machine":machine("peer-a")
    }))
    .unwrap();
    let done = b.host.command(rewind.clone()).await.unwrap();
    assert!(done.branch_switched.unwrap().switched);
    let sent = inputs(&a, &tid);
    assert_eq!(sent.len(), 1);
    assert_ne!(sent[0].1[0].id, shot.id, "the owner names its own upload");
    assert_eq!(blob_bytes(&a, &tid, &sent[0].1[0]), PNG);
    // The same request again: one message, one upload.
    b.host.command(rewind).await.unwrap();
    assert_eq!(inputs(&a, &tid).len(), 1);
    assert_eq!(owner_uploads(&a, &tid), 1);
    a.host.shutdown().await;
    b.host.shutdown().await;
}
