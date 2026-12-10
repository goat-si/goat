use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::DuplexStream;

use super::*;
use crate::state::LineageId;
use crate::transport::RaftRpc;

/// A request tagged with `n` (carried in the lineage, echoed back by the test server).
fn req(n: u64) -> RaftRequest {
    RaftRequest {
        lineage: LineageId {
            n,
            id: String::new(),
        },
        rpc: RaftRpc::PreVote(openraft::raft::VoteRequest::new(
            openraft::Vote::new(1, 1),
            None,
        )),
    }
}

fn tag(res: &RaftResponse) -> u64 {
    match res {
        RaftResponse::OtherLineage { current } => current.n,
        other => panic!("{other:?}"),
    }
}

/// Dials an in-process `serve_line`; its handler echoes the tag after `100 - n` ms, so later
/// calls are answered first.
#[derive(Default, Clone)]
struct Loopback {
    dials: Arc<AtomicUsize>,
    refuse: Arc<AtomicBool>,
    servers: Arc<Mutex<Vec<tokio::task::AbortHandle>>>,
}

impl Dialer for Loopback {
    type Stream = DuplexStream;
    async fn dial(&self, _: NodeId, _: &str) -> io::Result<DuplexStream> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        self.dials.fetch_add(1, Ordering::SeqCst);
        let (near, far) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(serve_line(far, |r: RaftRequest| async move {
            tokio::time::sleep(Duration::from_millis(100 - r.lineage.n)).await;
            RaftResponse::OtherLineage { current: r.lineage }
        }));
        self.servers.lock().unwrap().push(server.abort_handle());
        Ok(near)
    }
}

#[tokio::test]
async fn a_poisoned_lines_lock_does_not_prevent_a_new_call() {
    let transport = StreamTransport::new(Loopback::default());
    let _ = std::panic::catch_unwind(|| {
        let _guard = transport.lines.lock().unwrap();
        panic!("poison the lines lock");
    });
    let reply = transport.call(2, "studio", req(99)).await.expect("reply");
    assert_eq!(tag(&reply), 99);
}

