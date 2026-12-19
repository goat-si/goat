//! The Rust HTTP tunnel, session pool, owner generations and media proxy behind the FFI (`PenHttpMedia`, L2-B-wire)
//! against a real `goat2-pen` relay and daemon, with a `goat2` service that answers HTTP/1.1 (Range, ETag) after the
//! PENSVC/1 greeting. Unix only (the daemon's control socket is AF_UNIX).
#![cfg(unix)]

mod pen_go_support;

use goat2_client_ffi::pen_http_media_ffi::{
    PenHttpCompletion, PenHttpFailure, PenHttpFailureKind, PenHttpMedia, PenHttpMediaConfig,
    PenHttpUploadProgress,
};
use goat2_client_ffi::{PenChannel, PenPqMode};
use goat2_mobile_transport::pen::identity::{PenIdentity, encode_b64url};
use pen_go_support::{Node, NodeOptions, Registration, Relay, Root, greet, poll_until};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const WAIT: Duration = Duration::from_secs(20);
const BLOB_LEN: usize = 300_000;
const ETAG: &str = "\"blob-v1\"";
const OWNER: &str = "goat.mobile.cloud.test";

fn blob() -> Vec<u8> {
    (0..BLOB_LEN).map(|i| (i * 31 % 251) as u8).collect()
}

// ---- the goat2 HTTP service ----

#[derive(Debug, Clone)]
struct SeenRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// A loopback `goat2` service: PENSVC/1, then HTTP/1.1 keep-alive with `/blob` (Range + ETag), `/slow` (first bytes,
/// then silence), `/upload` (echoes the body length).
struct HttpService {
    port: u16,
    key: [u8; 32],
    deliveries: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    _rt: tokio::runtime::Runtime,
}

impl HttpService {
    fn start() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("service runtime");
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).expect("random");
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .expect("listen");
        let port = listener.local_addr().expect("addr").port();
        let deliveries = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (d, r) = (Arc::clone(&deliveries), Arc::clone(&requests));
        rt.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (d, r) = (Arc::clone(&d), Arc::clone(&r));
                tokio::spawn(async move {
                    if let Some((tcp, _)) = greet(tcp, &key).await {
                        d.fetch_add(1, Ordering::AcqRel);
                        serve_http(tcp, r).await;
                    }
                });
            }
        });
        Self {
            port,
            key,
            deliveries,
            requests,
            _rt: rt,
        }
    }

    fn seen(&self, path: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path == path)
            .count()
    }
}

async fn serve_http(tcp: tokio::net::TcpStream, seen: Arc<Mutex<Vec<SeenRequest>>>) {
    let (rd, mut wr) = tcp.into_split();
    let mut rd = BufReader::new(rd);
    let data = blob();
    loop {
        let mut line = String::new();
        if rd.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let (method, path) = (
            parts.next().unwrap_or_default().to_owned(),
            parts.next().unwrap_or_default().to_owned(),
        );
        let mut headers = HashMap::new();
        loop {
            let mut h = String::new();
            if rd.read_line(&mut h).await.unwrap_or(0) == 0 {
                return;
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        let len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; len];
        if rd.read_exact(&mut body).await.is_err() {
            return;
        }
        seen.lock().unwrap().push(SeenRequest {
            method: method.clone(),
            path: path.clone(),
            headers: headers.clone(),
            body: body.clone(),
        });
        let head_only = method == "HEAD";
        let reply: Vec<u8> = match path.as_str() {
            "/blob" => {
                let span = headers
                    .get("range")
                    .and_then(|r| r.strip_prefix("bytes="))
                    .and_then(|r| r.split_once('-'))
                    .and_then(|(s, e)| {
                        let s = s.parse::<usize>().ok()?;
                        let e = if e.is_empty() {
                            data.len() - 1
                        } else {
                            e.parse::<usize>().ok()?
                        };
                        Some((s, e.min(data.len() - 1)))
                    })
                    .filter(|_| headers.get("if-range").is_none_or(|v| v == ETAG));
                match span {
                    Some((s, e)) if s <= e => {
                        let mut out = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nETag: {ETAG}\r\nContent-Range: bytes {s}-{e}/{}\r\nContent-Length: {}\r\n\r\n",
                            data.len(),
                            e + 1 - s
                        )
                        .into_bytes();
                        if !head_only {
                            out.extend_from_slice(&data[s..=e]);
                        }
                        out
                    }
                    _ => {
                        let mut out = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nETag: {ETAG}\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\n\r\n",
                            data.len()
                        )
                        .into_bytes();
                        if !head_only {
                            out.extend_from_slice(&data);
                        }
                        out
                    }
                }
            }
            "/slow" => {
                let head = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 1048576\r\n\r\n";
                let _ = wr.write_all(head.as_bytes()).await;
                let _ = wr.write_all(&[7u8; 1024]).await;
                let _ = wr.flush().await;
                // Never finishes: the phone's cancel or sweep has to end it.
                std::future::pending::<()>().await;
                return;
            }
            "/upload" => {
                let text = format!("got {} bytes", body.len());
                format!(
                    "HTTP/1.1 201 Created\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{text}",
                    text.len()
                )
                .into_bytes()
            }
            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
        };
        if wr.write_all(&reply).await.is_err() {
            return;
        }
    }
}

