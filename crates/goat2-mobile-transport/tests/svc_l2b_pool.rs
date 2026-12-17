//! HTTP/1.1 pool regressions from the Go mobile bridge. The test owns the peer end
//! of each dial so it can stop between a write and the first response byte.
use futures_util::poll;
use goat2_mobile_transport::svc::{
    BoxFuture, Cancel, ClockReading, SvcClock,
    http_pool::{
        DialFence, FetchResult, FetchToSink, HttpPool, PoolConfig, PoolDialer, PoolError, PoolIo,
        PoolRequest, PoolTarget, PooledResponse, RequestBody,
    },
    owner_gen::{OwnerRegistry, OwnerTag},
};
use http_body_util::BodyExt;
use hyper::Method;
use std::{
    fs, io,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf, duplex},
    sync::mpsc,
    task::JoinHandle,
    time::{advance, timeout},
};

const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

async fn bounded<T>(f: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(5), f)
        .await
        .expect("pool progress")
}

async fn until(mut ready: impl FnMut() -> bool) {
    // A yielding task prevents a paused Tokio clock from auto-advancing.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            std::time::Instant::now() < deadline,
            "pool state did not change"
        );
        tokio::task::yield_now().await;
    }
}

fn target() -> PoolTarget {
    PoolTarget {
        phone_key: "phone".into(),
        node_id: "node".into(),
        node_noise_pub: "pub".into(),
        service: "goat2".into(),
    }
}

fn request(method: Method) -> PoolRequest {
    let body = if method == Method::GET {
        RequestBody::Empty
    } else {
        RequestBody::Bytes("data".into())
    };
    PoolRequest {
        method,
        path: "/asset".into(),
        headers: Default::default(),
        body,
    }
}

type DialResult = Result<Box<dyn PoolIo>, PoolError>;
struct Dialer<F>(F);

impl<F, Fut> PoolDialer for Dialer<F>
where
    F: Fn(DialFence) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = DialResult> + Send + 'static,
{
    fn dial(&self, _: PoolTarget, fence: DialFence) -> BoxFuture<'static, DialResult> {
        Box::pin((self.0)(fence))
    }
}

type Peers = mpsc::UnboundedReceiver<DuplexStream>;

fn open(tx: &mpsc::UnboundedSender<DuplexStream>) -> DuplexStream {
    let (client, peer) = duplex(128 * 1024);
    tx.send(peer).unwrap();
    client
}

fn setup(cfg: PoolConfig, owners: Option<&OwnerRegistry>) -> (HttpPool, Peers) {
    let (tx, rx) = mpsc::unbounded_channel();
    let dialer = Dialer(move |_| {
        let io = open(&tx);
        async move { Ok(Box::new(io) as Box<dyn PoolIo>) }
    });
    (HttpPool::new(Arc::new(dialer), cfg, owners), rx)
}

fn pool() -> (HttpPool, Peers) {
    setup(PoolConfig::default(), None)
}

type Exchange = JoinHandle<Result<PooledResponse, PoolError>>;

fn start(pool: &HttpPool, method: Method, owner: Option<OwnerTag>, stop: Cancel) -> Exchange {
    let pool = pool.clone();
    tokio::spawn(async move {
        pool.request(&target(), owner, &request(method), &stop)
            .await
    })
}

fn get(pool: &HttpPool) -> Exchange {
    start(pool, Method::GET, None, Cancel::new())
}

async fn read_request(peer: &mut DuplexStream, method: Method) {
    bounded(async {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(peer.read_u8().await.unwrap());
            assert!(head.len() < 4096);
        }
        assert!(head.starts_with(format!("{method} /asset HTTP/1.1\r\n").as_bytes()));
        if method != Method::GET {
            let mut body = [0; 4];
            peer.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"data");
        }
    })
    .await
}

async fn accept(peers: &mut Peers) -> DuplexStream {
    let mut peer = bounded(peers.recv()).await.unwrap();
    read_request(&mut peer, Method::GET).await;
    peer
}