#[tokio::test]
async fn concurrent_calls_share_one_line_and_get_their_own_replies() {
    let dialer = Loopback::default();
    let t = Arc::new(StreamTransport::new(dialer.clone()));
    let calls = (0..20u64).map(|n| {
        let t = t.clone();
        async move { t.call(2, "studio", req(n)).await }
    });
    let replies = futures_util::future::join_all(calls).await;
    for (n, r) in replies.iter().enumerate() {
        assert_eq!(tag(r.as_ref().expect("reply")), n as u64);
    }
    assert_eq!(dialer.dials.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_broken_line_fails_its_calls_and_the_next_call_dials_again() {
    let dialer = Loopback::default();
    let t = Arc::new(StreamTransport::new(dialer.clone()));
    let slow = tokio::spawn({
        let t = t.clone();
        async move { t.call(2, "studio", req(0)).await }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    dialer.servers.lock().unwrap()[0].abort();
    assert!(matches!(
        slow.await.expect("join"),
        Err(TransportError::Network(_))
    ));
    let again = t.call(2, "studio", req(99)).await.expect("redialled");
    assert_eq!(tag(&again), 99);
    assert_eq!(dialer.dials.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_refused_dial_is_unreachable() {
    let dialer = Loopback::default();
    dialer.refuse.store(true, Ordering::SeqCst);
    let t = StreamTransport::new(dialer);
    assert!(matches!(
        t.call(2, "studio", req(1)).await,
        Err(TransportError::Unreachable(_))
    ));
}

#[tokio::test]
async fn an_oversized_frame_is_refused_before_reading_it() {
    let (mut a, mut b) = tokio::io::duplex(64);
    a.write_u32(MAX_FRAME as u32 + 1).await.expect("write");
    let err = read_frame(&mut b).await.expect_err("refused");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn the_server_finishes_answers_after_the_peer_stops_sending() {
    let (near, far) = tokio::io::duplex(1 << 16);
    let server = tokio::spawn(serve_line(far, |r: RaftRequest| async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        RaftResponse::OtherLineage { current: r.lineage }
    }));
    let (mut rd, mut wr) = tokio::io::split(near);
    write_frame(&mut wr, &Frame::req(7, req(3)))
        .await
        .expect("send");
    wr.shutdown().await.expect("half-close");
    match read_frame(&mut rd).await.expect("answer") {
        Frame {
            id, res: Some(res), ..
        } => assert_eq!((id, tag(&res)), (7, 3)),
        other => panic!("{other:?}"),
    }
    tokio::time::timeout(Duration::from_secs(1), server)
        .await
        .expect("server ends")
        .expect("join");
}

/// The first request arrived with the handshake (part of it in `rest`): the server reads
/// `rest` first and answers it.
#[tokio::test]
async fn a_request_split_across_the_handshake_rest_is_answered() {
    let body = serde_json::to_vec(&Frame::req(1, req(5))).expect("json");
    let mut bytes = (body.len() as u32).to_be_bytes().to_vec();
    bytes.extend_from_slice(&body);
    let (head, tail) = bytes.split_at(7);
    let (mut near, far) = tokio::io::duplex(1 << 16);
    let server = tokio::spawn(serve_line(
        Prefixed::new(head.to_vec(), far),
        |r: RaftRequest| async move { RaftResponse::OtherLineage { current: r.lineage } },
    ));
    near.write_all(tail).await.expect("rest of the frame");
    match read_frame(&mut near).await.expect("answer") {
        Frame {
            id, res: Some(res), ..
        } => assert_eq!((id, tag(&res)), (1, 5)),
        other => panic!("{other:?}"),
    }
    drop(near);
    tokio::time::timeout(Duration::from_secs(1), server)
        .await
        .expect("server ends")
        .expect("join");
}

/// A line that leaves a request unanswered past the stall limit, with nothing else heard, is
/// closed: the call fails and the next one dials a new line.
#[tokio::test]
async fn a_stalled_line_is_closed_and_redialled() {
    let dialer = Loopback::default();
    let t = StreamTransport::with_stall(dialer.clone(), Duration::from_millis(30));
    // Answered after 100 ms: past the 30 ms stall.
    assert!(matches!(
        t.call(2, "studio", req(0)).await,
        Err(TransportError::Network(_))
    ));
    // Answered after 1 ms: within it, on a new line.
    assert_eq!(
        tag(&t.call(2, "studio", req(99)).await.expect("redialled")),
        99
    );
    assert_eq!(dialer.dials.load(Ordering::SeqCst), 2);
}

/// Never answers.
#[derive(Default, Clone)]
struct Silent {
    dials: Arc<AtomicUsize>,
}

impl Dialer for Silent {
    type Stream = DuplexStream;
    async fn dial(&self, _: NodeId, _: &str) -> io::Result<DuplexStream> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        let (near, far) = tokio::io::duplex(1 << 16);
        tokio::spawn(serve_line(far, |_: RaftRequest| std::future::pending()));
        Ok(near)
    }
}

/// A dead line keeps getting new requests faster than the stall limit (heartbeats openraft gives
/// up on): new requests do not restart the clock, so the line still closes and is redialled.
#[tokio::test]
async fn new_requests_on_a_dead_line_do_not_keep_it_open() {
    let dialer = Silent::default();
    let t = StreamTransport::with_stall(dialer.clone(), Duration::from_millis(60));
    let start = tokio::time::Instant::now();
    while dialer.dials.load(Ordering::SeqCst) < 2 {
        assert!(start.elapsed() < Duration::from_secs(2), "never redialled");
        let _ = tokio::time::timeout(Duration::from_millis(20), t.call(2, "studio", req(1))).await;
    }
}

/// A handler that panics leaves its request unanswered; the line keeps serving and still ends
/// when the peer leaves.
#[tokio::test]
async fn a_panicking_handler_does_not_stop_or_hang_the_line() {
    let (near, far) = tokio::io::duplex(1 << 16);
    let server = tokio::spawn(serve_line(far, |r: RaftRequest| async move {
        assert!(r.lineage.n != 0, "handler fails on request 0");
        RaftResponse::OtherLineage { current: r.lineage }
    }));
    let (mut rd, mut wr) = tokio::io::split(near);
    write_frame(&mut wr, &Frame::req(1, req(0)))
        .await
        .expect("send");
    write_frame(&mut wr, &Frame::req(2, req(4)))
        .await
        .expect("send");
    match read_frame(&mut rd).await.expect("answer") {
        Frame {
            id, res: Some(res), ..
        } => assert_eq!((id, tag(&res)), (2, 4)),
        other => panic!("{other:?}"),
    }
    wr.shutdown().await.expect("half-close");
    tokio::time::timeout(Duration::from_secs(1), server)
        .await
        .expect("server ends")
        .expect("join");
}

#[test]
fn a_vote_names_its_candidate_as_sender() {
    let r = RaftRequest {
        lineage: LineageId::first(),
        rpc: RaftRpc::Vote(openraft::raft::VoteRequest::new(
            openraft::Vote::new(3, 7),
            None,
        )),
    };
    assert_eq!(r.sender(), 7);
}

/// The far end is never read: writes stop moving once the pipe is full.
#[derive(Default, Clone)]
struct Blackhole {
    dials: Arc<AtomicUsize>,
    kept: Arc<Mutex<Vec<DuplexStream>>>,
}

impl Dialer for Blackhole {
    type Stream = DuplexStream;
    async fn dial(&self, _: NodeId, _: &str) -> io::Result<DuplexStream> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        let (near, far) = tokio::io::duplex(1024);
        self.kept.lock().unwrap().push(far);
        Ok(near)
    }
}

/// A large frame going out on a path that stopped moving fails its call and closes the line,
/// so the next call dials again (the stall check alone runs only between writes).
#[tokio::test]
async fn a_write_that_stops_moving_closes_the_line() {
    let dialer = Blackhole::default();
    let t = StreamTransport::with_stall(dialer.clone(), Duration::from_millis(50));
    let big = RaftRequest {
        lineage: LineageId {
            n: 1,
            id: "x".repeat(200_000),
        },
        ..req(1)
    };
    let r = tokio::time::timeout(Duration::from_secs(2), t.call(2, "studio", big)).await;
    assert!(matches!(r, Ok(Err(TransportError::Network(_)))), "{r:?}");
    let _ = tokio::time::timeout(Duration::from_millis(100), t.call(2, "studio", req(1))).await;
    assert_eq!(dialer.dials.load(Ordering::SeqCst), 2);
}