// ---- the phone ----

struct Phone {
    noise_key_b64: String,
    node_id: String,
    noise_pub_b64: String,
}

fn phone() -> Phone {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).expect("random");
    let id = PenIdentity::from_phone_noise_key(key).expect("phone identity");
    Phone {
        noise_key_b64: encode_b64url(&key),
        node_id: id.node_id(),
        noise_pub_b64: id.noise_pub_b64(),
    }
}

struct World {
    _root: Root,
    relay: Relay,
    node: Node,
    service: HttpService,
    _reg: Registration,
    phone: Phone,
    dir: tempfile::TempDir,
}

fn world() -> World {
    let root = Root::new();
    let relay = Relay::start(&root);
    let node = Node::start(
        &root,
        "n",
        &NodeOptions {
            relays: vec![relay.url()],
            ..NodeOptions::default()
        },
    );
    node.wait_uplinks(&[relay.url()]);
    let service = HttpService::start();
    let mut reg = node.register_goat2_at(service.port, &service.key);
    let phone = phone();
    reg.set_clients(&[(phone.node_id.clone(), phone.noise_pub_b64.clone())]);
    reg.vouch();
    World {
        _root: root,
        relay,
        node,
        service,
        _reg: reg,
        phone,
        dir: tempfile::tempdir().expect("sink dir"),
    }
}

