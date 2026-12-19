//! Regressions for the Astra 6.3 code review of the svc core (round 1): every test failed before its fix.

use futures_util::StreamExt;
use goat2_mobile_transport::svc::http_pool::{
    DialFence, HttpPool, PoolConfig, PoolDialer, PoolError, PoolIo, PoolRequest, PoolTarget,
    RequestBody, Upload, UploadBody, parse_headers_json,
};
use goat2_mobile_transport::svc::media_proxy::{
    MediaProxy, MediaProxyConfig, MediaUpstream, UpstreamRequest, UpstreamResponse,
};
use goat2_mobile_transport::svc::owner_gen::OwnerRegistry;
use goat2_mobile_transport::svc::{BoxFuture, Cancel};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame};
use hyper::{HeaderMap, Method, StatusCode};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::sync::{Notify, mpsc};

fn target() -> PoolTarget {
    PoolTarget {
        phone_key: "phone".into(),
        node_id: "node".into(),
        node_noise_pub: "pub".into(),
        service: "goat2".into(),
    }
}

fn get(path: &str) -> PoolRequest {
    PoolRequest {
        method: Method::GET,
        path: path.into(),
        headers: HeaderMap::new(),
        body: RequestBody::Empty,
    }
}

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    // discipline-allow: test-wall-clock bounded poll of a condition (10 s deadline)
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !ok() {
        // discipline-allow: test-wall-clock bounded poll of a condition (10 s deadline)
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::task::yield_now().await;
        // discipline-allow: test-fixed-sleep poll interval of the bounded condition wait above
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A stream whose shutdown and first write wait for gates the test opens.
struct GatedIo {
    inner: DuplexStream,
    write_gate: Arc<Gate>,
    shutdown_gate: Arc<Gate>,
}

#[derive(Default)]
struct Gate {
    open: AtomicBool,
    polled: AtomicBool,
    notify: Notify,
    waker: Mutex<Option<std::task::Waker>>,
}

impl Gate {
    fn opened() -> Arc<Self> {
        let g = Arc::new(Self::default());
        g.open.store(true, Ordering::SeqCst);
        g
    }

    fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
        if let Some(w) = self.waker.lock().unwrap().take() {
            w.wake();
        }
        self.notify.notify_waiters();
    }

    fn poll(&self, cx: &mut Context<'_>) -> Poll<()> {
        self.polled.store(true, Ordering::SeqCst);
        if self.open.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        *self.waker.lock().unwrap() = Some(cx.waker().clone());
        if self.open.load(Ordering::SeqCst) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl AsyncRead for GatedIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for GatedIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if self.write_gate.poll(cx).is_pending() {
            return Poll::Pending;
        }
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.shutdown_gate.poll(cx).is_pending() {
            return Poll::Pending;
        }
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Hands every dial's host end to the test, with its gates.
struct TestDialer {
    hosts: mpsc::UnboundedSender<DuplexStream>,
    write_gate: Mutex<Arc<Gate>>,
    shutdown_gate: Mutex<Arc<Gate>>,
}

impl PoolDialer for TestDialer {
    fn dial(
        &self,
        _t: PoolTarget,
        fence: DialFence,
    ) -> BoxFuture<'static, Result<Box<dyn PoolIo>, PoolError>> {
        let (phone, host) = tokio::io::duplex(64 * 1024);
        let io = GatedIo {
            inner: phone,
            write_gate: Arc::clone(&self.write_gate.lock().unwrap()),
            shutdown_gate: Arc::clone(&self.shutdown_gate.lock().unwrap()),
        };
        let _ = self.hosts.send(host);
        Box::pin(async move {
            if fence.is_canceled() {
                return Err(PoolError::Canceled);
            }
            Ok(Box::new(io) as Box<dyn PoolIo>)
        })
    }
}

fn test_pool(
    owners: Option<&OwnerRegistry>,
) -> (
    HttpPool,
    Arc<TestDialer>,
    mpsc::UnboundedReceiver<DuplexStream>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    let dialer = Arc::new(TestDialer {
        hosts: tx,
        write_gate: Mutex::new(Gate::opened()),
        shutdown_gate: Mutex::new(Gate::opened()),
    });
    let pool = HttpPool::new(dialer.clone(), PoolConfig::default(), owners);
    (pool, dialer, rx)
}

/// Reads one request head from a host end.
async fn read_head(host: &mut DuplexStream) -> Vec<u8> {
    let mut got = Vec::new();
    let mut b = [0u8; 1024];
    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = host.read(&mut b).await.unwrap();
        assert!(n > 0, "the request ended early");
        got.extend_from_slice(&b[..n]);
    }
    got
}

