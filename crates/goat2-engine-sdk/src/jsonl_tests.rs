//! Unit tests for [super] (the shared JSONL connection).

use super::*;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, DuplexStream};
use tokio::sync::{RwLock, Semaphore};

/// `{"id": "...", "result": ...}` answers its request.
struct Answers;

impl Dialect for Answers {
    fn response(&self, record: &Value) -> Option<(String, Result<Value, RemoteError>)> {
        Some((
            record.get("id")?.as_str()?.to_owned(),
            Ok(record.get("result")?.clone()),
        ))
    }
}

/// A gate that never permits (a memory pause that does not end).
struct Closed;

#[async_trait::async_trait]
impl SendGate for Closed {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn bounded_calls_pass_a_gated_record_waiting_for_its_permit() {
    let (stdin, child_in) = tokio::io::duplex(1 << 16);
    let (mut child_out, stdout) = tokio::io::duplex(1 << 16);
    let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
    let gated = tokio::spawn({
        let connection = Arc::clone(&connection);
        async move {
            connection
                .call_gated(
                    "g".into(),
                    &json!({"id":"g"}),
                    Arc::new(Closed),
                    Duration::from_secs(30),
                )
                .await
        }
    });
    let bounded = tokio::spawn({
        let connection = Arc::clone(&connection);
        async move {
            connection
                .call_bounded("b".into(), &json!({"id":"b"}), Duration::from_secs(10))
                .await
        }
    });
    let mut lines = tokio::io::BufReader::new(child_in).lines();
    let first = lines.next_line().await.unwrap().unwrap();
    assert_eq!(first, r#"{"id":"b"}"#);
    child_out
        .write_all(br#"{"id":"b","result":1}"#)
        .await
        .unwrap();
    child_out.write_all(b"\n").await.unwrap();
    assert_eq!(bounded.await.unwrap(), Ok(json!(1)));
    gated.abort();
}

#[tokio::test]
async fn a_bounded_call_abandoned_before_its_write_is_never_written() {
    // A child that reads nothing: the first record fills the pipe and holds the writer.
    let (stdin, mut child_in) = tokio::io::duplex(64);
    let (_child_out, stdout) = tokio::io::duplex(1024);
    let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
    let big = json!({"id":"first","pad":"x".repeat(256)});
    let small = json!({"id":"second"});
    // join! polls in order: "first" is queued (synchronously, on its first poll) before "second".
    let (first, second) = tokio::join!(
        connection.call_bounded("first".into(), &big, Duration::from_millis(200)),
        connection.call_bounded("second".into(), &small, Duration::from_millis(200)),
    );
    assert!(matches!(second, Err(CallError::NotSent(_))), "{second:?}");
    assert!(matches!(first, Err(CallError::Timeout(_))), "{first:?}");
    // Now the child reads everything to EOF: only the first record was ever written.
    let closer = tokio::spawn({
        let connection = Arc::clone(&connection);
        async move { connection.close_input().await }
    });
    let mut seen = String::new();
    tokio::time::timeout(Duration::from_secs(5), child_in.read_to_string(&mut seen))
        .await
        .expect("the writer ends after the queue")
        .expect("readable");
    closer.await.unwrap();
    assert!(seen.contains(r#""first""#), "{seen}");
    assert!(!seen.contains(r#""second""#), "{seen}");
}

#[tokio::test]
async fn an_aborted_bounded_call_never_written_leaves_no_pending_entry() {
    let (stdin, _child_in) = tokio::io::duplex(64);
    let (_child_out, stdout) = tokio::io::duplex(1024);
    let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
    let big = json!({"id":"first","pad":"x".repeat(256)});
    let small = json!({"id":"second"});
    {
        let first = connection.call_bounded("first".into(), &big, Duration::from_secs(30));
        let second = connection.call_bounded("second".into(), &small, Duration::from_secs(30));
        tokio::pin!(first, second);
        // "first" alone first: it starts writing and blocks on the full pipe; then "second", which waits
        // behind it in the queue.
        let _ = tokio::time::timeout(Duration::from_millis(50), &mut first).await;
        let _ = tokio::time::timeout(Duration::from_millis(50), &mut second).await;
    }
    let pending: Vec<String> = connection.pending.lock().unwrap().keys().cloned().collect();
    assert_eq!(pending, ["first"], "the unwritten call left nothing behind");
}

#[tokio::test]
async fn a_late_answer_to_a_timed_out_bounded_call_is_taken_quietly() {
    let (stdin, child_in) = tokio::io::duplex(1 << 16);
    let (mut child_out, stdout) = tokio::io::duplex(1 << 16);
    let (connection, mut inbound) = Connection::start_io(stdin, stdout, Answers);
    let late = connection
        .call_bounded(
            "late".into(),
            &json!({"id":"late"}),
            Duration::from_millis(100),
        )
        .await;
    assert!(matches!(late, Err(CallError::Timeout(_))), "{late:?}");
    let mut lines = tokio::io::BufReader::new(child_in).lines();
    assert_eq!(
        lines.next_line().await.unwrap().unwrap(),
        r#"{"id":"late"}"#
    );
    child_out
        .write_all(br#"{"id":"late","result":1}"#)
        .await
        .unwrap();
    child_out
        .write_all(
            b"
",
        )
        .await
        .unwrap();
    child_out.write_all(br#"{"note":"after"}"#).await.unwrap();
    child_out
        .write_all(
            b"
",
        )
        .await
        .unwrap();
    // The late answer completed nothing visible; the next record is the first one handed on.
    match tokio::time::timeout(Duration::from_secs(5), inbound.recv())
        .await
        .unwrap()
    {
        Some(Inbound::Record(record)) => assert_eq!(record, json!({"note":"after"})),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn malformed_hook_reports_only_dropped_nonempty_records() {
    struct Reporting(mpsc::UnboundedSender<&'static str>);
    impl Dialect for Reporting {
        fn response(&self, _: &Value) -> Option<(String, Result<Value, RemoteError>)> {
            None
        }
        fn malformed(&self, reason: &'static str) {
            let _ = self.0.send(reason);
        }
    }
    let (stdin, _child_in) = tokio::io::duplex(64);
    let (mut child_out, stdout) = tokio::io::duplex(1024);
    let (tx, mut errors) = mpsc::unbounded_channel();
    let (_connection, mut inbound) = Connection::start_io(stdin, stdout, Reporting(tx));
    child_out
        .write_all(b"\n \t\r\nnope\n42\n{}\r\n")
        .await
        .unwrap();
    assert_eq!(errors.recv().await, Some("record is not JSON"));
    assert_eq!(errors.recv().await, Some("record is not an object"));
    assert!(matches!(inbound.recv().await, Some(Inbound::Record(_))));
    assert!(errors.try_recv().is_err());
}

/// Permits once `allow` has one; each permit holds a read guard of `fence` (the host's
/// memory send fence), so a pause (`fence.write()`) waits for it.
struct FenceGate {
    allow: Semaphore,
    fence: Arc<RwLock<()>>,
}

#[async_trait::async_trait]
impl SendGate for FenceGate {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        self.allow.acquire().await.expect("open").forget();
        Ok(SendPermit::new(Arc::clone(&self.fence).read_owned().await))
    }
}

fn gate(permits: usize) -> (Arc<FenceGate>, Arc<RwLock<()>>) {
    let fence = Arc::new(RwLock::new(()));
    let gate = Arc::new(FenceGate {
        allow: Semaphore::new(permits),
        fence: Arc::clone(&fence),
    });
    (gate, fence)
}

/// A connection whose child is this test: it reads what was written (`child_in`) and
/// answers on `child_out`.
fn connection(buffer: usize) -> (Arc<Connection>, DuplexStream, DuplexStream) {
    let (stdin, child_in) = tokio::io::duplex(buffer);
    let (child_out, stdout) = tokio::io::duplex(1 << 16);
    let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
    (connection, child_in, child_out)
}

async fn bounded<T>(what: &str, future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .unwrap_or_else(|_| panic!("timed out: {what}"))
}

/// A gated call whose deadline passes while it waits for its permit is never written, also
/// once the gate permits later; it answers NotSent (nothing reached the child).
#[tokio::test]
async fn a_gated_call_past_its_deadline_is_never_written() {
    let (connection, child_in, _child_out) = connection(1 << 16);
    let (gate, _fence) = gate(0);
    let answer = connection
        .call_gated(
            "g".into(),
            &json!({"id": "g", "method": "gated"}),
            Arc::clone(&gate) as Arc<dyn SendGate>,
            Duration::from_millis(50),
        )
        .await;
    assert!(matches!(answer, Err(CallError::NotSent(_))), "{answer:?}");
    gate.allow.add_permits(1);
    connection.send(&json!({"method": "plain"})).await.unwrap();
    connection.close_input().await;
    let mut lines = tokio::io::BufReader::new(child_in).lines();
    assert_eq!(
        bounded("the plain line", lines.next_line()).await.unwrap(),
        Some(json!({"method": "plain"}).to_string())
    );
    assert_eq!(
        bounded("EOF", lines.next_line()).await.unwrap(),
        None,
        "only the plain line was written"
    );
}

/// Turning memory off while a gated write is under way (the child reads it slowly) waits
/// for that write and its flush: the pause queues behind the permit and gets the fence only
/// once the whole record is written.
#[tokio::test]
async fn a_memory_pause_waits_for_a_slow_gated_write() {
    // A pipe much shorter than the record: the write waits for the child to read.
    let (connection, mut child_in, mut child_out) = connection(64);
    let (gate, fence) = gate(1);
    let record = json!({"id": "g", "method": "gated", "pad": "x".repeat(8192)});
    let call = tokio::spawn({
        let connection = Arc::clone(&connection);
        let gate = Arc::clone(&gate) as Arc<dyn SendGate>;
        let record = record.clone();
        async move {
            connection
                .call_gated("g".into(), &record, gate, Duration::from_secs(30))
                .await
        }
    });
    let mut first = [0u8; 16];
    let read = bounded("the gated write to begin", child_in.read(&mut first))
        .await
        .unwrap();
    assert!(read > 0);
    assert!(fence.try_read().is_ok(), "no pause yet");
    let pause = tokio::spawn({
        let fence = Arc::clone(&fence);
        async move { drop(fence.write_owned().await) }
    });
    // The pause queued: it holds the fence's free permits and waits for the write's one.
    bounded("the pause to queue", async {
        while fence.try_read().is_ok() {
            // discipline-allow: test-fixed-sleep moved unchanged from jsonl.rs; a bounded poll for a lock state, no child involved.
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert!(
        !pause.is_finished(),
        "the pause waits for the write under way"
    );
    // The child reads the rest: the write and its flush end, the permit goes, the pause runs.
    let mut rest = Vec::new();
    let mut reader = tokio::io::BufReader::new(child_in);
    bounded(
        "the rest of the record",
        reader.read_until(b'\n', &mut rest),
    )
    .await
    .unwrap();
    let mut whole = first[..read].to_vec();
    whole.extend_from_slice(&rest);
    assert_eq!(
        serde_json::from_slice::<Value>(&whole).unwrap(),
        record,
        "the whole record was written"
    );
    bounded("the pause after the write", pause).await.unwrap();
    child_out
        .write_all(b"{\"id\":\"g\",\"result\":true}\n")
        .await
        .unwrap();
    assert_eq!(
        bounded("the answer", call).await.unwrap(),
        Ok(Value::Bool(true))
    );
}

/// P0-01.8 review P3: a permit sent with a plain record ([Connection::send_with_permit]) is
/// held by the writer across that record's write and flush, also when its caller goes away
/// while the write is under way: a pause waits for the whole record.
#[tokio::test]
async fn a_permit_sent_with_a_record_is_held_across_its_whole_write() {
    let (connection, mut child_in, _child_out) = connection(64);
    let (gate, fence) = gate(1);
    let permit = gate.acquire().await.expect("permitted");
    let record = json!({"type": "prompt", "pad": "x".repeat(8192)});
    let caller = tokio::spawn({
        let connection = Arc::clone(&connection);
        let record = record.clone();
        async move { connection.send_with_permit(&record, permit).await }
    });
    let mut first = [0u8; 16];
    let read = bounded("the write to begin", child_in.read(&mut first))
        .await
        .unwrap();
    assert!(read > 0);
    // The caller goes away mid-write (its turn start was dropped).
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    assert!(
        fence.try_write().is_err(),
        "the permit stays with the write under way"
    );
    let mut rest = Vec::new();
    let mut reader = tokio::io::BufReader::new(child_in);
    bounded(
        "the rest of the record",
        reader.read_until(b'\n', &mut rest),
    )
    .await
    .unwrap();
    let mut whole = first[..read].to_vec();
    whole.extend_from_slice(&rest);
    assert_eq!(serde_json::from_slice::<Value>(&whole).unwrap(), record);
    bounded("the permit to go after the write", async {
        drop(fence.write().await);
    })
    .await;
}

/// P0-01.8 review P3: closing the input while a write is stuck (the child stopped reading
/// its stdin) gives up after a bound, so a stop goes on to the kill.
#[tokio::test(start_paused = true)]
async fn closing_the_input_gives_up_on_a_stuck_write() {
    let (connection, mut child_in, _child_out) = connection(64);
    let stuck = tokio::spawn({
        let connection = Arc::clone(&connection);
        async move {
            connection
                .send(&json!({"type": "prompt", "pad": "x".repeat(8192)}))
                .await
        }
    });
    // The write began; the child reads no more of it.
    let mut first = [0u8; 16];
    assert!(child_in.read(&mut first).await.unwrap() > 0);
    tokio::time::timeout(Duration::from_secs(60), connection.close_input())
        .await
        .expect("close_input is bounded");
    stuck.abort();
}

/// A gate that hands out its permit only once released.
struct Releasable(Arc<tokio::sync::Notify>);

#[async_trait::async_trait]
impl SendGate for Releasable {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        self.0.notified().await;
        Ok(SendPermit::new(()))
    }
}

#[tokio::test]
async fn a_cancel_while_the_call_is_not_polled_still_keeps_the_record_unwritten() {
    let (stdin, child_in) = tokio::io::duplex(1 << 16);
    let (_child_out, stdout) = tokio::io::duplex(1 << 16);
    let (connection, _inbound) = Connection::start_io(stdin, stdout, Answers);
    let release = Arc::new(tokio::sync::Notify::new());
    let gate: Arc<dyn SendGate> = Arc::new(Releasable(Arc::clone(&release)));
    let cancel = WriteCancel::new();
    let record = json!({"id":"held"});
    let call = connection.call_gated_until(
        "held".into(),
        &record,
        gate,
        Duration::from_secs(30),
        Some(&cancel),
    );
    tokio::pin!(call);
    // One poll queues the record; the writer waits at the gate.
    assert!(futures_poll_once(&mut call).await.is_none());
    // Cancel, then release the permit while the call is not polled: the writer must skip the record.
    cancel.cancel();
    release.notify_one();
    connection.send(&json!({"id":"after"})).await.unwrap();
    let mut lines = tokio::io::BufReader::new(child_in).lines();
    assert_eq!(
        lines.next_line().await.unwrap().unwrap(),
        r#"{"id":"after"}"#
    );
    let result = call.await;
    assert_eq!(
        result,
        Err(CallError::NotSent(CANCELLED_BEFORE_WRITE.to_string()))
    );
}

/// Poll a future once (None while pending).
async fn futures_poll_once<F: Future + Unpin>(future: &mut F) -> Option<F::Output> {
    std::future::poll_fn(|cx| match std::pin::Pin::new(&mut *future).poll(cx) {
        std::task::Poll::Ready(output) => std::task::Poll::Ready(Some(output)),
        std::task::Poll::Pending => std::task::Poll::Ready(None),
    })
    .await
}

#[tokio::test(start_paused = true)]
async fn size_retry_stalled_writer_closes_input_and_releases_permit() {
    let (conn, mut child_in, _child_out) = connection(8);
    let (gate, fence) = gate(1);
    let permit = gate.acquire().await.unwrap();
    let record = json!({"images":[{"data":"a".repeat(1024)}]});
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        conn.send_retry(&record, Some(permit), Duration::from_secs(1)),
    )
    .await
    .expect("bounded retry");
    assert!(matches!(result, Err(CallError::Timeout(_))));
    assert!(fence.try_write().is_ok());
    assert!(conn.send(&json!({"type":"next"})).await.is_err());
    let mut partial = Vec::new();
    child_in.read_to_end(&mut partial).await.unwrap();
    assert_eq!(partial.len(), 8);
}