fn config() -> PenHttpMediaConfig {
    PenHttpMediaConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        allow_loopback_direct: true,
        enforce_relay_allowlist: false,
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(1);

fn request_id() -> String {
    format!("r{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

impl World {
    fn node_fields(&self, relays: Vec<String>, owner: Option<u64>) -> serde_json::Value {
        let mut v = serde_json::json!({
            "requestId": request_id(),
            "noiseKey": self.phone.noise_key_b64,
            "nodeId": self.node.node_id,
            "noisePub": self.node.noise_pub_b64,
            "relays": relays,
            "service": "goat2",
            "timeoutMs": 15000,
        });
        if let Some(g) = owner {
            v["owner"] = OWNER.into();
            v["ownerGen"] = g.into();
        }
        v
    }

    fn sink(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }
}

fn file_uri(p: &std::path::Path) -> String {
    // A space in the name proves percent-decoding of file:// URIs.
    format!("file://{}", p.display()).replace(' ', "%20")
}

fn merge(mut a: serde_json::Value, b: serde_json::Value) -> serde_json::Value {
    for (k, v) in b.as_object().unwrap() {
        a[k] = v.clone();
    }
    a
}

type Outcome = Result<serde_json::Value, PenHttpFailure>;

struct Collect(Mutex<Option<mpsc::Sender<Outcome>>>);

impl PenHttpCompletion for Collect {
    fn on_success(&self, result_json: String) {
        if let Some(tx) = self.0.lock().unwrap().take() {
            let _ = tx.send(Ok(serde_json::from_str(&result_json).expect("result json")));
        } else {
            panic!("completion called twice");
        }
    }
    fn on_failure(&self, failure: PenHttpFailure) {
        if let Some(tx) = self.0.lock().unwrap().take() {
            let _ = tx.send(Err(failure));
        } else {
            panic!("completion called twice");
        }
    }
}

fn completion() -> (Arc<dyn PenHttpCompletion>, mpsc::Receiver<Outcome>) {
    let (tx, rx) = mpsc::channel();
    (Arc::new(Collect(Mutex::new(Some(tx)))), rx)
}

fn fetch(svc: &PenHttpMedia, req: serde_json::Value) -> mpsc::Receiver<Outcome> {
    let (c, rx) = completion();
    svc.fetch_to_sink(req.to_string(), c);
    rx
}

fn wait(rx: &mpsc::Receiver<Outcome>) -> Outcome {
    rx.recv_timeout(WAIT).expect("a completion within 20 s")
}

/// One HTTP/1.1 request to the loopback proxy; returns (status, headers, body).
fn proxy_get(url: &str, host: &str, range: Option<&str>) -> (u16, String, Vec<u8>) {
    let rest = url.strip_prefix("http://").expect("http url");
    let (addr, path) = rest.split_at(rest.find('/').expect("path"));
    let mut s = std::net::TcpStream::connect(addr).expect("connect proxy");
    s.set_read_timeout(Some(WAIT)).unwrap();
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(r) = range {
        req.push_str(&format!("Range: {r}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let split = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("response head");
    let head = String::from_utf8_lossy(&out[..split]).into_owned();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap();
    (status, head, out[split + 4..].to_vec())
}

// ---- scenarios ----

#[test]
fn fetch_resume_and_upload_run_on_rust_over_a_real_relay() {
    let w = world();
    let svc = PenHttpMedia::new(config());
    let data = blob();

    let sink = w.sink("whole file.bin");
    let rx = fetch(
        &svc,
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "path": "/blob", "sinkPath": file_uri(&sink) }),
        ),
    );
    let r = wait(&rx).expect("fetch ok");
    assert_eq!(r["status"], 200);
    assert_eq!(r["bytesWritten"], BLOB_LEN as u64);
    assert_eq!(r["contentType"], "application/octet-stream");
    assert_eq!(r["headers"]["etag"], ETAG);
    assert_eq!(std::fs::read(&sink).unwrap(), data);

    // A partial file with its strong ETag sidecar resumes with Range + If-Range and appends the 206.
    let part = w.sink("part.bin");
    std::fs::write(&part, &data[..100_000]).unwrap();
    std::fs::write(w.sink("part.bin.etag"), ETAG).unwrap();
    let rx = fetch(
        &svc,
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({
                "path": "/blob",
                "sinkPath": file_uri(&part),
                "headers": { "Range": "bytes=100000-", "If-Range": ETAG },
                "keepPartial": true,
                "appendOn206": true,
            }),
        ),
    );
    let r = wait(&rx).expect("resume ok");
    assert_eq!(r["status"], 206);
    assert_eq!(std::fs::read(&part).unwrap(), data);
    let ranged = w
        .service
        .requests
        .lock()
        .unwrap()
        .iter()
        .rfind(|q| q.path == "/blob")
        .cloned()
        .unwrap();
    assert_eq!(
        ranged.headers.get("range").map(String::as_str),
        Some("bytes=100000-")
    );
    assert_eq!(
        ranged.headers.get("if-range").map(String::as_str),
        Some(ETAG)
    );

    // Uploads: text body, then a file.
    let (c, rx) = completion();
    svc.upload(
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "method": "POST", "path": "/upload", "bodyText": "hello" }),
        )
        .to_string(),
        c,
    );
    let r = wait(&rx).expect("upload ok");
    assert_eq!(r["status"], 201);
    assert_eq!(r["body"], "got 5 bytes");
    let src = w.sink("source file.bin");
    std::fs::write(&src, vec![1u8; 70_000]).unwrap();
    let (c, rx) = completion();
    svc.upload(
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "method": "PUT", "path": "/upload", "sourcePath": file_uri(&src) }),
        )
        .to_string(),
        c,
    );
    assert_eq!(
        wait(&rx).expect("file upload ok")["body"],
        "got 70000 bytes"
    );
    let uploads: Vec<_> = w
        .service
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|q| q.path == "/upload")
        .map(|q| (q.method.clone(), q.body.len()))
        .collect();
    assert_eq!(uploads, vec![("POST".into(), 5), ("PUT".into(), 70_000)]);
    // Keep-alive: the pool reused its sessions (at most 2 live per key).
    assert!(w.service.deliveries.load(Ordering::Acquire) <= 2);
}