#[tokio::test]
async fn dropped_request_futures_give_their_slots_back() {
    let (pool, _dialer, mut hosts) = test_pool(None);
    let t = target();
    // Two requests whose host never answers, given up by their callers (as fetch_to_sink's timeout does).
    let mut held = Vec::new();
    for _ in 0..2 {
        let p = pool.clone();
        let t2 = t.clone();
        let fut = async move { p.request(&t2, None, &get("/hang"), &Cancel::new()).await };
        tokio::pin!(fut);
        let mut host = tokio::select! {
            h = hosts.recv() => h.unwrap(),
            r = &mut fut => panic!("answered without a host: {r:?}"),
        };
        let reading = async { read_head(&mut host).await };
        tokio::select! {
            _ = reading => {}
            r = &mut fut => panic!("answered early: {r:?}"),
        }
        // The future is dropped here with its session in hand.
        held.push(host);
    }
    eventually("both slots to come back", || {
        pool.node_stats(&t, None).live == 0
    })
    .await;
    // A third request dials and is answered.
    let p = pool.clone();
    let t2 = t.clone();
    let third =
        tokio::spawn(async move { p.request(&t2, None, &get("/ok"), &Cancel::new()).await });
    let mut host = tokio::time::timeout(Duration::from_secs(5), hosts.recv())
        .await
        .expect("a third dial")
        .unwrap();
    read_head(&mut host).await;
    host.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
        .await
        .unwrap();
    let resp = tokio::time::timeout(Duration::from_secs(5), third)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(resp.status, StatusCode::OK);
}

#[tokio::test]
async fn an_abandoned_close_idle_wait_still_frees_the_slots() {
    let (pool, dialer, mut hosts) = test_pool(None);
    let t = target();
    let shutdown = Arc::new(Gate::default());
    *dialer.shutdown_gate.lock().unwrap() = Arc::clone(&shutdown);
    let p = pool.clone();
    let t2 = t.clone();
    let req = tokio::spawn(async move {
        let mut r = p
            .request(&t2, None, &get("/ok"), &Cancel::new())
            .await
            .unwrap();
        while r.body.chunk().await.is_some() {}
    });
    let mut host = hosts.recv().await.unwrap();
    read_head(&mut host).await;
    host.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
        .await
        .unwrap();
    req.await.unwrap();
    eventually("the session to go idle", || {
        pool.node_stats(&t, None).idle == 1
    })
    .await;
    // The close stalls in its shutdown; the caller gives up its wait at once.
    let _ = tokio::time::timeout(
        Duration::from_millis(1),
        pool.close_idle_for_node("phone", "node"),
    )
    .await;
    eventually("the close to be in its shutdown", || {
        shutdown.polled.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(
        pool.node_stats(&t, None).live,
        1,
        "still counted while it closes"
    );
    shutdown.open();
    eventually("the slot to come back after the close returned", || {
        pool.node_stats(&t, None).live == 0
    })
    .await;
}

/// L2-E: a socket or pairing dial on another service's runtime frees the node's idle sessions. That runtime may shut down
/// while a close is still running; the close runs on the session's runtime, so the slot still comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_idle_from_a_runtime_that_shuts_down_still_frees_the_slot() {
    let (pool, dialer, mut hosts) = test_pool(None);
    let t = target();
    let shutdown = Arc::new(Gate::default());
    *dialer.shutdown_gate.lock().unwrap() = Arc::clone(&shutdown);
    let p = pool.clone();
    let t2 = t.clone();
    let req = tokio::spawn(async move {
        let mut r = p
            .request(&t2, None, &get("/ok"), &Cancel::new())
            .await
            .unwrap();
        while r.body.chunk().await.is_some() {}
    });
    let mut host = hosts.recv().await.unwrap();
    read_head(&mut host).await;
    host.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
        .await
        .unwrap();
    req.await.unwrap();
    eventually("the session to go idle", || {
        pool.node_stats(&t, None).idle == 1
    })
    .await;
    // Another runtime asks for the close, gives up its wait and is shut down while the close stalls in its shutdown.
    let p = pool.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let _ = tokio::time::timeout(
                Duration::from_millis(1),
                p.close_idle_for_node("phone", "node"),
            )
            .await;
        });
        drop(rt);
    })
    .join()
    .unwrap();
    eventually("the close to be in its shutdown", || {
        shutdown.polled.load(Ordering::SeqCst)
    })
    .await;
    shutdown.open();
    eventually("the slot to come back", || {
        pool.node_stats(&t, None).live == 0
    })
    .await;
    // The key dials again.
    let p = pool.clone();
    let req = tokio::spawn(async move {
        let mut r = p
            .request(&target(), None, &get("/ok"), &Cancel::new())
            .await
            .unwrap();
        while r.body.chunk().await.is_some() {}
    });
    let mut host = hosts.recv().await.unwrap();
    read_head(&mut host).await;
    host.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
        .await
        .unwrap();
    req.await.unwrap();
}

