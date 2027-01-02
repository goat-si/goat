//! The host side of op service.dial against a stand-in node (a Unix socket in a scratch folder) and a stand-in
//! goat2-pen (a shell script that records every start): the stream runs through the socket with no process, and every
//! case where the node opened nothing falls back to the pipe.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_mesh::pen::{DirectClass, PenChannel, PenNode, PenPath, ServiceTarget, encode_key32};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{UnixListener, UnixStream};

use super::uds::{Limits, Outcome, try_open};
use super::*;

const ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

fn key() -> String {
    encode_key32(&[7u8; 32])
}

fn target() -> ServiceTarget {
    ServiceTarget {
        node_id: ID.into(),
        noise_pub: key(),
    }
}

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(channel: &str) -> Fixture {
        // Short: a Unix socket path is at most 104-108 bytes.
        let dir = std::env::temp_dir().join(format!("g2pd-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("channel"), format!("{channel}\n")).unwrap();
        Fixture { dir }
    }

    fn node(&self) -> PenNode {
        PenNode {
            dir: self.dir.clone(),
            channel: PenChannel::Release,
        }
    }

    /// A goat2-pen that appends a line to `spawns` for every start, then acts as an exact pipe that echoes.
    fn pen(&self) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let p = self.dir.join("pen");
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\necho start >> '{}/spawns'\nprintf 'pen-ready v1 %s %s\\npen-path v1 relay https://r.example\\n' \"$3\" \"$5\" >&2\nexec cat\n",
                self.dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn spawns(&self) -> usize {
        std::fs::read_to_string(self.dir.join("spawns"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What the stand-in node saw on its connections.
#[derive(Default)]
struct Seen {
    accepts: usize,
    requests: Vec<serde_json::Value>,
    /// The stream bytes the host framed, and how its last stream ended: Some(true) at a FIN frame, Some(false) at a
    /// socket end without one.
    data: Vec<u8>,
    fin: Option<bool>,
}

/// A node that answers every request with `answer` (plus `extra` in the same write); after a ready answer it echoes the
/// host's frames raw and half-closes the socket at the host's FIN.
fn node_answering(f: &Fixture, answer: &str, extra: &'static [u8]) -> Arc<Mutex<Seen>> {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let ln = UnixListener::bind(f.node().socket_path()).unwrap();
    let answer = answer.to_owned();
    let s = seen.clone();
    tokio::spawn(async move {
        while let Ok((c, _)) = ln.accept().await {
            s.lock().unwrap().accepts += 1;
            let (answer, s) = (answer.clone(), s.clone());
            tokio::spawn(async move { serve(c, &answer, extra, s).await });
        }
    });
    seen
}

async fn serve(c: UnixStream, answer: &str, extra: &[u8], seen: Arc<Mutex<Seen>>) {
    let mut r = BufReader::new(c);
    let mut line = String::new();
    if r.read_line(&mut line).await.unwrap_or(0) == 0 {
        return;
    }
    seen.lock()
        .unwrap()
        .requests
        .push(serde_json::from_str(&line).unwrap());
    let mut out = format!("{answer}\n").into_bytes();
    out.extend_from_slice(extra);
    if r.get_mut().write_all(&out).await.is_err() || !answer.contains("\"ready\"") {
        return;
    }
    loop {
        let mut hdr = [0u8; 4];
        if r.read_exact(&mut hdr).await.is_err() {
            seen.lock().unwrap().fin = Some(false);
            return;
        }
        let n = u32::from_be_bytes(hdr) as usize;
        if n == 0 {
            seen.lock().unwrap().fin = Some(true);
            let _ = r.get_mut().shutdown().await;
            return;
        }
        let mut b = vec![0u8; n];
        if r.read_exact(&mut b).await.is_err() {
            seen.lock().unwrap().fin = Some(false);
            return;
        }
        seen.lock().unwrap().data.extend_from_slice(&b);
        let _ = r.get_mut().write_all(&b).await;
    }
}

fn ready(path: &str) -> String {
    serde_json::json!({"t": "ready", "nodeId": ID, "noisePub": key(), "path": path}).to_string()
}

async fn open(f: &Fixture) -> Result<PenServiceStream, PenOpenError> {
    open_pen_service(&f.node(), &f.pen(), &target(), "goat2").await
}

async fn wait_until(what: &str, ok: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ok() {
        // discipline-allow: test-wall-clock bounded wait (10 s) for a state the stand-in node records; no deadline is under test
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        // discipline-allow: test-fixed-sleep bounded poll step of wait_until; no deadline is under test
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn the_node_carries_the_stream_with_no_pipe_and_a_fin_frame_half_closes() {
    let f = Fixture::new("release");
    let seen = node_answering(&f, &ready("pen-path v1 direct lan"), b"");
    let mut s = open(&f).await.unwrap();
    assert!(!s.is_pipe());
    assert_eq!(*s.path().borrow(), Some(PenPath::Direct(DirectClass::Lan)));
    s.write_all(b"hel").await.unwrap();
    s.write_all(b"lo").await.unwrap();
    s.shutdown().await.unwrap();
    let mut back = Vec::new();
    s.read_to_end(&mut back).await.unwrap();
    assert_eq!(back, b"hello");
    assert_eq!(seen.lock().unwrap().fin, Some(true));
    assert_eq!(
        seen.lock().unwrap().requests,
        vec![
            serde_json::json!({"op": "service.dial", "nodeId": ID, "noisePub": key(), "name": "goat2"})
        ]
    );
    assert_eq!(f.spawns(), 0, "a goat2-pen pipe was started");
}

#[tokio::test]
async fn a_write_larger_than_a_frame_arrives_whole_in_order() {
    let f = Fixture::new("release");
    let seen = node_answering(&f, &ready("pen-path v1 relay https://r.example"), b"");
    let s = open(&f).await.unwrap();
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let (mut rd, mut wr) = tokio::io::split(s);
    let n = big.len();
    let read = tokio::spawn(async move {
        let mut back = Vec::with_capacity(n);
        rd.read_to_end(&mut back).await.unwrap();
        back
    });
    wr.write_all(&big).await.unwrap();
    wr.shutdown().await.unwrap();
    assert_eq!(read.await.unwrap(), big);
    assert_eq!(seen.lock().unwrap().data, big);
    assert_eq!(seen.lock().unwrap().fin, Some(true));
}

#[tokio::test]
async fn bytes_behind_the_answer_line_are_the_first_stream_bytes() {
    let f = Fixture::new("release");
    node_answering(&f, &ready("pen-path v1 relay"), b"early");
    let mut s = open(&f).await.unwrap();
    assert_eq!(*s.path().borrow(), Some(PenPath::Relay(None)));
    let mut b = [0u8; 5];
    s.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"early");
}

#[tokio::test]
async fn dropping_the_stream_without_shutdown_is_an_abort_for_the_node() {
    let f = Fixture::new("release");
    let seen = node_answering(&f, &ready("pen-path v1 direct lan"), b"");
    let mut s = open(&f).await.unwrap();
    s.write_all(b"x").await.unwrap();
    s.flush().await.unwrap();
    wait_until("the node never got the byte", || {
        seen.lock().unwrap().data == b"x"
    })
    .await;
    drop(s);
    wait_until("the node never saw the socket end", || {
        seen.lock().unwrap().fin.is_some()
    })
    .await;
    assert_eq!(seen.lock().unwrap().fin, Some(false));
}

#[tokio::test]
async fn an_older_node_that_does_not_know_the_op_falls_back_to_the_pipe() {
    let f = Fixture::new("release");
    let seen = node_answering(&f, r#"{"error":"unknown op \"service.dial\""}"#, b"");
    let mut s = open(&f).await.unwrap();
    assert!(s.is_pipe());
    s.write_all(b"ping").await.unwrap();
    s.shutdown().await.unwrap();
    let mut back = Vec::new();
    s.read_to_end(&mut back).await.unwrap();
    assert_eq!(back, b"ping");
    assert_eq!(f.spawns(), 1);
    assert_eq!(seen.lock().unwrap().accepts, 1);
}

#[tokio::test]
async fn no_node_running_and_full_stream_slots_fall_back_to_the_pipe() {
    let f = Fixture::new("release");
    let s = open(&f).await.unwrap();
    assert!(s.is_pipe(), "no socket: the pipe");
    drop(s);
    node_answering(
        &f,
        r#"{"t":"busy","error":"too many service streams"}"#,
        b"",
    );
    let s = open(&f).await.unwrap();
    assert!(s.is_pipe(), "busy: the pipe");
    assert_eq!(f.spawns(), 2);
}

#[tokio::test]
async fn a_node_that_hangs_up_before_answering_falls_back_to_the_pipe() {
    let f = Fixture::new("release");
    let ln = UnixListener::bind(f.node().socket_path()).unwrap();
    tokio::spawn(async move {
        while let Ok((c, _)) = ln.accept().await {
            drop(c);
        }
    });
    let s = open(&f).await.unwrap();
    assert!(s.is_pipe());
    assert_eq!(f.spawns(), 1);
}

#[tokio::test]
async fn a_failed_or_refused_dial_ends_without_a_pipe() {
    for answer in [
        r#"{"t":"failed","error":"a is offline"}"#,
        r#"{"t":"refused","error":"node is not a member"}"#,
    ] {
        let f = Fixture::new("release");
        node_answering(&f, answer, b"");
        match open(&f).await {
            Err(PenOpenError::Dial(e)) => assert!(!e.is_empty()),
            Err(e) => panic!("{answer}: {e}"),
            Ok(_) => panic!("{answer}: a stream opened"),
        }
        assert_eq!(f.spawns(), 0, "{answer}: a pipe was started");
    }
}

#[tokio::test]
async fn an_answer_for_another_member_or_a_malformed_one_fails_closed() {
    let other = serde_json::json!({"t": "ready", "nodeId": ID, "noisePub": encode_key32(&[8u8; 32]), "path": "pen-path v1 direct lan"}).to_string();
    for (answer, want_identity) in [
        (other.as_str(), true),
        ("not json", false),
        (r#"{"t":"later"}"#, false),
    ] {
        let f = Fixture::new("release");
        node_answering(&f, answer, b"");
        match open(&f).await {
            Err(PenOpenError::Identity) => assert!(want_identity, "{answer}"),
            Err(PenOpenError::Answer) => assert!(!want_identity, "{answer}"),
            Err(e) => panic!("{answer}: {e}"),
            Ok(_) => panic!("{answer}: a stream opened"),
        }
        assert_eq!(f.spawns(), 0, "{answer}: a pipe was started");
    }
}

#[tokio::test]
async fn a_folder_of_the_other_channel_is_never_connected_to() {
    let f = Fixture::new("dev");
    let seen = node_answering(&f, &ready("pen-path v1 direct lan"), b"");
    // The pipe checks the channel too and refuses before it starts.
    assert!(matches!(open(&f).await, Err(PenOpenError::Pipe(_))));
    assert_eq!(seen.lock().unwrap().accepts, 0);
    assert_eq!(f.spawns(), 0);
}

#[tokio::test]
async fn no_answer_within_the_deadline_fails_without_a_pipe() {
    let f = Fixture::new("release");
    let ln = UnixListener::bind(f.node().socket_path()).unwrap();
    let (got, mut request) = tokio::sync::mpsc::channel::<()>(1);
    tokio::spawn(async move {
        let (c, _) = ln.accept().await.unwrap();
        let mut r = BufReader::new(c);
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        got.send(()).await.unwrap();
        // Holds the connection open and never answers.
        std::future::pending::<()>().await;
        drop(r);
    });
    let limits = Limits {
        connect: Duration::from_secs(2),
        answer: Duration::from_millis(300),
    };
    let node = f.node();
    let open = tokio::spawn(async move { try_open(&node, &target(), "goat2", limits).await });
    request.recv().await.unwrap();
    assert!(matches!(
        open.await.unwrap(),
        Outcome::Failed(PenOpenError::Deadline)
    ));
}

#[test]
fn the_pipes_relay_override_keeps_the_pipe() {
    let set = |v: &'static str| move |k: &str| (k == "GOAT2_PEN_RELAYS").then(|| v.to_owned());
    assert!(relays_pinned(PenChannel::Release, set("https://r.example")));
    assert!(!relays_pinned(PenChannel::Release, set("  ")));
    assert!(!relays_pinned(PenChannel::Dev, set("https://r.example")));
    assert_eq!(relays_env(PenChannel::Dev), "GOAT2_DEV_PEN_RELAYS");
}

#[tokio::test]
async fn a_cancelled_write_takes_nothing_and_written_bytes_arrive_without_a_flush() {
    use futures_util::FutureExt as _;
    let (near, mut far) = UnixStream::pair().unwrap();
    let mut s = super::uds::UdsStream::from_socket(near);
    // Writes until the stream holds all it may (a write stays pending); the writer task does not run in between.
    let mut sent = Vec::new();
    for i in 0u8.. {
        let chunk = vec![i; 50_000];
        match s.write(&chunk).now_or_never() {
            Some(Ok(n)) => sent.extend_from_slice(&chunk[..n]),
            Some(Err(e)) => panic!("{e}"),
            // This write is cancelled: none of its bytes may reach the node.
            None => break,
        }
    }
    assert!(!sent.is_empty());
    // No flush: the stream's writer task delivers every reported byte, in whole frames, and nothing else.
    let mut got = Vec::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut payload = Vec::new();
    while payload.len() < sent.len() {
        let n = tokio::time::timeout(Duration::from_secs(10), far.read(&mut buf))
            .await
            .expect("written bytes never arrived")
            .unwrap();
        assert!(n > 0);
        got.extend_from_slice(&buf[..n]);
        payload.clear();
        let mut i = 0;
        while i + 4 <= got.len() {
            let len = u32::from_be_bytes(got[i..i + 4].try_into().unwrap()) as usize;
            let have = len.min(got.len() - i - 4);
            payload.extend_from_slice(&got[i + 4..i + 4 + have]);
            i += 4 + have;
        }
    }
    assert_eq!(payload, sent);
}

#[tokio::test]
async fn a_short_write_can_be_followed_by_shutdown_at_once() {
    let (near, mut far) = UnixStream::pair().unwrap();
    let mut s = super::uds::UdsStream::from_socket(near);
    let big: Vec<u8> = (0..1_000_000u32).map(|i| (i % 249) as u8).collect();
    let n = s.write(&big).await.unwrap();
    assert!(n > 0 && n < big.len(), "a write takes at most one frame");
    // shutdown waits for FIN to reach the socket. Drain the peer concurrently:
    // the maximum frame and both headers can exceed a Unix socket buffer.
    let mut got = vec![0; 4 + n + 4];
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(s.shutdown(), far.read_exact(&mut got))
    })
    .await
    .expect("no FIN frame")
    .unwrap();
    let len = u32::from_be_bytes(got[..4].try_into().unwrap()) as usize;
    assert_eq!(len, n);
    assert_eq!(&got[4..4 + n], &big[..n]);
    assert_eq!(
        &got[4 + n..],
        &[0, 0, 0, 0],
        "the FIN frame follows the short write"
    );
}

#[tokio::test]
async fn an_answer_cut_off_by_the_node_fails_without_a_pipe() {
    let f = Fixture::new("release");
    let ln = UnixListener::bind(f.node().socket_path()).unwrap();
    tokio::spawn(async move {
        while let Ok((c, _)) = ln.accept().await {
            let mut r = BufReader::new(c);
            let mut line = String::new();
            let _ = r.read_line(&mut line).await;
            let _ = r.get_mut().write_all(br#"{"t":"rea"#).await;
        }
    });
    assert!(matches!(open(&f).await, Err(PenOpenError::Answer)));
    assert_eq!(f.spawns(), 0);
}

#[test]
fn the_kill_switch_turns_service_dial_off() {
    let set = |v: &'static str| move |k: &str| (k == UDS_DIAL_ENV).then(|| v.to_owned());
    assert_eq!(UDS_DIAL_ENV, "GOAT2_PEN_UDS_DIAL");
    assert!(uds_dial_off(set("0")));
    assert!(uds_dial_off(set(" 0 ")));
    assert!(!uds_dial_off(set("1")));
    assert!(!uds_dial_off(set("")));
    assert!(!uds_dial_off(|_: &str| None));
}

async fn open_direct(f: &Fixture) -> Result<Option<PenServiceStream>, PenOpenError> {
    open_pen_service_direct(&f.node(), &target(), "goat2").await
}

/// PERF-P1-08: the direct-only open sends op service.dial.direct and carries the node's stream, with no pipe.
#[tokio::test]
async fn a_direct_open_sends_the_direct_op_and_carries_the_stream_without_a_pipe() {
    let f = Fixture::new("release");
    let _pen = f.pen();
    let seen = node_answering(&f, &ready("pen-path v1 direct tailscale"), b"");
    let mut s = open_direct(&f)
        .await
        .unwrap()
        .expect("the node opened a stream");
    assert!(!s.is_pipe());
    assert_eq!(
        *s.path().borrow(),
        Some(PenPath::Direct(DirectClass::Tailscale))
    );
    s.write_all(b"hi").await.unwrap();
    s.shutdown().await.unwrap();
    let mut back = Vec::new();
    s.read_to_end(&mut back).await.unwrap();
    assert_eq!(back, b"hi");
    assert_eq!(
        seen.lock().unwrap().requests,
        vec![
            serde_json::json!({"op": "service.dial.direct", "nodeId": ID, "noisePub": key(), "name": "goat2"})
        ]
    );
    assert_eq!(f.spawns(), 0, "a goat2-pen pipe was started");
}

/// A node older than v1.20 (unknown op), a busy node, or no node at all: no direct upgrade, and never the pipe, which
/// would race relays.
#[tokio::test]
async fn a_direct_open_the_node_cannot_make_is_none_and_never_starts_a_pipe() {
    for answer in [
        serde_json::json!({"error": "unknown op \"service.dial.direct\""}).to_string(),
        serde_json::json!({"t": "busy", "error": "too many service streams"}).to_string(),
    ] {
        let f = Fixture::new("release");
        let _pen = f.pen();
        let seen = node_answering(&f, &answer, b"");
        assert!(matches!(open_direct(&f).await, Ok(None)), "{answer}");
        assert_eq!(seen.lock().unwrap().accepts, 1);
        assert_eq!(f.spawns(), 0, "{answer}: a goat2-pen pipe was started");
    }
    let f = Fixture::new("release");
    let _pen = f.pen();
    assert!(
        matches!(open_direct(&f).await, Ok(None)),
        "no control socket"
    );
    assert_eq!(f.spawns(), 0);
}

/// A member without a direct address (no_direct_path) or a direct dial that failed ends the open, without a pipe.
#[tokio::test]
async fn a_failed_direct_open_is_an_error_without_a_pipe() {
    let f = Fixture::new("release");
    let _pen = f.pen();
    let answer = serde_json::json!({"t": "failed", "code": "no_direct_path", "error": "node publishes no direct address"}).to_string();
    let _seen = node_answering(&f, &answer, b"");
    assert!(matches!(open_direct(&f).await, Err(PenOpenError::Dial(_))));
    assert_eq!(f.spawns(), 0);
}

#[tokio::test]
async fn primary_relay_open_sends_relay_and_handles_no_better_path() {
    let f = Fixture::new("release");
    let seen = node_answering(&f, &ready("pen-path v1 relay https://primary.example"), b"");
    let stream =
        open_pen_service_primary(&f.node(), &target(), "goat2", "https://fallback.example")
            .await
            .unwrap()
            .unwrap();
    assert!(matches!(*stream.path().borrow(), Some(PenPath::Relay(_))));
    assert_eq!(
        seen.lock().unwrap().requests,
        vec![
            serde_json::json!({"op":"service.dial.primary", "nodeId":ID, "noisePub":key(), "name":"goat2", "relay":"https://fallback.example"})
        ]
    );
    for answer in [
        r#"{"t":"failed","code":"no_better_path","error":"already primary"}"#,
        r#"{"error":"unknown op service.dial.primary"}"#,
    ] {
        let f = Fixture::new("release");
        let _seen = node_answering(&f, answer, b"");
        assert!(matches!(
            open_pen_service_primary(&f.node(), &target(), "goat2", "https://fallback.example")
                .await,
            Ok(None)
        ));
    }
}

#[tokio::test]
async fn direct_open_diagnosed_preserves_structured_failure_reasons() {
    use goat2_mesh::pen::DirectFailureReason;
    for (answer, want) in [
        (
            r#"{"t":"failed","code":"no_direct_path","error":"no direct addr"}"#,
            DirectFailureReason::NoDirectAddress,
        ),
        (
            r#"{"t":"busy","error":"too many service streams"}"#,
            DirectFailureReason::NodeBusy,
        ),
        (
            r#"{"error":"unknown op \"service.dial.direct\""}"#,
            DirectFailureReason::UnsupportedOp,
        ),
        (
            r#"{"t":"failed","error":"connection refused"}"#,
            DirectFailureReason::DialFailed,
        ),
    ] {
        let f = Fixture::new("release");
        let _pen = f.pen();
        let _seen = node_answering(&f, answer, b"");
        let got = open_pen_service_direct_diagnosed(&f.node(), &target(), "goat2").await;
        assert_eq!(got.err(), Some(want), "answer={answer}");
        assert_eq!(f.spawns(), 0);
    }
    let f = Fixture::new("release");
    let _pen = f.pen();
    let got = open_pen_service_direct_diagnosed(&f.node(), &target(), "goat2").await;
    assert_eq!(got.err(), Some(DirectFailureReason::SocketUnavailable));
}