#[test]
fn a_media_route_streams_range_and_outlives_unrelated_targets() {
    let w = world();
    let svc = PenHttpMedia::new(config());
    let (c, rx) = completion();
    svc.register_media_proxy_route(
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "path": "/blob" }),
        )
        .to_string(),
        c,
    );
    let url = wait(&rx).expect("route")["url"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let host = url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_owned();

    // 65 requests for unrelated targets (unreachable relay) do not take the route's dial context away.
    for i in 0..65 {
        let mut req = w.node_fields(vec!["http://127.0.0.1:1".into()], None);
        let mut other = [0u8; 32];
        getrandom::fill(&mut other).expect("random");
        other[0] = i as u8;
        req["noisePub"] = encode_b64url(&other).into();
        req["timeoutMs"] = 2000.into();
        let rx = fetch(
            &svc,
            merge(
                req,
                serde_json::json!({ "path": "/blob", "sinkPath": w.sink("x").display().to_string() }),
            ),
        );
        assert!(wait(&rx).is_err());
    }

    let (status, head, body) = proxy_get(&url, &host, Some("bytes=10-19"));
    assert_eq!(status, 206, "{head}");
    assert_eq!(body, blob()[10..20].to_vec());
    let token_wrong = {
        let mut u = url.clone();
        let at = u.find("/m/").unwrap() + 3;
        let c = if &u[at..at + 1] == "A" { "B" } else { "A" };
        u.replace_range(at..at + 1, c);
        u
    };
    let before = w.service.seen("/blob");
    assert_eq!(proxy_get(&token_wrong, &host, None).0, 403);
    assert_eq!(proxy_get(&url, "localhost", None).0, 403);
    assert_eq!(
        w.service.seen("/blob"),
        before,
        "refused requests reach no upstream"
    );
}

#[test]
fn owner_retirement_refuses_the_old_generation_and_the_sweep_stops_its_work() {
    let w = world();
    let svc = PenHttpMedia::new(config());
    assert_eq!(svc.owner_generation(OWNER.into()), 1);

    // A tagged route and a tagged fetch that streams forever.
    let (c, rx) = completion();
    svc.register_media_proxy_route(
        merge(
            w.node_fields(vec![w.relay.url()], Some(1)),
            serde_json::json!({ "path": "/blob" }),
        )
        .to_string(),
        c,
    );
    let url = wait(&rx).expect("route")["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let host = url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let slow = fetch(
        &svc,
        merge(
            w.node_fields(vec![w.relay.url()], Some(1)),
            serde_json::json!({ "path": "/slow", "sinkPath": w.sink("slow").display().to_string() }),
        ),
    );
    poll_until("the slow request reached the service", || {
        (w.service.seen("/slow") == 1).then_some(())
    });
    assert!(svc.dial_contexts_of(OWNER) >= 1);

    assert_eq!(svc.commit_owner_retirement(OWNER.into()), 2);
    // Retirement alone purges the owner's dial contexts and refuses the old generation everywhere.
    assert_eq!(svc.dial_contexts_of(OWNER), 0);
    let rx = fetch(
        &svc,
        merge(
            w.node_fields(vec![w.relay.url()], Some(1)),
            serde_json::json!({ "path": "/blob", "sinkPath": w.sink("old").display().to_string() }),
        ),
    );
    assert_eq!(wait(&rx).unwrap_err().kind, PenHttpFailureKind::Retired);
    assert_eq!(proxy_get(&url, &host, None).0, 410);

    assert!(svc.sweep_owner(OWNER.into(), 2) >= 1);
    let failure = wait(&slow).unwrap_err();
    assert!(
        matches!(
            failure.kind,
            PenHttpFailureKind::Canceled | PenHttpFailureKind::Retired
        ),
        "{failure:?}"
    );

    // The new generation works.
    let rx = fetch(
        &svc,
        merge(
            w.node_fields(vec![w.relay.url()], Some(2)),
            serde_json::json!({ "path": "/blob", "sinkPath": w.sink("new").display().to_string() }),
        ),
    );
    assert_eq!(wait(&rx).expect("new generation")["status"], 200);
}