async fn closed(peer: &mut DuplexStream) {
    assert_eq!(
        bounded(peer.read(&mut [0])).await.unwrap(),
        0,
        "expected EOF, no request"
    );
}

async fn finish(peer: &mut DuplexStream, exchange: Exchange) {
    peer.write_all(OK).await.unwrap();
    let resp = bounded(exchange).await.unwrap().unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(bounded(resp.body.collect()).await.unwrap().to_bytes(), "ok");
}

async fn warm(pool: &HttpPool, peers: &mut Peers) -> DuplexStream {
    let exchange = get(pool);
    let mut peer = accept(peers).await;
    finish(&mut peer, exchange).await;
    assert_eq!(pool.node_stats(&target(), None).idle, 1);
    peer
}

#[tokio::test(start_paused = true)]
async fn busy_grace_then_two_live_third_waits_and_only_one_returns_idle() {
    let (pool, mut peers) = pool();
    let first = get(&pool);
    let mut a = accept(&mut peers).await;
    let second = get(&pool);
    until(|| pool.node_stats(&target(), None).waiters == 1).await;
    advance(Duration::from_millis(249)).await;
    tokio::task::yield_now().await;
    assert_eq!(pool.dials(), 1);
    advance(Duration::from_millis(2)).await;
    let mut b = timeout(Duration::from_millis(5), accept(&mut peers))
        .await
        .unwrap();
    let third = get(&pool);
    until(|| pool.node_stats(&target(), None).waiters == 1).await;
    advance(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    let stats = pool.node_stats(&target(), None);
    assert_eq!((stats.live, stats.waiters, pool.dials()), (2, 1, 2));
    assert!(!third.is_finished());
    finish(&mut a, first).await;
    read_request(&mut a, Method::GET).await;
    finish(&mut a, third).await;
    finish(&mut b, second).await;
    closed(&mut b).await;
    until(|| pool.node_stats(&target(), None).live == 1).await;
    assert_eq!(pool.node_stats(&target(), None).idle, 1);
    assert_eq!(pool.dials(), 2);
}

#[tokio::test]
async fn sequential_requests_reuse_one_session() {
    let (pool, mut peers) = pool();
    let mut peer = warm(&pool, &mut peers).await;
    for _ in 0..3 {
        let next = get(&pool);
        read_request(&mut peer, Method::GET).await;
        finish(&mut peer, next).await;
    }
    assert_eq!(pool.dials(), 1);
}

struct ManualClock(Mutex<ClockReading>);
impl SvcClock for ManualClock {
    fn now(&self) -> ClockReading {
        *self.0.lock().unwrap()
    }
}

#[tokio::test]
async fn idle_age_by_either_clock_and_sleep_gap_independently_force_redial() {
    let reading = |mono, wall| ClockReading {
        mono: Duration::from_secs(mono),
        wall: Duration::from_secs(wall),
    };
    for (mono, wall, expires) in [
        (27, 29, false),
        (30, 29, true),
        (29, 30, true),
        (1, 4, true),
    ] {
        let clock = Arc::new(ManualClock(Mutex::new(reading(0, 0))));
        let (pool, mut peers) = setup(
            PoolConfig {
                clock: clock.clone(),
                ..Default::default()
            },
            None,
        );
        let mut old = warm(&pool, &mut peers).await;
        *clock.0.lock().unwrap() = reading(mono, wall);
        let next = get(&pool);
        if expires {
            closed(&mut old).await;
            finish(&mut accept(&mut peers).await, next).await;
            assert_eq!(pool.dials(), 2);
        } else {
            read_request(&mut old, Method::GET).await;
            finish(&mut old, next).await;
            assert_eq!(pool.dials(), 1);
        }
    }
}

#[tokio::test]
async fn one_failed_dial_answers_all_waiters() {
    let fail = Cancel::new();
    let gate = fail.clone();
    let error = PoolError::Dial {
        code: Some(4404),
        message: "offline".into(),
    };
    let failure = error.clone();
    let dialer = Dialer(move |_| {
        let gate = gate.clone();
        let error = failure.clone();
        async move {
            gate.canceled().await;
            Err(error)
        }
    });
    let pool = HttpPool::new(Arc::new(dialer), PoolConfig::default(), None);
    let waiting = [get(&pool), get(&pool), get(&pool)];
    until(|| pool.node_stats(&target(), None).waiters == 3).await;
    fail.cancel();
    for waiter in waiting {
        assert_eq!(bounded(waiter).await.unwrap().unwrap_err(), error);
    }
    assert_eq!(pool.dials(), 1);
    assert_eq!(pool.keys(), 0);
}

#[tokio::test]
async fn evict_closes_idle_and_discards_a_successful_late_dial() {
    let (tx, mut peers) = mpsc::unbounded_channel();
    let resume = Cancel::new();
    let gate = resume.clone();
    let dialer = Dialer(move |fence: DialFence| {
        let io = open(&tx);
        let gate = gate.clone();
        async move {
            if !gate.is_canceled() {
                gate.canceled().await;
                assert!(fence.is_canceled());
            }
            Ok(Box::new(io) as Box<dyn PoolIo>)
        }
    });
    let pool = HttpPool::new(Arc::new(dialer), PoolConfig::default(), None);
    let exchange = get(&pool);
    let mut stale = bounded(peers.recv()).await.unwrap();
    assert_eq!(pool.evict(), 0);
    resume.cancel();
    closed(&mut stale).await;
    let mut current = accept(&mut peers).await;
    finish(&mut current, exchange).await;
    assert_eq!(pool.dials(), 2);
    assert_eq!(pool.evict(), 1);
    closed(&mut current).await;
    until(|| pool.keys() == 0).await;
}

#[tokio::test]
async fn reused_get_retries_once_on_eof_before_response() {
    let (pool, mut peers) = pool();
    let mut old = warm(&pool, &mut peers).await;
    let next = get(&pool);
    read_request(&mut old, Method::GET).await;
    drop(old);
    finish(&mut accept(&mut peers).await, next).await;
    assert_eq!(pool.dials(), 2);
}

#[tokio::test]
async fn no_retry_after_upload_write_response_byte_or_cancellation() {
    for (method, cancel) in [
        (Method::POST, false),
        (Method::PUT, false),
        (Method::GET, false),
        (Method::GET, true),
    ] {
        let (pool, mut peers) = pool();
        let mut old = warm(&pool, &mut peers).await;
        let stop = Cancel::new();
        let next = start(&pool, method.clone(), None, stop.clone());
        read_request(&mut old, method.clone()).await;
        if cancel {
            stop.cancel();
        } else if method == Method::GET {
            old.write_all(b"H").await.unwrap();
        }
        drop(old);
        let err = bounded(next).await.unwrap().unwrap_err();
        if cancel {
            assert_eq!(err, PoolError::Canceled);
        } else {
            assert!(matches!(err, PoolError::Http(_)), "{method}: {err}");
        }
        assert_eq!(pool.dials(), 1, "{method}");
    }
}

#[tokio::test]
async fn idle_unsolicited_response_is_discarded_before_next_get() {
    let (pool, mut peers) = pool();
    let mut old = warm(&pool, &mut peers).await;
    old.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nfake")
        .await
        .unwrap();
    let next = get(&pool);
    closed(&mut old).await;
    finish(&mut accept(&mut peers).await, next).await;
    assert_eq!(pool.dials(), 2);
}

#[tokio::test]
async fn idle_bytes_already_buffered_when_the_next_get_is_polled() {
    let (pool, mut peers) = pool();
    let mut old = warm(&pool, &mut peers).await;
    let target = target();
    let req = request(Method::GET);
    let stop = Cancel::new();
    // Don't give the connection driver a head start over the next request.
    old.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nfake")
        .await
        .unwrap();
    let next = pool.request(&target, None, &req, &stop);
    let serve = async {
        let mut fresh = accept(&mut peers).await;
        fresh.write_all(OK).await.unwrap();
    };
    let (resp, ()) = bounded(async { tokio::join!(biased; next, serve) }).await;
    let resp = resp.unwrap();
    assert_eq!(bounded(resp.body.collect()).await.unwrap().to_bytes(), "ok");
    assert_eq!(pool.dials(), 2);
}

#[tokio::test]
async fn canceled_at_handover_preserves_the_unused_session() {
    let (pool, mut peers) = pool();
    let mut peer = warm(&pool, &mut peers).await;
    let target = target();
    let req = request(Method::GET);
    // Both arms of the acquisition select are ready on the second poll. Exercise
    // both scheduler choices without racing another task for the receiver.
    for _ in 0..32 {
        let first = get(&pool);
        read_request(&mut peer, Method::GET).await;
        let stop = Cancel::new();
        let waiter = pool.request(&target, None, &req, &stop);
        tokio::pin!(waiter);
        assert!(poll!(&mut waiter).is_pending());
        assert_eq!(pool.node_stats(&target, None).waiters, 1);
        finish(&mut peer, first).await;
        assert_eq!(pool.node_stats(&target, None).waiters, 0);
        stop.cancel();
        assert_eq!(bounded(waiter).await.unwrap_err(), PoolError::Canceled);
        assert_eq!(
            pool.node_stats(&target, None).idle,
            1,
            "unused hand-over lost"
        );
    }
    let next = get(&pool);
    read_request(&mut peer, Method::GET).await;
    finish(&mut peer, next).await;
    assert_eq!(pool.dials(), 1);
}

#[tokio::test]
async fn commit_between_verify_and_confirm_stops_the_handshake_without_a_sweep() {
    let owners = OwnerRegistry::new();
    let tag = owners.tag("account", owners.generation("account")).unwrap();
    let verified = Cancel::new();
    let confirm = Cancel::new();
    let writes = Arc::new(AtomicUsize::new(0));
    let dialer = Dialer({
        let verified = verified.clone();
        let confirm = confirm.clone();
        let writes = writes.clone();
        move |fence: DialFence| {
            let verified = verified.clone();
            let confirm = confirm.clone();
            let writes = writes.clone();
            async move {
                assert!(!fence.is_canceled(), "connect");
                let (mut socket, _host) = duplex(16);
                verified.cancel();
                confirm.canceled().await;
                if !fence.is_canceled() {
                    socket.write_all(b"confirm").await.unwrap();
                    writes.fetch_add(1, Ordering::SeqCst);
                    return Ok(Box::new(socket) as Box<dyn PoolIo>);
                }
                assert!(fence.is_retired());
                Err(PoolError::Retired)
            }
        }
    });
    let pool = HttpPool::new(Arc::new(dialer), PoolConfig::default(), Some(&owners));
    let pending = start(&pool, Method::GET, Some(tag.clone()), Cancel::new());
    bounded(verified.canceled()).await;
    owners.commit_retirement("account");
    assert!(!tag.cancel().is_canceled(), "no sweep yet");
    confirm.cancel();
    assert_eq!(
        bounded(pending).await.unwrap().unwrap_err(),
        PoolError::Retired
    );
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    assert_eq!(pool.keys(), 0);
    let stale = start(&pool, Method::GET, Some(tag), Cancel::new());
    assert_eq!(
        bounded(stale).await.unwrap().unwrap_err(),
        PoolError::Retired
    );
    assert_eq!(pool.dials(), 1);
}

#[tokio::test]
async fn sweep_closes_only_the_old_generations_idle_session() {
    let owners = OwnerRegistry::new();
    let (pool, mut peers) = setup(PoolConfig::default(), Some(&owners));
    let owned = |generation| {
        start(
            &pool,
            Method::GET,
            Some(owners.tag("account", generation).unwrap()),
            Cancel::new(),
        )
    };
    let first = owned(owners.generation("account"));
    let mut old = accept(&mut peers).await;
    finish(&mut old, first).await;
    let generation = owners.commit_retirement("account");
    let current = owners.fence("account", generation).unwrap();
    let second = owned(generation);
    let mut new = accept(&mut peers).await;
    finish(&mut new, second).await;
    assert_eq!(pool.keys(), 2);
    owners.sweep("account", generation);
    closed(&mut old).await;
    until(|| pool.keys() == 1).await;
    assert_eq!(pool.node_stats(&target(), Some(&current)).idle, 1);
    let next = owned(generation);
    read_request(&mut new, Method::GET).await;
    finish(&mut new, next).await;
    assert_eq!(pool.dials(), 2);
}

// A real AsyncWrite shutdown that starts but cannot finish until released.
struct SlowClose {
    io: DuplexStream,
    closing: Cancel,
    release: BoxFuture<'static, ()>,
}

impl AsyncRead for SlowClose {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for SlowClose {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.closing.cancel();
        std::task::ready!(self.release.as_mut().poll(cx));
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[tokio::test(start_paused = true)]
async fn stalled_close_holds_its_slot_until_shutdown_completes() {
    let (tx, mut peers) = mpsc::unbounded_channel();
    let closing = Cancel::new();
    let release = Cancel::new();
    let dialer = Dialer({
        let closing = closing.clone();
        let release = release.clone();
        move |_| {
            let socket = SlowClose {
                io: open(&tx),
                closing: closing.clone(),
                release: release.canceled_owned(),
            };
            async move { Ok(Box::new(socket) as Box<dyn PoolIo>) }
        }
    });
    let pool = HttpPool::new(Arc::new(dialer), PoolConfig::default(), None);
    let first = get(&pool);
    let mut a = accept(&mut peers).await;
    let second = get(&pool);
    let mut b = accept(&mut peers).await;
    finish(&mut a, first).await;
    assert_eq!(pool.evict(), 1);
    bounded(closing.canceled()).await;
    let third = get(&pool);
    until(|| pool.node_stats(&target(), None).waiters == 1).await;
    advance(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    let stats = pool.node_stats(&target(), None);
    assert_eq!((stats.live, stats.waiters, pool.dials()), (2, 1, 2));
    release.cancel();
    closed(&mut a).await;
    finish(&mut accept(&mut peers).await, third).await;
    assert_eq!(pool.dials(), 3);
    finish(&mut b, second).await;
    closed(&mut b).await;
}

struct Sink(PathBuf);

impl Sink {
    fn new() -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("svc-sink-{:016x}", getrandom::u64().unwrap()));
        fs::create_dir_all(dir.parent().unwrap()).unwrap();
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn fetch(&self) -> FetchToSink {
        FetchToSink {
            method: Method::GET,
            path: "/asset".into(),
            headers_json: "{}".into(),
            sink_path: self.0.join("voice"),
            max_bytes: 0,
            timeout_ms: 5000,
            keep_partial: false,
            append_on_206: false,
        }
    }

    fn sidecar(&self) -> PathBuf {
        self.0.join("voice.etag")
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

async fn begin_fetch(
    f: &FetchToSink,
) -> (DuplexStream, JoinHandle<Result<FetchResult, PoolError>>) {
    let (pool, mut peers) = pool();
    let f = f.clone();
    let task = tokio::spawn(async move {
        pool.fetch_to_sink(&target(), None, &f, &Cancel::new())
            .await
    });
    (accept(&mut peers).await, task)
}

async fn fetch(f: &FetchToSink, response: &[u8]) -> Result<FetchResult, PoolError> {
    let (mut peer, task) = begin_fetch(f).await;
    peer.write_all(response).await.unwrap();
    drop(peer);
    bounded(task).await.unwrap()
}

#[tokio::test]
async fn sink_replaces_only_after_eof_and_preserves_old_file_on_overflow() {
    let dir = Sink::new();
    let mut f = dir.fetch();
    fs::write(&f.sink_path, b"old").unwrap();
    let (mut peer, task) = begin_fetch(&f).await;
    peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabc")
        .await
        .unwrap();
    until(|| {
        fs::read_dir(&dir.0).unwrap().any(|entry| {
            let file = entry.unwrap();
            file.file_name()
                .to_string_lossy()
                .starts_with(".pen-fetch-")
                && file.metadata().unwrap().len() == 3
        })
    })
    .await;
    assert_eq!(fs::read(&f.sink_path).unwrap(), b"old");
    peer.write_all(b"def").await.unwrap();
    assert_eq!(bounded(task).await.unwrap().unwrap().bytes_written, 6);
    assert_eq!(fs::read(&f.sink_path).unwrap(), b"abcdef");
    f.max_bytes = 1;
    assert!(matches!(fetch(&f, OK).await, Err(PoolError::TooLarge(_))));
    assert_eq!(fs::read(&f.sink_path).unwrap(), b"abcdef");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[tokio::test]
async fn non_success_body_is_written_up_to_64_kib() {
    let dir = Sink::new();
    let f = dir.fetch();
    let mut response = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 65537\r\n\r\n".to_vec();
    response.extend(vec![b'e'; 65537]);
    let result = fetch(&f, &response).await.unwrap();
    assert_eq!((result.status, result.bytes_written), (403, 65536));
    assert_eq!(fs::read(&f.sink_path).unwrap(), vec![b'e'; 65536]);
}

const PARTIAL: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"v1\"\r\n\r\nabc";
const RESUME: &[u8] = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nETag: \"v1\"\r\nContent-Range: bytes 3-5/6\r\n\r\ndef";

#[tokio::test]
async fn only_strong_validator_keeps_a_partial_and_matching_range_appends() {
    let dir = Sink::new();
    let mut f = dir.fetch();
    f.keep_partial = true;
    let weak = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: W/\"v1\"\r\n\r\nabc";
    assert!(matches!(fetch(&f, weak).await, Err(PoolError::Http(_))));
    assert!(!f.sink_path.exists() && !dir.sidecar().exists());
    assert!(matches!(fetch(&f, PARTIAL).await, Err(PoolError::Http(_))));
    assert_eq!(fs::read(&f.sink_path).unwrap(), b"abc");
    assert_eq!(fs::read(dir.sidecar()).unwrap(), b"\"v1\"");
    f.append_on_206 = true;
    f.headers_json = r#"{"Range":"bytes=3-","If-Range":"\"v1\""}"#.into();
    let result = fetch(&f, RESUME).await.unwrap();
    assert_eq!((result.status, result.bytes_written), (206, 3));
    assert_eq!(fs::read(&f.sink_path).unwrap(), b"abcdef");
}

#[tokio::test]
async fn resume_rejects_wrong_offset_or_total_overflow_and_discards_changed_validator() {
    let dir = Sink::new();
    let mut f = dir.fetch();
    f.append_on_206 = true;
    fs::write(&f.sink_path, b"abc").unwrap();
    fs::write(dir.sidecar(), b"\"v1\"").unwrap();
    let offset = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nETag: \"v1\"\r\nContent-Range: bytes 2-4/6\r\n\r\ncde";
    assert!(matches!(fetch(&f, offset).await, Err(PoolError::Resume(_))));
    assert_eq!(fs::read(&f.sink_path).unwrap(), b"abc");
    assert_eq!(fs::read(dir.sidecar()).unwrap(), b"\"v1\"");
    f.max_bytes = 5;
    assert!(matches!(
        fetch(&f, RESUME).await,
        Err(PoolError::TooLarge(_))
    ));
    assert_eq!(fs::read(&f.sink_path).unwrap(), b"abc");
    f.max_bytes = 0;
    fs::write(dir.sidecar(), b"\"v0\"").unwrap();
    assert!(matches!(fetch(&f, RESUME).await, Err(PoolError::Resume(_))));
    assert!(!f.sink_path.exists() && !dir.sidecar().exists());
}

#[tokio::test]
async fn malformed_content_range_unit_is_a_resume_error() {
    let dir = Sink::new();
    let mut f = dir.fetch();
    f.append_on_206 = true;
    fs::write(&f.sink_path, b"abc").unwrap();
    fs::write(dir.sidecar(), b"\"v1\"").unwrap();
    let response = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nETag: \"v1\"\r\nContent-Range: bytes\xff3-5/6\r\n\r\ndef";
    assert!(matches!(
        fetch(&f, response).await,
        Err(PoolError::Resume(_))
    ));
    assert_eq!(fs::read(&f.sink_path).unwrap(), b"abc");
}
