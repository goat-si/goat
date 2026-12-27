//! C5-36 attachment uploads on a real Host with the fake engine (crates/goat2-host/src/assets/
//! uploads.rs): create_attachment_upload_url, PUT/POST /api/attachments/upload/{token}, send_input
//! resolving the host's own record, the 24 h sweep and the upload bound.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::limits::{ATTACHMENT_UPLOAD_URL_TTL_MS, PENDING_ATTACHMENT_MAX_AGE_MS};
use goat2_contracts::{
    AttachmentImageMimeType, AttachmentUploadRequest, AttachmentUploadUrl, BlobRef, ChatAttachment,
    ClientFrame, InputMode, LogEvent, ModelSelection, ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::assets::uploads::{MAX_CONCURRENT_UPLOADS, UploadError};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::Value;

const HOUR_MS: u64 = 60 * 60 * 1000;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-not-really-a-png-but-v1-never-sniffed";

struct T {
    host: Host,
    fake: FakeEngine,
    clock: Arc<AtomicU64>,
    dir: tempfile::TempDir,
    base: String,
    server: tokio::task::JoinHandle<()>,
}

async fn open(dir: tempfile::TempDir, clock: Arc<AtomicU64>, fake: FakeEngine) -> T {
    let path = dir.path().to_path_buf();
    // A reopen waits for the old server's connection tasks, which hold the router state (and
    // with it the store) for a moment after the server task is aborted.
    let start = Instant::now();
    let (store, _) = loop {
        match LaneAStore::open(&path) {
            Err(e) if format!("{e:?}") == "Locked" && start.elapsed() < Duration::from_secs(10) => {
                tokio::time::sleep(Duration::from_millis(20)).await
            }
            other => break other.unwrap(),
        }
    };
    let now = clock.clone();
    let opts = HostOptions {
        upload_clock: Some(Arc::new(move || now.load(Ordering::SeqCst))),
        ..HostOptions::new(path.clone(), 1, "token".into(), "/tmp".into())
    };
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = goat2_host::assets::router(host.assets().unwrap())
        .merge(goat2_host::assets::upload_router(host.attachment_uploads()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    T {
        host,
        fake,
        clock,
        dir,
        base: format!("http://{addr}"),
        server,
    }
}

async fn setup() -> T {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    open(
        tempfile::tempdir().unwrap(),
        Arc::new(AtomicU64::new(now)),
        FakeEngine::new(FakeScript::default()),
    )
    .await
}

/// The same data folder in a new host (a restart), with the same clock.
async fn reopen(t: T) -> T {
    let T {
        host,
        fake,
        clock,
        dir,
        server,
        ..
    } = t;
    // The server holds the asset service, and with it the store.
    server.abort();
    let _ = server.await;
    host.shutdown().await;
    drop(host);
    open(dir, clock, fake).await
}

impl T {
    fn advance(&self, ms: u64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    async fn thread(&self, key: &str) -> ThreadId {
        self.host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                machine: None,
                req_id: key.into(),
                client_request_id: key.into(),
                kind: ThreadKind::User,
                title: Some("uploads".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: None,
                mode: None,
                workspace_strategy: None,
                project_id: None,
                attachments: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap()
    }

    async fn create(
        &self,
        thread: &ThreadId,
        key: &str,
        attachment: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, goat2_contracts::CommandError> {
        self.host
            .command(ClientFrame::CreateAttachmentUploadUrl {
                req_id: key.into(),
                client_request_id: key.into(),
                thread_id: Some(thread.clone()),
                attachment,
            })
            .await
            .map(|v| *v.attachment_upload.expect("an upload url"))
    }

    async fn put(&self, url: &str, body: Vec<u8>) -> reqwest::Response {
        reqwest::Client::new()
            .put(format!("{}{url}", self.base))
            .header("content-type", "application/octet-stream")
            .body(body)
            .send()
            .await
            .unwrap()
    }

    async fn send(
        &self,
        thread: &ThreadId,
        key: &str,
        attachments: Vec<ChatAttachment>,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        self.host
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: key.into(),
                client_request_id: key.into(),
                thread_id: thread.clone(),
                text: "see attached".into(),
                mode: InputMode::Followup,
                attachments: Some(attachments),
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await
    }

    fn blob_path(&self, thread: &ThreadId, blob: &BlobRef) -> std::path::PathBuf {
        self.dir
            .path()
            .join("threads")
            .join(thread.as_str())
            .join(&blob.path)
    }

    fn inputs(&self, thread: &ThreadId) -> Vec<Vec<ChatAttachment>> {
        self.host
            .store()
            .read_after(thread, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                LogEvent::InputAccepted(i) => Some(i.attachments),
                _ => None,
            })
            .collect()
    }
}

fn image(size: usize) -> AttachmentUploadRequest {
    AttachmentUploadRequest::Image {
        name: "shot.png".into(),
        mime_type: AttachmentImageMimeType::Png,
        size_bytes: size as u64,
    }
}

fn file(name: &str, size: usize) -> AttachmentUploadRequest {
    AttachmentUploadRequest::File {
        name: name.into(),
        mime_type: "Application/PDF".into(),
        size_bytes: size as u64,
    }
}

async fn attachment(response: reqwest::Response) -> ChatAttachment {
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
    response.json().await.unwrap()
}

/// create -> PUT (and POST, as v1's web client) -> send_input -> the engine gets the host's blobs,
/// whose bytes are the uploaded ones; the log keeps the resolved attachments; the image is shown
/// through create_asset_url; an upload can be sent again; a body over axum's 2 MB default works.
#[tokio::test]
async fn an_upload_reaches_the_engine_through_send_input() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let big: Vec<u8> = (0..3 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    let up_image = t.create(&thread, "img", image(PNG.len())).await.unwrap();
    let up_file = t
        .create(&thread, "pdf", file("Report.PDF", big.len()))
        .await
        .unwrap();
    assert!(
        up_image
            .relative_url
            .starts_with("/api/attachments/upload/")
    );
    let sent_image = attachment(t.put(&up_image.relative_url, PNG.to_vec()).await).await;
    let posted = reqwest::Client::new()
        .post(format!("{}{}", t.base, up_file.relative_url))
        .header("content-type", "application/pdf")
        .body(big.clone())
        .send()
        .await
        .unwrap();
    let sent_file = attachment(posted).await;
    assert_eq!(sent_image.id, up_image.attachment_id);
    assert_eq!(
        (
            sent_image.name.as_str(),
            sent_image.mime_type.as_str(),
            sent_image.size_bytes
        ),
        ("shot.png", "image/png", PNG.len() as u64)
    );
    // v1 sends the MIME type lower-case (AttachmentClaims.ts:150) and keeps the extension.
    assert_eq!(sent_file.mime_type, "application/pdf");
    let file_blob = sent_file.blob.clone().unwrap();
    assert!(file_blob.path.ends_with(".pdf"), "{}", file_blob.path);
    assert_eq!(
        std::fs::read(t.blob_path(&thread, &file_blob)).unwrap(),
        big
    );

    // The client names the image without its blob (the normal case) and the file with it.
    let mut named_image = sent_image.clone();
    named_image.blob = None;
    t.send(
        &thread,
        "send-1",
        vec![named_image.clone(), sent_file.clone()],
    )
    .await
    .unwrap();
    let start = Instant::now();
    let got = loop {
        if let Some((_, got)) = t
            .fake
            .input_attachments()
            .into_iter()
            .find(|(id, a)| *id == thread && !a.is_empty())
        {
            break got;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the engine got no attachments"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(got, vec![sent_image.clone(), sent_file.clone()]);
    assert_eq!(
        std::fs::read(t.blob_path(&thread, got[0].blob.as_ref().unwrap())).unwrap(),
        PNG
    );
    assert_eq!(
        t.inputs(&thread),
        vec![vec![sent_image.clone(), sent_file.clone()]]
    );

    // The image is shown like any thread file.
    let shown = t
        .host
        .command(ClientFrame::CreateAssetUrl {
            machine: None,
            req_id: "show".into(),
            client_request_id: "show".into(),
            thread_id: thread.clone(),
            attachment_id: sent_image.id.clone(),
        })
        .await
        .unwrap()
        .asset_url
        .unwrap();
    let served = reqwest::get(format!("{}{}", t.base, shown.relative_url))
        .await
        .unwrap();
    assert_eq!(served.headers()["content-type"], "image/png");
    assert_eq!(served.bytes().await.unwrap().as_ref(), PNG);

    // Sent again in a later input (v1 kept the pending upload until its sweep).
    t.send(&thread, "send-2", vec![named_image]).await.unwrap();
    assert_eq!(t.inputs(&thread).len(), 2);
}

/// An uploaded file that is not one of the four image types is shown as an octet stream: an
/// .html file downloads instead of opening as a page (thread pages keep text/html).
#[tokio::test]
async fn an_uploaded_html_file_is_served_as_a_download() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let page = b"<!doctype html><script>alert(1)</script>".to_vec();
    let up = t
        .create(
            &thread,
            "html",
            AttachmentUploadRequest::File {
                name: "page.html".into(),
                mime_type: "text/html".into(),
                size_bytes: page.len() as u64,
            },
        )
        .await
        .unwrap();
    let sent = attachment(t.put(&up.relative_url, page.clone()).await).await;
    assert_eq!(sent.mime_type, "text/html");
    let shown = t
        .host
        .command(ClientFrame::CreateAssetUrl {
            machine: None,
            req_id: "show".into(),
            client_request_id: "show".into(),
            thread_id: thread.clone(),
            attachment_id: sent.id.clone(),
        })
        .await
        .unwrap()
        .asset_url
        .unwrap();
    let served = reqwest::get(format!("{}{}", t.base, shown.relative_url))
        .await
        .unwrap();
    assert_eq!(served.headers()["content-type"], "application/octet-stream");
    assert!(served.headers().get("content-security-policy").is_none());
    assert_eq!(served.bytes().await.unwrap().as_ref(), page.as_slice());
}

/// The same clientRequestId answers the same URL: at once, after the URL expired and after a host
/// restart (the command cache is empty then), never for other arguments. A URL made before a
/// restart still takes its bytes after it; an expired one does not.
#[tokio::test]
async fn the_same_key_replays_the_upload_also_after_expiry_and_a_restart() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let first = t.create(&thread, "k", image(4)).await.unwrap();
    assert_eq!(t.create(&thread, "k", image(4)).await.unwrap(), first);
    assert_eq!(
        t.create(&thread, "k", image(5)).await.unwrap_err().reason,
        "idempotency_conflict"
    );
    let live = t.create(&thread, "live", image(3)).await.unwrap();
    assert_ne!(live.attachment_id, first.attachment_id);
    let t = reopen(t).await;
    assert_eq!(t.create(&thread, "k", image(4)).await.unwrap(), first);
    assert_eq!(
        t.create(&thread, "k", image(5)).await.unwrap_err().reason,
        "idempotency_conflict"
    );
    attachment(t.put(&live.relative_url, b"abc".to_vec()).await).await;
    t.advance(ATTACHMENT_UPLOAD_URL_TTL_MS);
    assert_eq!(t.create(&thread, "k", image(4)).await.unwrap(), first);
    assert_eq!(
        t.put(&first.relative_url, b"abcd".to_vec()).await.status(),
        404
    );
    let t = reopen(t).await;
    let again = t.create(&thread, "k", image(4)).await.unwrap();
    assert_eq!(again, first);
    assert!(again.expires_at <= t.clock.load(Ordering::SeqCst));
    // A new key is a new attachment with a fresh URL.
    let fresh = t.create(&thread, "k2", image(4)).await.unwrap();
    assert_ne!(fresh.attachment_id, first.attachment_id);
    attachment(t.put(&fresh.relative_url, b"abcd".to_vec()).await).await;
}

/// v1's statuses: a short body 400, a declared or streamed body past sizeBytes 413, an unknown,
/// forged or expired token 404, other bytes under a used token 409, the same bytes again 200 with
/// the same attachment; and a preflight for PUT/POST.
#[tokio::test]
async fn the_upload_route_answers_v1s_statuses() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let up = t.create(&thread, "s", file("notes.txt", 5)).await.unwrap();
    let url = up.relative_url.clone();
    assert_eq!(t.put(&url, b"1234".to_vec()).await.status(), 400);
    assert_eq!(t.put(&url, b"123456".to_vec()).await.status(), 413);
    let forged = format!(
        "{}{}",
        &url[..url.len() - 1],
        if url.ends_with('0') { '1' } else { '0' }
    );
    assert_eq!(t.put(&forged, b"12345".to_vec()).await.status(), 404);
    for bad in [
        "/api/attachments/upload/zz",
        "/api/attachments/upload/a.b.c",
    ] {
        assert_eq!(t.put(bad, b"12345".to_vec()).await.status(), 404);
    }
    let first = attachment(t.put(&url, b"12345".to_vec()).await).await;
    assert_eq!(first.name, "notes.txt");
    assert_eq!(
        attachment(t.put(&url, b"12345".to_vec()).await).await,
        first
    );
    assert_eq!(t.put(&url, b"54321".to_vec()).await.status(), 409);
    // Nothing failed above left a part file behind.
    let uploads = t
        .dir
        .path()
        .join("threads")
        .join(thread.as_str())
        .join("uploads");
    let parts: Vec<_> = std::fs::read_dir(&uploads)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
        .collect();
    assert!(parts.is_empty(), "{parts:?}");
    t.advance(ATTACHMENT_UPLOAD_URL_TTL_MS);
    assert_eq!(t.put(&url, b"12345".to_vec()).await.status(), 404);

    let preflight = reqwest::Client::new()
        .request(reqwest::Method::OPTIONS, format!("{}{url}", t.base))
        .header("origin", "goat2://app")
        .header("access-control-request-method", "POST")
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), 204);
    assert_eq!(preflight.headers()["access-control-allow-origin"], "*");
    let methods = preflight.headers()["access-control-allow-methods"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        methods.contains("PUT") && methods.contains("POST"),
        "{methods}"
    );
}

fn channel_body() -> (
    tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    axum::body::Body,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|b| (Ok::<_, std::io::Error>(axum::body::Bytes::from(b)), rx))
    });
    (tx, axum::body::Body::from_stream(stream))
}