#[tokio::test]
async fn a_retirement_between_dispatch_and_the_first_write_sends_nothing() {
    let owners = OwnerRegistry::new();
    let (pool, dialer, mut hosts) = test_pool(Some(&owners));
    let gate = Arc::new(Gate::default());
    *dialer.write_gate.lock().unwrap() = Arc::clone(&gate);
    let g = owners.generation("acct");
    let tag = owners.tag("acct", g).unwrap();
    let p = pool.clone();
    let req = tokio::spawn(async move {
        p.request(&target(), Some(tag), &get("/ok"), &Cancel::new())
            .await
    });
    let mut host = hosts.recv().await.unwrap();
    // The request was handed to the connection, which is now waiting to write its first byte.
    eventually("the first write to be attempted", || {
        gate.polled.load(Ordering::SeqCst)
    })
    .await;
    owners.commit_retirement("acct");
    gate.open();
    let r = tokio::time::timeout(Duration::from_secs(5), req)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.unwrap_err(), PoolError::Retired);
    let mut b = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(5), host.read(&mut b))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "no byte of the request reached the host");
}

#[test]
fn a_huge_header_map_is_refused_without_a_panic() {
    let mut json = String::from("{");
    for i in 0..40_000 {
        if i > 0 {
            json.push(',');
        }
        json.push_str(&format!("\"x-h{i}\":\"v\""));
    }
    json.push('}');
    assert!(matches!(
        parse_headers_json(&json),
        Err(PoolError::Invalid(_))
    ));
    let many: String = format!(
        "{{{}}}",
        (0..101)
            .map(|i| format!("\"x-{i}\":\"v\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    assert!(matches!(
        parse_headers_json(&many),
        Err(PoolError::Invalid(_))
    ));
}

/// An upstream that streams 256 KiB chunks forever.
struct Endless {
    calls: AtomicUsize,
}

impl MediaUpstream for Endless {
    fn fetch(
        &self,
        _req: UpstreamRequest,
    ) -> BoxFuture<'static, Result<UpstreamResponse, PoolError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let chunk = Bytes::from(vec![7u8; 256 * 1024]);
            let stream = futures_util::stream::repeat_with(move || {
                Ok::<_, std::io::Error>(Frame::data(chunk.clone()))
            });
            let mut headers = HeaderMap::new();
            headers.insert(hyper::header::CONTENT_TYPE, "video/mp4".parse().unwrap());
            Ok(UpstreamResponse {
                status: StatusCode::OK,
                headers,
                body: StreamBody::new(stream.boxed()).boxed_unsync(),
            })
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn players_that_stop_reading_lose_their_slots_to_the_watchdog() {
    let owners = OwnerRegistry::new();
    let proxy = MediaProxy::start(
        Arc::new(Endless {
            calls: AtomicUsize::new(0),
        }),
        Arc::clone(&owners),
        MediaProxyConfig {
            idle_timeout: Duration::from_millis(300),
            max_duration: Duration::from_secs(2),
            ..MediaProxyConfig::default()
        },
    )
    .await
    .unwrap();
    let url = proxy.register_route(target(), "/v.mp4", None).unwrap();
    let path = url
        .strip_prefix(&format!("http://127.0.0.1:{}", proxy.port()))
        .unwrap()
        .to_owned();
    let mut players = Vec::new();
    for _ in 0..2 {
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", proxy.port()))
            .await
            .unwrap();
        c.write_all(
            format!(
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                proxy.port()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        // A player that asks and never reads.
        players.push(c);
    }
    eventually("both slots to be taken", || proxy.active_streams() == 2).await;
    eventually("the watchdog to free both slots", || {
        proxy.active_streams() == 0
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eviction_from_a_plain_thread_keeps_the_slot_until_the_close_returns() {
    let (pool, dialer, mut hosts) = test_pool(None);
    let t = target();
    let shutdown = Arc::new(Gate::default());
    *dialer.shutdown_gate.lock().unwrap() = Arc::clone(&shutdown);
    let p = pool.clone();
    let req = tokio::spawn(async move {
        let mut r = p
            .request(&target(), None, &get("/ok"), &Cancel::new())
            .await
            .unwrap();
        while r.body.chunk().await.is_some() {}
    });
    let mut host = hosts.recv().await.unwrap();
    read_head(&mut host).await;
    host.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
        .await
        .unwrap();
    req.await.unwrap();
    eventually("the session to go idle", || {
        pool.node_stats(&t, None).idle == 1
    })
    .await;
    // A synchronous caller on a thread without a runtime evicts.
    let p = pool.clone();
    let closed = std::thread::spawn(move || p.evict()).join().unwrap();
    assert_eq!(closed, 1);
    eventually("the close to be in its shutdown", || {
        shutdown.polled.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(
        pool.node_stats(&t, None).live,
        1,
        "counted until the session is torn down"
    );
    shutdown.open();
    eventually("the slot to come back", || {
        pool.node_stats(&t, None).live == 0
    })
    .await;
}

/// An upstream that answers its head after 150 ms and its one chunk 150 ms later.
struct Slow;

impl MediaUpstream for Slow {
    fn fetch(
        &self,
        _req: UpstreamRequest,
    ) -> BoxFuture<'static, Result<UpstreamResponse, PoolError>> {
        Box::pin(async move {
            // discipline-allow: test-fixed-sleep the upstream's own answer delay under test, not a wait for a child
            tokio::time::sleep(Duration::from_millis(150)).await;
            let stream = futures_util::stream::once(async {
                // discipline-allow: test-fixed-sleep the upstream's own chunk delay under test, not a wait for a child
                tokio::time::sleep(Duration::from_millis(150)).await;
                Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"slow-but-alive")))
            });
            let mut headers = HeaderMap::new();
            headers.insert(hyper::header::CONTENT_LENGTH, "14".parse().unwrap());
            Ok(UpstreamResponse {
                status: StatusCode::OK,
                headers,
                body: StreamBody::new(stream.boxed()).boxed_unsync(),
            })
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_idle_limit_counts_from_the_last_progress_not_from_enrolment() {
    let owners = OwnerRegistry::new();
    let proxy = MediaProxy::start(
        Arc::new(Slow),
        Arc::clone(&owners),
        MediaProxyConfig {
            idle_timeout: Duration::from_millis(250),
            ..MediaProxyConfig::default()
        },
    )
    .await
    .unwrap();
    let url = proxy.register_route(target(), "/v.mp4", None).unwrap();
    let path = url
        .strip_prefix(&format!("http://127.0.0.1:{}", proxy.port()))
        .unwrap()
        .to_owned();
    let mut c = tokio::net::TcpStream::connect(("127.0.0.1", proxy.port()))
        .await
        .unwrap();
    c.write_all(
        format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            proxy.port()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut got = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), c.read_to_end(&mut got))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&got);
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(
        text.ends_with("slow-but-alive"),
        "the whole body arrived: {text}"
    );
}

#[tokio::test]
async fn file_upload_opens_and_fstats_fd_before_send_and_rejects_non_regular_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("source.bin");
    let original = b"fd-pinned-upload-payload".to_vec();
    tokio::fs::write(&path, &original).await.expect("write");

    let (pool, dialer, mut hosts) = test_pool(None);
    let gate = Arc::new(Gate::default());
    *dialer.write_gate.lock().unwrap() = Arc::clone(&gate);

    let progress_events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
    let seen_progress = Arc::clone(&progress_events);
    let upload = Upload {
        method: Method::PUT,
        path: "/api/upload".into(),
        headers_json: String::new(),
        body: UploadBody::File(path.clone()),
        timeout_ms: 5_000,
    };
    let p = pool.clone();
    let req = tokio::spawn(async move {
        p.upload_with_progress(
            &target(),
            None,
            &upload,
            Some(Arc::new(move |sent, total| {
                seen_progress.lock().unwrap().push((sent, total));
            })),
            &Cancel::new(),
        )
        .await
    });

    let mut host = hosts.recv().await.unwrap();
    eventually("the upload write to be attempted", || {
        gate.polled.load(Ordering::SeqCst)
    })
    .await;

    // Swap the file at the original path before a single wire byte leaves the client.
    tokio::fs::remove_file(&path).await.expect("unlink");
    tokio::fs::write(&path, b"swapped-payload-with-different-content-and-length")
        .await
        .expect("write replacement");
    gate.open();

    // Read the full request head + exact original body bytes from the host end.
    let mut raw = Vec::new();
    let mut buf = [0u8; 1024];
    let head_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = host.read(&mut buf).await.unwrap();
        assert!(n > 0, "upload request ended before head");
        raw.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
    assert!(
        head.contains(&format!("content-length: {}", original.len())),
        "unexpected request head: {head}"
    );
    while raw.len() < head_end + original.len() {
        let n = host.read(&mut buf).await.unwrap();
        assert!(n > 0, "upload request ended before full body");
        raw.extend_from_slice(&buf[..n]);
    }
    assert_eq!(
        &raw[head_end..head_end + original.len()],
        original.as_slice()
    );

    host.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nok")
        .await
        .unwrap();
    let res = tokio::time::timeout(Duration::from_secs(5), req)
        .await
        .unwrap()
        .unwrap()
        .expect("upload ok");
    assert_eq!(res.status, 201);
    assert_eq!(res.body, "ok");
    assert_eq!(
        progress_events.lock().unwrap().last().copied(),
        Some((original.len() as u64, original.len() as u64))
    );

    // Non-regular files (directories) and missing paths are rejected via the open->fstat path.
    let dir_upload = Upload {
        method: Method::POST,
        path: "/api/upload".into(),
        headers_json: String::new(),
        body: UploadBody::File(dir.path().to_path_buf()),
        timeout_ms: 5_000,
    };
    assert!(matches!(
        pool.upload(&target(), None, &dir_upload, &Cancel::new())
            .await,
        Err(PoolError::Invalid(_))
    ));
    let missing_upload = Upload {
        method: Method::POST,
        path: "/api/upload".into(),
        headers_json: String::new(),
        body: UploadBody::File(dir.path().join("does-not-exist.bin")),
        timeout_ms: 5_000,
    };
    assert!(matches!(
        pool.upload(&target(), None, &missing_upload, &Cancel::new())
            .await,
        Err(PoolError::Io(_))
    ));
}