#[test]
fn cancel_eviction_and_shutdown_end_work_with_exactly_one_completion() {
    let w = world();
    let svc = PenHttpMedia::new(config());
    let mut req = w.node_fields(vec![w.relay.url()], None);
    let id = req["requestId"].as_str().unwrap().to_owned();
    req = merge(
        req,
        serde_json::json!({ "path": "/slow", "sinkPath": w.sink("c").display().to_string() }),
    );
    let rx = fetch(&svc, req.clone());
    poll_until("the slow request reached the service", || {
        (w.service.seen("/slow") == 1).then_some(())
    });
    // A second request with the same id is refused while the first runs.
    let dup = fetch(&svc, req);
    assert_eq!(wait(&dup).unwrap_err().kind, PenHttpFailureKind::Invalid);
    assert!(svc.cancel(id.clone()));
    assert_eq!(wait(&rx).unwrap_err().kind, PenHttpFailureKind::Canceled);
    assert!(!svc.cancel(id), "a finished request is gone");

    // A finished fetch leaves one idle session; eviction closes it.
    let rx = fetch(
        &svc,
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "path": "/blob", "sinkPath": w.sink("e").display().to_string() }),
        ),
    );
    wait(&rx).expect("fetch");
    poll_until("an idle session", || (svc.evict() >= 1).then_some(()));

    // Shutdown ends a running request once and refuses new ones.
    let rx = fetch(
        &svc,
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "path": "/slow", "sinkPath": w.sink("s").display().to_string() }),
        ),
    );
    poll_until("the second slow request", || {
        (w.service.seen("/slow") == 2).then_some(())
    });
    svc.shutdown();
    svc.shutdown();
    assert_eq!(wait(&rx).unwrap_err().kind, PenHttpFailureKind::Canceled);
    let rx = fetch(
        &svc,
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "path": "/blob", "sinkPath": w.sink("z").display().to_string() }),
        ),
    );
    assert_eq!(wait(&rx).unwrap_err().kind, PenHttpFailureKind::Canceled);
}

// ---- the confirmation gate ----

/// A WebSocket relay proxy that forwards everything but holds the relay's first binary message (the node's handshake
/// answer) until released, and counts the phone's binary messages after the release.
struct HoldingProxy {
    addr: String,
    phone_binaries: Arc<AtomicUsize>,
    held: Arc<AtomicUsize>,
    after_release: Arc<AtomicUsize>,
    phone_closed: Arc<AtomicBool>,
    release: Arc<tokio::sync::Notify>,
    released: Arc<AtomicBool>,
    _rt: tokio::runtime::Runtime,
}