fn token(url: &AttachmentUploadUrl) -> String {
    url.relative_url
        .strip_prefix("/api/attachments/upload/")
        .unwrap()
        .to_owned()
}

/// A body that runs past sizeBytes without a declared length is answered 413 as soon as it
/// passes, while the client is still sending (it never ends here).
#[tokio::test]
async fn an_oversized_stream_stops_being_read() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let up = t.create(&thread, "s", file("a.txt", 4)).await.unwrap();
    let (tx, body) = channel_body();
    tx.send(b"12".to_vec()).unwrap();
    tx.send(b"345".to_vec()).unwrap();
    let put = t.host.attachment_uploads().put(token(&up), None, body);
    let answer = tokio::time::timeout(Duration::from_secs(5), put).await;
    assert_eq!(
        answer.expect("answered while the body is still open"),
        Err(UploadError::TooLarge)
    );
    assert_eq!(t.host.attachment_uploads().uploads_in_progress(), 0);
    drop(tx);
}

/// send_input takes only finished uploads of that thread, as the host recorded them: an unknown
/// id, one not uploaded yet and another thread's are attachment_not_uploaded; another blob or
/// name, a repeated id are invalid_request with fixed text. Nothing is written for a refusal.
#[tokio::test]
async fn send_input_uses_only_the_hosts_own_uploads() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let other = t.thread("other").await;
    let up = t.create(&thread, "u", image(PNG.len())).await.unwrap();
    let pending = t.create(&thread, "p", image(3)).await.unwrap();
    let done = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
    let refusal = |r: Result<_, goat2_contracts::CommandError>| {
        let e = r.unwrap_err();
        (e.code, e.reason, e.message)
    };
    let mut unknown = done.clone();
    unknown.id = "att_unknown".into();
    let mut not_yet = done.clone();
    not_yet.id = pending.attachment_id.clone();
    not_yet.size_bytes = 3;
    not_yet.blob = None;
    for (key, on, sent) in [
        ("unknown", &thread, unknown),
        ("pending", &thread, not_yet),
        ("elsewhere", &other, done.clone()),
    ] {
        let (code, reason, message) = refusal(t.send(on, key, vec![sent]).await);
        assert_eq!(
            (code, reason.as_str()),
            (
                goat2_contracts::AgentSurfaceErrorCode::NotFound,
                "attachment_not_uploaded"
            ),
            "{key}"
        );
        assert!(!message.contains("att_"), "{message}");
    }
    let mut foreign = done.clone();
    foreign.blob = Some(BlobRef {
        path: "blobs/secret.txt".into(),
        size_bytes: PNG.len() as u64,
    });
    let mut renamed = done.clone();
    renamed.name = "other.png".into();
    for (key, sent) in [
        ("foreign", vec![foreign]),
        ("renamed", vec![renamed]),
        ("twice", vec![done.clone(), done.clone()]),
    ] {
        let (_, reason, message) = refusal(t.send(&thread, key, sent).await);
        assert_eq!(reason, "invalid_request", "{key}");
        assert!(
            !message.contains("secret") && !message.contains("other.png"),
            "{message}"
        );
    }
    assert!(t.inputs(&thread).is_empty());
    assert!(t.inputs(&other).is_empty());
}