impl HoldingProxy {
    fn start(relay_addr: String) -> Self {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let phone_binaries = Arc::new(AtomicUsize::new(0));
        let held = Arc::new(AtomicUsize::new(0));
        let after_release = Arc::new(AtomicUsize::new(0));
        let phone_closed = Arc::new(AtomicBool::new(false));
        let release = Arc::new(tokio::sync::Notify::new());
        let released = Arc::new(AtomicBool::new(false));
        let (pb, hd, ar, pc, rl, rd) = (
            Arc::clone(&phone_binaries),
            Arc::clone(&held),
            Arc::clone(&after_release),
            Arc::clone(&phone_closed),
            Arc::clone(&release),
            Arc::clone(&released),
        );
        rt.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (pb, hd, ar, pc, rl, rd, relay) = (
                    Arc::clone(&pb),
                    Arc::clone(&hd),
                    Arc::clone(&ar),
                    Arc::clone(&pc),
                    Arc::clone(&rl),
                    Arc::clone(&rd),
                    relay_addr.clone(),
                );
                tokio::spawn(async move {
                    let path = Arc::new(Mutex::new(String::new()));
                    let p2 = Arc::clone(&path);
                    #[allow(
                        clippy::result_large_err,
                        reason = "tungstenite's handshake Callback signature returns its own error response"
                    )]
                    let cb =
                        move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                              resp| {
                            *p2.lock().unwrap() = req.uri().to_string();
                            Ok(resp)
                        };
                    let Ok(phone) = tokio_tungstenite::accept_hdr_async(tcp, cb).await else {
                        return;
                    };
                    let target = format!("ws://{relay}{}", path.lock().unwrap());
                    let Ok((up, _)) = tokio_tungstenite::connect_async(target).await else {
                        return;
                    };
                    let (mut phone_tx, mut phone_rx) = phone.split();
                    let (mut up_tx, mut up_rx) = up.split();
                    let to_relay = async {
                        while let Some(Ok(m)) = phone_rx.next().await {
                            if matches!(m, Message::Binary(_)) {
                                pb.fetch_add(1, Ordering::AcqRel);
                                if rd.load(Ordering::Acquire) {
                                    ar.fetch_add(1, Ordering::AcqRel);
                                }
                            }
                            if up_tx.send(m).await.is_err() {
                                break;
                            }
                        }
                        pc.store(true, Ordering::Release);
                    };
                    let to_phone = async {
                        let mut first = true;
                        while let Some(Ok(m)) = up_rx.next().await {
                            if first && matches!(m, Message::Binary(_)) {
                                first = false;
                                hd.fetch_add(1, Ordering::AcqRel);
                                let wake = rl.notified();
                                if !rd.load(Ordering::Acquire) {
                                    wake.await;
                                }
                            }
                            if phone_tx.send(m).await.is_err() {
                                break;
                            }
                        }
                    };
                    tokio::select! { _ = to_relay => {}, _ = to_phone => {} }
                    pc.store(true, Ordering::Release);
                });
            }
        });
        Self {
            addr,
            phone_binaries,
            held,
            after_release,
            phone_closed,
            release,
            released,
            _rt: rt,
        }
    }

    fn open(&self) {
        self.released.store(true, Ordering::Release);
        self.release.notify_waiters();
    }
}

#[test]
fn a_retirement_during_the_handshake_never_confirms_the_session() {
    let w = world();
    let proxy = HoldingProxy::start(w.relay.addr.clone());
    let svc = PenHttpMedia::new(config());
    assert_eq!(svc.owner_generation(OWNER.into()), 1);
    let rx = fetch(
        &svc,
        merge(
            w.node_fields(vec![format!("http://{}", proxy.addr)], Some(1)),
            serde_json::json!({ "path": "/blob", "sinkPath": w.sink("gate").display().to_string() }),
        ),
    );
    // The phone's first handshake message went through and the node's answer is held.
    poll_until("the node's handshake answer is held", || {
        (proxy.phone_binaries.load(Ordering::Acquire) >= 1
            && proxy.held.load(Ordering::Acquire) == 1)
            .then_some(())
    });
    assert_eq!(svc.live_dials(), 1);
    // No sweep: the commit alone must stop the confirmation.
    assert_eq!(svc.commit_owner_retirement(OWNER.into()), 2);
    proxy.open();
    let failure = wait(&rx).unwrap_err();
    assert!(
        matches!(
            failure.kind,
            PenHttpFailureKind::Retired | PenHttpFailureKind::Canceled
        ),
        "{failure:?}"
    );
    poll_until("the phone closed its relay socket", || {
        proxy.phone_closed.load(Ordering::Acquire).then_some(())
    });
    assert_eq!(
        proxy.after_release.load(Ordering::Acquire),
        0,
        "no confirmation record after the retirement"
    );
    assert_eq!(w.service.deliveries.load(Ordering::Acquire), 0);
    assert_eq!(svc.live_dials(), 0);
}

#[test]
fn upload_bytes_and_file_upload_report_throttled_progress_over_a_real_relay() {
    struct ProgressRecorder {
        events: Arc<Mutex<Vec<(u64, u64)>>>,
        panics: bool,
    }

    impl PenHttpUploadProgress for ProgressRecorder {
        fn on_progress(&self, bytes_sent: u64, total_bytes: u64) {
            self.events.lock().unwrap().push((bytes_sent, total_bytes));
            assert!(!self.panics, "foreign progress callback threw");
        }
    }

    let w = world();
    let svc = PenHttpMedia::new(config());

    // 1. Raw Vec<u8> FFI upload > 64 KiB (zero base64 JSON) with progress.
    let bin_len = 200 * 1024;
    let payload: Vec<u8> = (0..bin_len).map(|i| (i * 17 % 251) as u8).collect();
    let bin_events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
    let (c, rx) = completion();
    svc.upload_bytes(
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "method": "POST", "path": "/upload" }),
        )
        .to_string(),
        payload.clone(),
        Some(Arc::new(ProgressRecorder {
            events: Arc::clone(&bin_events),
            panics: false,
        })),
        c,
    );
    let r = wait(&rx).expect("upload_bytes ok");
    assert_eq!(r["status"], 201);
    assert_eq!(r["body"], format!("got {bin_len} bytes"));
    let recorded = bin_events.lock().unwrap().clone();
    assert!(!recorded.is_empty(), "expected upload_bytes progress");
    assert_eq!(
        recorded.last().copied(),
        Some((bin_len as u64, bin_len as u64))
    );
    assert!(recorded.windows(2).all(|w| w[0].0 < w[1].0));

    // 2. Multi-chunk file upload with progress.
    let file_len = 320 * 1024;
    let src = w.sink("progress-upload.bin");
    std::fs::write(&src, vec![0x5a; file_len]).unwrap();
    let file_events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
    let (c, rx) = completion();
    svc.upload_with_progress(
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "method": "PUT", "path": "/upload", "sourcePath": file_uri(&src) }),
        )
        .to_string(),
        Some(Arc::new(ProgressRecorder {
            events: Arc::clone(&file_events),
            panics: false,
        })),
        c,
    );
    let r = wait(&rx).expect("file upload_with_progress ok");
    assert_eq!(r["body"], format!("got {file_len} bytes"));
    let recorded = file_events.lock().unwrap().clone();
    assert!(!recorded.is_empty(), "expected file upload progress");
    assert_eq!(
        recorded.last().copied(),
        Some((file_len as u64, file_len as u64))
    );
    assert!(recorded.windows(2).all(|w| w[0].0 < w[1].0));

    // 3. A panicking foreign progress listener is caught and counted without failing the upload.
    let fault_events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
    let (c, rx) = completion();
    svc.upload_bytes(
        merge(
            w.node_fields(vec![w.relay.url()], None),
            serde_json::json!({ "method": "POST", "path": "/upload" }),
        )
        .to_string(),
        vec![0x33; 16 * 1024],
        Some(Arc::new(ProgressRecorder {
            events: Arc::clone(&fault_events),
            panics: true,
        })),
        c,
    );
    assert_eq!(
        wait(&rx).expect("upload survives callback panic")["status"],
        201
    );
    assert!(svc.fault_counts()[1] >= 1);
}