/// Uploads no input named are removed once 24 h passed (record, blob, asset entry), at startup and
/// on demand; a sent one stays and can be sent again; an old part file goes too. Nothing before.
#[tokio::test]
async fn the_sweep_removes_unsent_uploads_after_a_day_and_keeps_sent_ones() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let sent = t.create(&thread, "sent", image(PNG.len())).await.unwrap();
    let unsent = t.create(&thread, "unsent", image(PNG.len())).await.unwrap();
    let never = t.create(&thread, "never", image(2)).await.unwrap();
    let sent = attachment(t.put(&sent.relative_url, PNG.to_vec()).await).await;
    let unsent = attachment(t.put(&unsent.relative_url, PNG.to_vec()).await).await;
    t.send(&thread, "send", vec![sent.clone()]).await.unwrap();
    let uploads_dir = t
        .dir
        .path()
        .join("threads")
        .join(thread.as_str())
        .join("uploads");
    let part = uploads_dir.join("att_left.0000000000000000.part");
    std::fs::write(&part, b"partial").unwrap();

    t.advance(PENDING_ATTACHMENT_MAX_AGE_MS - HOUR_MS);
    let swept = t.host.sweep_attachment_uploads().await;
    assert_eq!(swept.uploads, 0);
    assert!(!part.exists(), "a part file older than an hour goes");
    assert!(t.blob_path(&thread, unsent.blob.as_ref().unwrap()).exists());

    t.advance(HOUR_MS);
    // At startup.
    let t = reopen(t).await;
    let start = Instant::now();
    while t.blob_path(&thread, unsent.blob.as_ref().unwrap()).exists() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the startup sweep removed nothing"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let refused = t
        .send(&thread, "late", vec![unsent.clone()])
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "attachment_not_uploaded");
    let shown = t
        .host
        .command(ClientFrame::CreateAssetUrl {
            machine: None,
            req_id: "show".into(),
            client_request_id: "show".into(),
            thread_id: thread.clone(),
            attachment_id: unsent.id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(shown.reason, "attachment_not_found");
    assert_eq!(
        t.put(&never.relative_url, b"ab".to_vec()).await.status(),
        404
    );
    // The sent one stays, with its blob, and is sent again.
    assert_eq!(
        std::fs::read(t.blob_path(&thread, sent.blob.as_ref().unwrap())).unwrap(),
        PNG
    );
    t.send(&thread, "again", vec![sent.clone()]).await.unwrap();
    assert_eq!(t.host.sweep_attachment_uploads().await.uploads, 0);
    let record = std::fs::read_to_string(uploads_dir.join("uploads.json")).unwrap();
    let record: Value = serde_json::from_str(&record).unwrap();
    // The sent upload keeps its blob; the two swept ones keep only their key and answer.
    let uploads = record["uploads"].as_object().unwrap();
    assert_eq!(uploads.len(), 3, "{record}");
    let kept: Vec<_> = uploads
        .values()
        .filter(|u| u.get("blob").is_some())
        .collect();
    assert_eq!(kept.len(), 1, "{record}");
    assert_eq!(kept[0]["clientRequestId"], "sent");
    assert_eq!(
        uploads
            .values()
            .filter(|u| u.get("sweptAt").is_some())
            .count(),
        2,
        "{record}"
    );
}

/// At most MAX_CONCURRENT_UPLOADS stream at once (more get 503, Retry-After); a stalled upload
/// holds no host or record lock: another thread sends, and the same thread makes URLs, meanwhile.
#[tokio::test]
async fn uploads_are_bounded_and_a_stalled_one_blocks_nothing() {
    let t = setup().await;
    let a = t.thread("a").await;
    let b = t.thread("b").await;
    let ready = t.create(&b, "b-up", image(PNG.len())).await.unwrap();
    let ready = attachment(t.put(&ready.relative_url, PNG.to_vec()).await).await;
    let uploads = t.host.attachment_uploads();
    let mut stalled = Vec::new();
    for i in 0..MAX_CONCURRENT_UPLOADS {
        let up = t
            .create(&a, &format!("stall-{i}"), file("s.txt", 4))
            .await
            .unwrap();
        let (tx, body) = channel_body();
        tx.send(b"12".to_vec()).unwrap();
        let task = tokio::spawn(uploads.clone().put(token(&up), None, body));
        stalled.push((tx, task));
    }
    let start = Instant::now();
    while uploads.uploads_in_progress() < MAX_CONCURRENT_UPLOADS {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "uploads did not start"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let extra = t.create(&a, "extra", file("e.txt", 2)).await.unwrap();
    let busy = t.put(&extra.relative_url, b"ab".to_vec()).await;
    assert_eq!(busy.status(), 503);
    assert_eq!(busy.headers()["retry-after"], "1");

    let quick = tokio::time::timeout(Duration::from_secs(5), async {
        t.send(&b, "b-send", vec![ready.clone()]).await.unwrap();
        t.create(&a, "during", image(1)).await.unwrap();
    })
    .await;
    assert!(quick.is_ok(), "a stalled upload delayed a send or a create");

    let (tx, task) = stalled.pop().unwrap();
    tx.send(b"34".to_vec()).unwrap();
    drop(tx);
    let done = task.await.unwrap().unwrap();
    assert_eq!(done.size_bytes, 4);
    attachment(t.put(&extra.relative_url, b"ab".to_vec()).await).await;
    for (tx, task) in stalled {
        drop(tx);
        assert_eq!(task.await.unwrap(), Err(UploadError::WrongSize));
    }
    assert_eq!(uploads.uploads_in_progress(), 0);
}

/// Review r1 P1s and P2s on a452dc8c367: a swept upload keeps its key (replay, conflict, PUT 404);
/// send refuses an upload whose bytes are gone; a symlinked blobs folder is refused; a blob a
/// crash left unrecorded is found by its fixed name; a part still being written is never swept.
#[tokio::test]
async fn swept_keys_replay_and_bytes_are_checked_and_contained() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let thread_dir = t.dir.path().join("threads").join(thread.as_str());

    // Bytes gone under a finished upload: never sent.
    let gone = t.create(&thread, "gone", image(PNG.len())).await.unwrap();
    let gone = attachment(t.put(&gone.relative_url, PNG.to_vec()).await).await;
    std::fs::remove_file(t.blob_path(&thread, gone.blob.as_ref().unwrap())).unwrap();
    assert_eq!(
        t.send(&thread, "send-gone", vec![gone])
            .await
            .unwrap_err()
            .reason,
        "attachment_not_uploaded"
    );
    assert!(t.inputs(&thread).is_empty());

    // A crash after publishing, before the record named the blob: the fixed name finds it.
    let orphan = t.create(&thread, "orphan", image(3)).await.unwrap();
    let orphan_file = thread_dir
        .join("blobs")
        .join(format!("{}.png", orphan.attachment_id));
    std::fs::write(&orphan_file, b"abc").unwrap();

    // A part still being written (an upload paused for hours) survives the sweep.
    let slow = t.create(&thread, "slow", file("s.txt", 4)).await.unwrap();
    let (tx, body) = channel_body();
    tx.send(b"12".to_vec()).unwrap();
    let uploads = t.host.attachment_uploads();
    let task = tokio::spawn(uploads.clone().put(token(&slow), None, body));
    let start = Instant::now();
    while uploads.uploads_in_progress() == 0 {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the upload did not start"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    t.advance(2 * HOUR_MS);
    t.host.sweep_attachment_uploads().await;
    tx.send(b"34".to_vec()).unwrap();
    drop(tx);
    assert_eq!(task.await.unwrap().unwrap().size_bytes, 4);
    // The store stays open while anything holds the upload service.
    drop(uploads);

    let unsent = t.create(&thread, "unsent", image(PNG.len())).await.unwrap();
    attachment(t.put(&unsent.relative_url, PNG.to_vec()).await).await;
    t.advance(PENDING_ATTACHMENT_MAX_AGE_MS);
    assert!(t.host.sweep_attachment_uploads().await.uploads >= 3);
    assert!(
        !orphan_file.exists(),
        "the unrecorded blob is swept by its name"
    );
    // The swept key replays its (expired) answer, other arguments conflict, the URL is gone;
    // also after a restart.
    let t = reopen(t).await;
    assert_eq!(
        t.create(&thread, "unsent", image(PNG.len())).await.unwrap(),
        unsent
    );
    assert_eq!(
        t.create(&thread, "unsent", image(1))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    assert_eq!(
        t.put(&unsent.relative_url, PNG.to_vec()).await.status(),
        404
    );

    // A blobs folder that is a symlink: nothing is published through it.
    #[cfg(unix)]
    {
        let other = t.thread("other").await;
        let other_dir = t.dir.path().join("threads").join(other.as_str());
        let outside = tempfile::tempdir().unwrap();
        let _ = std::fs::remove_dir(other_dir.join("blobs"));
        std::os::unix::fs::symlink(outside.path(), other_dir.join("blobs")).unwrap();
        let up = t.create(&other, "link", image(3)).await.unwrap();
        assert_eq!(t.put(&up.relative_url, b"abc".to_vec()).await.status(), 500);
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}

/// Review r2 on 063401871b: where hard links fail, concurrent uploads of other bytes under one
/// token publish exactly one of them (one 200, the rest 409) and nothing replaces or removes it;
/// a tombstone whose blob removal was cut short is cleaned up by the next sweep.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn copy_publishing_never_replaces_a_blob_and_sweeps_retry_cleanup() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let uploads = t.host.attachment_uploads();
    uploads.publish_by_copy_for_tests();
    // Two publishes reaching "nothing there yet, move in" meet there, unless kept apart.
    uploads.rendezvous_copy_publishes_for_tests();
    let size = 256 * 1024;
    for round in 0..3 {
        let up = t
            .create(&thread, &format!("race-{round}"), file("r.bin", size))
            .await
            .unwrap();
        let puts = (0..2u8).map(|i| {
            let url = format!("{}{}", t.base, up.relative_url);
            let body = vec![i; size];
            tokio::spawn(async move {
                let r = reqwest::Client::new()
                    .post(url)
                    .body(body)
                    .send()
                    .await
                    .unwrap();
                let status = r.status().as_u16();
                (
                    i,
                    status,
                    if status == 200 {
                        Some(r.json::<ChatAttachment>().await.unwrap())
                    } else {
                        None
                    },
                )
            })
        });
        let mut results = Vec::new();
        for p in puts.collect::<Vec<_>>() {
            results.push(p.await.unwrap());
        }
        let won: Vec<_> = results.iter().filter(|r| r.1 == 200).collect();
        assert_eq!(
            won.len(),
            1,
            "round {round}: {:?}",
            results.iter().map(|r| r.1).collect::<Vec<_>>()
        );
        assert!(
            results.iter().all(|r| r.1 == 200 || r.1 == 409),
            "round {round}"
        );
        let (winner, _, attachment) = won[0];
        let attachment = attachment.clone().unwrap();
        let bytes = std::fs::read(t.blob_path(&thread, attachment.blob.as_ref().unwrap())).unwrap();
        assert!(
            bytes.len() == size && bytes.iter().all(|b| b == winner),
            "round {round}: the published blob changed"
        );
        t.send(&thread, &format!("send-race-{round}"), vec![attachment])
            .await
            .unwrap();
    }
    let leftovers: Vec<_> = std::fs::read_dir(
        t.dir
            .path()
            .join("threads")
            .join(thread.as_str())
            .join("blobs"),
    )
    .unwrap()
    .flatten()
    .filter(|e| e.file_name().to_string_lossy().starts_with('.'))
    .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    let lost = t.create(&thread, "lost", image(3)).await.unwrap();
    let lost = attachment(t.put(&lost.relative_url, b"abc".to_vec()).await).await;
    t.advance(PENDING_ATTACHMENT_MAX_AGE_MS);
    assert_eq!(t.host.sweep_attachment_uploads().await.uploads, 1);
    let path = t.blob_path(&thread, lost.blob.as_ref().unwrap());
    assert!(!path.exists());
    // As if the removal had failed after the tombstone was written.
    std::fs::write(&path, b"abc").unwrap();
    t.host.sweep_attachment_uploads().await;
    assert!(
        !path.exists(),
        "a later sweep finishes a tombstone's cleanup"
    );
}

impl T {
    async fn draft(
        &self,
        key: &str,
        attachment: AttachmentUploadRequest,
    ) -> Result<AttachmentUploadUrl, goat2_contracts::CommandError> {
        self.host
            .command(ClientFrame::CreateAttachmentUploadUrl {
                req_id: key.into(),
                client_request_id: key.into(),
                thread_id: None,
                attachment,
            })
            .await
            .map(|v| *v.attachment_upload.expect("an upload url"))
    }

    async fn start_with(
        &self,
        key: &str,
        text: Option<&str>,
        attachments: Vec<ChatAttachment>,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        self.host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                machine: None,
                req_id: key.into(),
                client_request_id: key.into(),
                kind: ThreadKind::User,
                title: Some("draft".into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: text.map(str::to_owned),
                mode: None,
                workspace_strategy: None,
                project_id: None,
                attachments: Some(attachments),
            })
            .await
    }

    fn drafts_dir(&self) -> std::path::PathBuf {
        self.dir.path().join("attachment-uploads")
    }

    async fn engine_got(&self, thread: &ThreadId) -> Vec<ChatAttachment> {
        let start = Instant::now();
        loop {
            if let Some((_, got)) = self
                .fake
                .input_attachments()
                .into_iter()
                .find(|(id, a)| id == thread && !a.is_empty())
            {
                return got;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "the engine got no attachments"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// C5-36 slice 2: a draft upload (no thread yet) is bound by the start_thread that names it, its
/// bytes moved into the new thread (engine, log, asset URL); any other thread naming it is
/// refused with invalid_request; the draft's URL is spent; a start with attachments only sends.
#[tokio::test]
async fn a_draft_upload_starts_a_thread_and_belongs_to_it() {
    let t = setup().await;
    let up = t.draft("d1", image(PNG.len())).await.unwrap();
    assert!(
        up.relative_url
            .starts_with("/api/attachments/upload/.draft."),
        "{}",
        up.relative_url
    );
    // The same key replays, other arguments conflict.
    assert_eq!(t.draft("d1", image(PNG.len())).await.unwrap(), up);
    assert_eq!(
        t.draft("d1", image(1)).await.unwrap_err().reason,
        "idempotency_conflict"
    );
    let sent = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
    assert!(
        t.drafts_dir()
            .join(&sent.blob.as_ref().unwrap().path)
            .exists()
    );
    let mut named = sent.clone();
    named.blob = None;

    let thread = t
        .start_with("start-1", Some("look"), vec![named.clone()])
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(t.engine_got(&thread).await, vec![sent.clone()]);
    assert_eq!(
        std::fs::read(t.blob_path(&thread, sent.blob.as_ref().unwrap())).unwrap(),
        PNG
    );
    assert_eq!(t.inputs(&thread), vec![vec![sent.clone()]]);
    // The draft area's copy is gone, and the draft's URL with it.
    assert!(
        !t.drafts_dir()
            .join(&sent.blob.as_ref().unwrap().path)
            .exists()
    );
    assert_eq!(t.put(&up.relative_url, PNG.to_vec()).await.status(), 404);
    let shown = t
        .host
        .command(ClientFrame::CreateAssetUrl {
            machine: None,
            req_id: "show".into(),
            client_request_id: "show".into(),
            thread_id: thread.clone(),
            attachment_id: sent.id.clone(),
        })
        .await
        .unwrap()
        .asset_url
        .unwrap();
    let served = reqwest::get(format!("{}{}", t.base, shown.relative_url))
        .await
        .unwrap();
    assert_eq!(served.bytes().await.unwrap().as_ref(), PNG);
    // Its own thread sends it again; no other thread can, by start or send.
    t.send(&thread, "again", vec![named.clone()]).await.unwrap();
    let other = t.thread("other").await;
    let threads = t.host.store().cards().len();
    for refused in [
        t.send(&other, "steal", vec![named.clone()])
            .await
            .unwrap_err(),
        t.start_with("steal-start", Some("mine"), vec![named.clone()])
            .await
            .unwrap_err(),
    ] {
        assert_eq!(refused.reason, "invalid_request");
        assert!(!refused.message.contains(&sent.id), "{}", refused.message);
    }
    // A refused start made no thread: drafts are checked before it exists.
    assert_eq!(t.host.store().cards().len(), threads);
    assert!(t.inputs(&other).is_empty());

    // Attachments alone make a first message too; a draft also binds through send_input.
    let lone = t.draft("d2", file("notes.txt", 5)).await.unwrap();
    let lone = attachment(t.put(&lone.relative_url, b"hello".to_vec()).await).await;
    let quiet = t
        .start_with("start-2", None, vec![lone.clone()])
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(t.engine_got(&quiet).await, vec![lone.clone()]);
    let later = t.draft("d3", file("later.txt", 3)).await.unwrap();
    let later = attachment(t.put(&later.relative_url, b"abc".to_vec()).await).await;
    t.send(&other, "bind-by-send", vec![later.clone()])
        .await
        .unwrap();
    assert_eq!(t.inputs(&other), vec![vec![later]]);
}

/// A draft survives a restart between its upload and the start that names it; a restarted host
/// replays that start for the same key with the same attachments (also named without their blob)
/// and refuses it with other attachments.
#[tokio::test]
async fn a_draft_survives_a_restart_and_the_start_replays_after_one() {
    let t = setup().await;
    let up = t.draft("d1", image(PNG.len())).await.unwrap();
    let sent = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
    let t = reopen(t).await;
    let mut named = sent.clone();
    named.blob = None;
    let first = t
        .start_with("start", Some("hi"), vec![named.clone()])
        .await
        .unwrap();
    let thread = first.thread_id.clone().unwrap();
    assert_eq!(t.engine_got(&thread).await, vec![sent.clone()]);
    let t = reopen(t).await;
    let again = t
        .start_with("start", Some("hi"), vec![named.clone()])
        .await
        .unwrap();
    assert_eq!(again.thread_id, first.thread_id);
    assert_eq!(again.deduped, Some(true));
    let other = t.draft("d2", image(3)).await.unwrap();
    let other = attachment(t.put(&other.relative_url, b"abc".to_vec()).await).await;
    assert_eq!(
        t.start_with("start", Some("hi"), vec![other])
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
}

/// An unbound draft is swept like a thread's upload after 24 h: its bytes go, its URL 404s, a
/// start naming it is attachment_not_uploaded, its key still replays.
#[tokio::test]
async fn an_unbound_draft_is_swept_after_a_day() {
    let t = setup().await;
    let up = t.draft("d1", image(PNG.len())).await.unwrap();
    let sent = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
    let file_path = t.drafts_dir().join(&sent.blob.as_ref().unwrap().path);
    t.advance(PENDING_ATTACHMENT_MAX_AGE_MS - HOUR_MS);
    t.host.sweep_attachment_uploads().await;
    assert!(file_path.exists());
    t.advance(HOUR_MS);
    assert_eq!(t.host.sweep_attachment_uploads().await.uploads, 1);
    assert!(!file_path.exists());
    assert_eq!(t.put(&up.relative_url, PNG.to_vec()).await.status(), 404);
    assert_eq!(
        t.start_with("late", Some("x"), vec![sent])
            .await
            .unwrap_err()
            .reason,
        "attachment_not_uploaded"
    );
    assert_eq!(t.draft("d1", image(PNG.len())).await.unwrap(), up);
}

/// A refused input gives its drafts back (review r1 P1 on f4a969b03e): a send or a start refused
/// before its line was written leaves the draft unbound, so another thread can send it.
#[tokio::test]
async fn a_refused_input_leaves_its_draft_free() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let up = t.draft("d1", image(PNG.len())).await.unwrap();
    let sent = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
    let too_long = "x".repeat(70 * 1024);
    let refused = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "long".into(),
            client_request_id: "long".into(),
            thread_id: thread.clone(),
            text: too_long.clone(),
            mode: InputMode::Followup,
            attachments: Some(vec![sent.clone()]),
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap_err();
    assert_ne!(refused.reason, "invalid_request", "{refused:?}");
    assert!(t.inputs(&thread).is_empty());
    // Settled off the command lock: the binding is undone and the draft free again.
    t.until_free(&sent.id).await;
    assert!(!t.blob_path(&thread, sent.blob.as_ref().unwrap()).exists());
    assert!(
        t.drafts_dir()
            .join(&sent.blob.as_ref().unwrap().path)
            .exists()
    );
    let started = t
        .start_with("long-start", Some(&too_long), vec![sent.clone()])
        .await;
    assert!(started.is_err(), "{started:?}");
    t.until_free(&sent.id).await;
    // Still free: another thread takes it, and its copy goes once that input is accepted.
    let other = t
        .start_with("ok-start", Some("here"), vec![sent.clone()])
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(t.engine_got(&other).await, vec![sent.clone()]);
    assert!(
        !t.drafts_dir()
            .join(&sent.blob.as_ref().unwrap().path)
            .exists()
    );
    assert_eq!(
        t.draft_state(&sent.id),
        ("bound", Some(other.as_str().to_string()))
    );
    assert_eq!(
        t.send(&thread, "late", vec![sent])
            .await
            .unwrap_err()
            .reason,
        "invalid_request"
    );
}

impl T {
    fn draft_record(&self) -> Value {
        let path = self.drafts_dir().join("uploads").join("uploads.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// ("free" | "tentative" | "bound", the thread it is bound to for good).
    fn draft_state(&self, id: &str) -> (&'static str, Option<String>) {
        let record = self.draft_record();
        let upload = &record["uploads"][id];
        let bound = upload["boundTo"].as_str().map(str::to_owned);
        if upload.get("binding").is_some() {
            ("tentative", bound)
        } else if bound.is_some() {
            ("bound", bound)
        } else {
            ("free", None)
        }
    }

    async fn until_settled(&self, id: &str) {
        let start = Instant::now();
        while self.draft_state(id).0 == "tentative" {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the binding was never settled"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn until_free(&self, id: &str) {
        self.until_settled(id).await;
        assert_eq!(self.draft_state(id).0, "free");
    }
}

/// Review r2 on 3c5853abc6: a binding stopped at any step, as a crash would stop it, settles
/// after a restart from the thread's log: its input accepted -> bound to exactly that thread
/// (one input line); not accepted -> free, the thread keeps nothing of it, and another thread
/// takes it. Until then no other thread can take it, and its copy is never swept.
#[tokio::test]
async fn a_binding_stopped_at_any_step_settles_after_a_restart() {
    use goat2_host::assets::uploads::BindStep;
    for (step, accepted) in [
        (BindStep::AfterMark, false),
        (BindStep::AfterLink, false),
        (BindStep::AfterIndex, false),
        (BindStep::AfterRecord, false),
        (BindStep::BeforeFinalize, true),
    ] {
        let t = setup().await;
        let thread = t.thread("start").await;
        let other = t.thread("other").await;
        let up = t.draft("d1", image(PNG.len())).await.unwrap();
        let sent = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
        let copy = t.drafts_dir().join(&sent.blob.as_ref().unwrap().path);
        t.host
            .attachment_uploads()
            .fail_binding_for_tests(Some((step, true)));
        let first = t.send(&thread, "first", vec![sent.clone()]).await;
        assert_eq!(first.is_ok(), accepted, "{step:?}: {first:?}");
        assert_eq!(t.draft_state(&sent.id).0, "tentative", "{step:?}");
        assert_eq!(
            t.send(&other, "early", vec![sent.clone()])
                .await
                .unwrap_err()
                .reason,
            "invalid_request",
            "{step:?}"
        );
        t.advance(2 * PENDING_ATTACHMENT_MAX_AGE_MS);
        t.host.sweep_attachment_uploads().await;
        assert!(
            copy.exists(),
            "{step:?}: a tentative draft's copy was swept"
        );
        // Back to the day of the upload, so a freed draft is not yet a day old.
        t.clock
            .fetch_sub(2 * PENDING_ATTACHMENT_MAX_AGE_MS, Ordering::SeqCst);
        let t = reopen(t).await;
        t.until_settled(&sent.id).await;
        if accepted {
            assert_eq!(
                t.draft_state(&sent.id),
                ("bound", Some(thread.as_str().to_string())),
                "{step:?}"
            );
            assert_eq!(t.inputs(&thread).len(), 1, "{step:?}");
            assert_eq!(
                t.send(&other, "late", vec![sent.clone()])
                    .await
                    .unwrap_err()
                    .reason,
                "invalid_request",
                "{step:?}"
            );
            t.send(&thread, "again", vec![sent.clone()]).await.unwrap();
            assert_eq!(t.inputs(&thread).len(), 2, "{step:?}");
        } else {
            assert_eq!(t.draft_state(&sent.id).0, "free", "{step:?}");
            assert!(t.inputs(&thread).is_empty(), "{step:?}");
            assert!(
                !t.blob_path(&thread, sent.blob.as_ref().unwrap()).exists(),
                "{step:?}"
            );
            t.send(&other, "take", vec![sent.clone()]).await.unwrap();
            assert_eq!(t.engine_got(&other).await, vec![sent.clone()], "{step:?}");
            assert_eq!(
                t.send(&thread, "late", vec![sent.clone()])
                    .await
                    .unwrap_err()
                    .reason,
                "invalid_request",
                "{step:?}"
            );
        }
    }
}

/// A same-key retry after a stopped binding settles with its own input, in the same process and
/// after a restart: one input line, bound to that thread; and a storage error part way through
/// a binding is undone at once (the draft free for another thread).
#[tokio::test]
async fn a_retry_after_a_stopped_binding_settles_with_its_own_input() {
    use goat2_host::assets::uploads::BindStep;
    for restart in [false, true] {
        let t = setup().await;
        let thread = t.thread("start").await;
        let up = t.draft("d1", image(PNG.len())).await.unwrap();
        let sent = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
        t.host
            .attachment_uploads()
            .fail_binding_for_tests(Some((BindStep::AfterRecord, true)));
        assert!(t.send(&thread, "first", vec![sent.clone()]).await.is_err());
        let t = if restart { reopen(t).await } else { t };
        t.host.attachment_uploads().fail_binding_for_tests(None);
        t.send(&thread, "first", vec![sent.clone()]).await.unwrap();
        t.until_settled(&sent.id).await;
        assert_eq!(
            t.draft_state(&sent.id),
            ("bound", Some(thread.as_str().to_string())),
            "restart {restart}"
        );
        assert_eq!(t.inputs(&thread).len(), 1, "restart {restart}");
    }
    let t = setup().await;
    let thread = t.thread("start").await;
    let other = t.thread("other").await;
    let up = t.draft("d1", image(PNG.len())).await.unwrap();
    let sent = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
    t.host
        .attachment_uploads()
        .fail_binding_for_tests(Some((BindStep::AfterIndex, false)));
    assert!(t.send(&thread, "first", vec![sent.clone()]).await.is_err());
    t.host.attachment_uploads().fail_binding_for_tests(None);
    assert_eq!(t.draft_state(&sent.id).0, "free");
    assert!(!t.blob_path(&thread, sent.blob.as_ref().unwrap()).exists());
    t.send(&other, "take", vec![sent.clone()]).await.unwrap();
    assert_eq!(t.engine_got(&other).await, vec![sent]);
}

/// Lane E check of 3c5853abc6..c9a4fefa1c: a refused input's settle that runs late, after a
/// same-key retry took the binding over but before that retry's own settle, never undoes it (each
/// binding attempt has its own id; a settle acts only on its own attempt).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_refusal_settle_never_undoes_the_retry_that_took_over() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let other = t.thread("other").await;
    let up = t.draft("d1", image(PNG.len())).await.unwrap();
    let sent = attachment(t.put(&up.relative_url, PNG.to_vec()).await).await;
    let uploads = t.host.attachment_uploads();
    let refused_settle = uploads.hold_settles_for_tests(false);
    uploads.refuse_next_bound_input_for_tests();
    assert!(t.send(&thread, "k", vec![sent.clone()]).await.is_err());
    // The refusal's settle has read "not written" and waits.
    until(|| refused_settle.waiting() == 1).await;
    // The same key again runs again (a passing refusal), takes the binding over, is accepted,
    // and its own settle waits too.
    let accepted_settle = uploads.hold_settles_for_tests(true);
    let host = t.host.clone();
    let (retry_thread, retry_sent) = (thread.clone(), sent.clone());
    let retry = tokio::spawn(async move {
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "k".into(),
            client_request_id: "k".into(),
            thread_id: retry_thread,
            text: "see attached".into(),
            mode: InputMode::Followup,
            attachments: Some(vec![retry_sent]),
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
    });
    // A failing assertion below must not leave a settle parked (the runtime could not stop).
    let _release = ReleaseOnDrop(vec![refused_settle.clone(), accepted_settle.clone()]);
    until(|| accepted_settle.waiting() == 1).await;
    assert_eq!(t.draft_state(&sent.id).0, "tentative");
    // The late refusal settle runs now, between the retry's binding and its settle.
    refused_settle.release();
    until(|| refused_settle.done() == 1).await;
    assert_eq!(t.draft_state(&sent.id).0, "tentative");
    assert!(t.blob_path(&thread, sent.blob.as_ref().unwrap()).exists());
    accepted_settle.release();
    retry.await.unwrap().unwrap();
    assert_eq!(
        t.draft_state(&sent.id),
        ("bound", Some(thread.as_str().to_string()))
    );
    assert!(t.blob_path(&thread, sent.blob.as_ref().unwrap()).exists());
    assert_eq!(t.inputs(&thread).len(), 1);
    let shown = t
        .host
        .command(ClientFrame::CreateAssetUrl {
            machine: None,
            req_id: "show".into(),
            client_request_id: "show".into(),
            thread_id: thread.clone(),
            attachment_id: sent.id.clone(),
        })
        .await;
    assert!(shown.is_ok(), "{shown:?}");
    assert_eq!(
        t.send(&other, "steal", vec![sent])
            .await
            .unwrap_err()
            .reason,
        "invalid_request"
    );
}

struct ReleaseOnDrop(Vec<goat2_host::assets::uploads::SettleHold>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        for hold in &self.0 {
            hold.release();
        }
    }
}

async fn until(ready: impl Fn() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Uploaded video, audio, and image attachments (both direct thread uploads and bound drafts,
/// including generic `application/octet-stream` uploads detected by extension or magic bytes)
/// serve with accurate MIME types and full HTTP 206 `Range` support, while HTML and SVG uploads
/// remain download-safe `application/octet-stream`.
#[tokio::test]
async fn uploaded_media_attachments_serve_accurate_mime_and_ranges_while_svg_stays_download_safe() {
    let t = setup().await;
    let thread = t.thread("start").await;
    let client = reqwest::Client::new();

    let mp4_bytes = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00mp41isom".to_vec();
    let flac_bytes = b"fLaC\x00\x00\x00\x220123456789abcdef".to_vec();
    let webm_bytes = b"synthetic-webm-payload-bytes".to_vec();
    let ogg_bytes = b"OggS\x00\x02\x00\x00audio-bytes-here".to_vec();
    let avif_bytes = b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00mif1avif".to_vec();
    let svg_bytes =
        b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>".to_vec();

    let cases: Vec<(&str, &str, &str, Vec<u8>, &str)> = vec![
        (
            "mp4",
            "demo.mp4",
            "video/mp4",
            mp4_bytes.clone(),
            "video/mp4",
        ),
        (
            "webm-ext",
            "clip.webm",
            "application/octet-stream",
            webm_bytes.clone(),
            "video/webm",
        ),
        (
            "flac-sniff",
            "recording.bin",
            "application/octet-stream",
            flac_bytes.clone(),
            "audio/flac",
        ),
        (
            "ogg",
            "voice.ogg",
            "audio/ogg",
            ogg_bytes.clone(),
            "audio/ogg",
        ),
        (
            "m4a",
            "memo.m4a",
            "audio/x-m4a",
            mp4_bytes.clone(),
            "audio/mp4",
        ),
        (
            "avif",
            "photo.avif",
            "image/avif",
            avif_bytes.clone(),
            "image/avif",
        ),
        (
            "svg-safe",
            "icon.svg",
            "image/svg+xml",
            svg_bytes.clone(),
            "application/octet-stream",
        ),
    ];

    for (key, name, declared_mime, body, want_served_mime) in cases {
        let up = t
            .create(
                &thread,
                key,
                AttachmentUploadRequest::File {
                    name: name.into(),
                    mime_type: declared_mime.into(),
                    size_bytes: body.len() as u64,
                },
            )
            .await
            .unwrap();
        let sent = attachment(t.put(&up.relative_url, body.clone()).await).await;
        let shown = t
            .host
            .command(ClientFrame::CreateAssetUrl {
                machine: None,
                req_id: format!("show-{key}"),
                client_request_id: format!("show-{key}"),
                thread_id: thread.clone(),
                attachment_id: sent.id.clone(),
            })
            .await
            .unwrap()
            .asset_url
            .unwrap();

        let full_url = format!("{}{}", t.base, shown.relative_url);
        let served = client.get(&full_url).send().await.unwrap();
        assert_eq!(served.status(), 200, "{key}");
        assert_eq!(served.headers()["content-type"], want_served_mime, "{key}");
        assert_eq!(served.headers()["accept-ranges"], "bytes", "{key}");
        assert_eq!(
            served.headers()["content-length"],
            body.len().to_string(),
            "{key}"
        );
        if key == "svg-safe" {
            assert!(
                served.headers().get("content-security-policy").is_none(),
                "svg upload served as octet-stream without active CSP"
            );
        }
        assert_eq!(served.bytes().await.unwrap().as_ref(), body.as_slice());

        // Range 206 Partial Content works on the uploaded thread blob.
        let partial = client
            .get(&full_url)
            .header("range", "bytes=4-9")
            .send()
            .await
            .unwrap();
        assert_eq!(partial.status(), 206, "{key}");
        assert_eq!(partial.headers()["content-type"], want_served_mime, "{key}");
        assert_eq!(
            partial.headers()["content-range"],
            format!("bytes 4-9/{}", body.len()),
            "{key}"
        );
        assert_eq!(partial.headers()["content-length"], "6", "{key}");
        assert_eq!(partial.bytes().await.unwrap().as_ref(), &body[4..=9]);
    }

    // Bound draft video upload also preserves accurate MIME + 206 Range after bind.
    let draft_up = t
        .draft(
            "draft-mp4",
            AttachmentUploadRequest::File {
                name: "draft_clip.mp4".into(),
                mime_type: "application/octet-stream".into(),
                size_bytes: mp4_bytes.len() as u64,
            },
        )
        .await
        .unwrap();
    let draft_sent = attachment(t.put(&draft_up.relative_url, mp4_bytes.clone()).await).await;
    let bound_thread = t
        .start_with("start-draft-mp4", Some("watch"), vec![draft_sent.clone()])
        .await
        .unwrap()
        .thread_id
        .unwrap();
    t.until_settled(&draft_sent.id).await;
    let shown = t
        .host
        .command(ClientFrame::CreateAssetUrl {
            machine: None,
            req_id: "show-draft-mp4".into(),
            client_request_id: "show-draft-mp4".into(),
            thread_id: bound_thread,
            attachment_id: draft_sent.id.clone(),
        })
        .await
        .unwrap()
        .asset_url
        .unwrap();
    let partial = client
        .get(format!("{}{}", t.base, shown.relative_url))
        .header("range", "Bytes=0-7")
        .send()
        .await
        .unwrap();
    assert_eq!(partial.status(), 206);
    assert_eq!(partial.headers()["content-type"], "video/mp4");
    assert_eq!(
        partial.headers()["content-range"],
        format!("bytes 0-7/{}", mp4_bytes.len())
    );
    assert_eq!(partial.bytes().await.unwrap().as_ref(), &mp4_bytes[0..=7]);
}
