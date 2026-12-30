//! P0-01.8 (GOAT 1 #3973): the ACP stdin writer and its send gate.
//!
//! The `agent-client-protocol` connection serializes every outgoing message and hands it to our
//! line sink in the order it was sent. A write that carries GOAT memory (a `session/new`, `load`
//! or `resume` with the session's instructions, a `session/prompt` with the preamble or recalled
//! memory) is registered here by its JSON-RPC id before it is published
//! ([GatedRequests::register]), so the gate rides with that frame: the sink recognises the line by
//! its id and hands it to the writer task as gated.
//!
//! The writer task owns the agent's stdin. Gated lines wait for their permit one at a time, in
//! their own order, while ungated lines (answers to the agent's requests, `session/cancel`, mode
//! and model writes) keep being written. The permit is taken right before the write and held
//! across the write and its flush only, never across a queue or a reply. A refused line is never
//! written ([Sent::Refused]); a line whose caller stopped waiting (its deadline passed or it was
//! dropped) is never written either, even once permitted. The library's `$/cancel_request` for a
//! gated request that was never written is dropped too: the agent never saw that id. Once the
//! writer begins a gated line the agent may read it, so a cancel for it goes out from then on.
//!
//! A permitted gated line is written before the next plain one (the acquiring branch is polled
//! first): tokio's `RwLock` hands a read permit to a queued waiter when the lock frees, so a
//! gated line whose permit was granted while plain lines were being drained would otherwise hold
//! the memory send fence across those writes.
//!
//! Order invariant: an ungated line queued after a gated one can be written before it. No ungated
//! line refers to an unwritten gated request: the turn id of a prompt is only handed out once its
//! prompt is written ([Sent::Written]), and session setup sends nothing else while it waits.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use goat2_engine_api::{SendGate, SendPermit, SendRefused};
use serde_json::Value;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

/// Sees each line right after its write and flush (tests).
pub(crate) type LineHook = Arc<dyn Fn(&str) + Send + Sync>;

/// What became of a gated request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sent {
    /// Written and flushed under a permit.
    Written,
    /// The gate refused it: nothing was written.
    Refused,
    /// Its caller withdrew it right before the write (the turn it starts is being stopped):
    /// nothing was written.
    Withdrawn,
    /// The write failed part way (the agent's stdin is gone): it may have reached the agent.
    WriteFailed,
}

pub(crate) struct Waiting {
    gate: Option<Arc<dyn SendGate>>,
    before_write: Option<Box<dyn FnOnce() -> bool + Send>>,
    /// Dropped without an answer when the line is never written (the connection closed).
    verdict: oneshot::Sender<Sent>,
}

/// Gated requests of one connection, by JSON-RPC id (the id as JSON text).
#[derive(Default)]
pub(crate) struct GatedRequests {
    inner: Mutex<Inner>,
}

/// Maximum unwritten gated request IDs retained for `$/cancel_request` suppression so refused
/// or dropped callers never leak memory unboundedly over a long connection.
const MAX_UNWRITTEN_IDS: usize = 256;

#[derive(Default)]
struct Inner {
    /// Registered and not yet seen by the sink.
    registered: HashMap<String, Waiting>,
    /// Gated requests not written (yet, or ever): a `$/cancel_request` for one is dropped.
    unwritten: HashSet<String>,
    /// Insertion order for bounding `unwritten`.
    unwritten_order: VecDeque<String>,
}

/// How the sink handles one outgoing line.
enum Line {
    Plain,
    Gated(String, Waiting),
    /// A `$/cancel_request` for a gated request the agent never received.
    Drop,
}

impl GatedRequests {
    /// Register the request `id` (its JSON) as gated by `gate`, before it is published. The
    /// receiver answers once the writer wrote or refused it; it errs when the line is never
    /// written for another reason (the connection closed). Dropping it means the caller stopped
    /// waiting: the line is then never written.
    pub(crate) fn register(&self, id: String, gate: Arc<dyn SendGate>) -> oneshot::Receiver<Sent> {
        self.register_before_write(id, Some(gate), None)
    }

    pub(crate) fn register_before_write(
        &self,
        id: String,
        gate: Option<Arc<dyn SendGate>>,
        before_write: Option<Box<dyn FnOnce() -> bool + Send>>,
    ) -> oneshot::Receiver<Sent> {
        let (verdict, rx) = oneshot::channel();
        let mut inner = self.lock();
        if inner.unwritten.insert(id.clone()) {
            inner.unwritten_order.push_back(id.clone());
            while inner.unwritten.len() > MAX_UNWRITTEN_IDS {
                let Some(pos) = inner
                    .unwritten_order
                    .iter()
                    .position(|cand| !inner.registered.contains_key(cand))
                else {
                    break;
                };
                if let Some(oldest) = inner.unwritten_order.remove(pos) {
                    inner.unwritten.remove(&oldest);
                }
            }
        }
        inner.registered.insert(
            id,
            Waiting {
                gate,
                before_write,
                verdict,
            },
        );
        rx
    }

    /// Forget a registered request that was never published (its publication failed).
    pub(crate) fn forget(&self, id: &str) {
        let mut inner = self.lock();
        inner.registered.remove(id);
        if inner.unwritten.remove(id) {
            inner.unwritten_order.retain(|x| x != id);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn classify(&self, line: &str) -> Line {
        let mut inner = self.lock();
        if inner.unwritten.is_empty() {
            return Line::Plain;
        }
        // Fast path: when no registered request is waiting to be matched, only a
        // `$/cancel_request` frame can match `unwritten` — skip full JSON DOM parsing of
        // arbitrary outgoing frames (e.g. multi-MiB base64 media prompts).
        if inner.registered.is_empty() && !line.contains("$/cancel_request") {
            return Line::Plain;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Line::Plain;
        };
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Line::Plain;
        };
        if method == "$/cancel_request" {
            if let Some(id) = message.pointer("/params/requestId").map(Value::to_string)
                && inner.unwritten.remove(&id)
            {
                inner.unwritten_order.retain(|x| x != &id);
                inner.registered.remove(&id);
                return Line::Drop;
            }
            return Line::Plain;
        }
        match message.get("id").map(Value::to_string) {
            Some(id) => match inner.registered.remove(&id) {
                Some(waiting) => Line::Gated(id, waiting),
                None => Line::Plain,
            },
            None => Line::Plain,
        }
    }

    /// The writer begins writing gated request `id`: from now on the agent may read it.
    fn writing(&self, id: &str) {
        let mut inner = self.lock();
        if inner.unwritten.remove(id) {
            inner.unwritten_order.retain(|x| x != id);
        }
    }
}

/// One line for the writer task.
pub(crate) enum Out {
    /// Written at once; `ack` gets the write's result.
    Plain {
        line: String,
        ack: oneshot::Sender<std::io::Result<()>>,
    },
    Gated {
        id: String,
        line: String,
        waiting: Waiting,
    },
}

/// The connection's line sink: ungated lines are written in order (the sink waits for each, so a
/// failed write ends the connection as before); a gated line is handed to the writer task and the
/// sink goes on.
pub(crate) fn sink(
    writer: mpsc::UnboundedSender<Out>,
    gated: Arc<GatedRequests>,
) -> impl futures::Sink<String, Error = std::io::Error> {
    futures::sink::unfold(
        (writer, gated),
        |(writer, gated), line: String| async move {
            let closed = || std::io::Error::from(std::io::ErrorKind::BrokenPipe);
            match gated.classify(&line) {
                Line::Drop => {}
                Line::Gated(id, waiting) => {
                    writer
                        .send(Out::Gated { id, line, waiting })
                        .map_err(|_| closed())?;
                }
                Line::Plain => {
                    let (ack, written) = oneshot::channel();
                    writer
                        .send(Out::Plain { line, ack })
                        .map_err(|_| closed())?;
                    written.await.map_err(|_| closed())??;
                }
            }
            Ok((writer, gated))
        },
    )
}

type Acquiring = BoxFuture<
    'static,
    (
        String,
        String,
        Waiting,
        Option<Result<Option<SendPermit>, SendRefused>>,
    ),
>;

/// The writer task: owns the agent's stdin until the sink is dropped (the connection ended) or a
/// write fails. Gated lines still waiting then are never written; their callers' verdicts are
/// dropped. Stdin is closed on the way out, so the agent reads EOF.
pub(crate) async fn write_lines<W: AsyncWrite + Unpin>(
    mut stdin: W,
    mut lines: mpsc::UnboundedReceiver<Out>,
    gated: Arc<GatedRequests>,
    hook: Option<LineHook>,
) {
    let mut waiting: VecDeque<(String, String, Waiting)> = VecDeque::new();
    let mut acquiring: Option<Acquiring> = None;
    loop {
        if acquiring.is_none()
            && let Some((id, line, mut next)) = waiting.pop_front()
        {
            acquiring = Some(Box::pin(async move {
                let gate = next.gate.clone();
                // A caller that stops waiting ends the wait: its line is never written.
                let permit = tokio::select! {
                    permit = async { match gate { Some(gate) => gate.acquire().await.map(Some), None => Ok(None) } } => Some(permit),
                    () = next.verdict.closed() => None,
                };
                (id, line, next, permit)
            }));
        }
        tokio::select! {
            biased;
            (id, line, mut next, permit) = async {
                match acquiring.as_mut() {
                    Some(acquire) => acquire.await,
                    None => std::future::pending().await,
                }
            } => {
                acquiring = None;
                match permit {
                    // The caller stopped waiting: never written.
                    None => {}
                    Some(Err(SendRefused)) => {
                        let _ = next.verdict.send(Sent::Refused);
                    }
                    Some(Ok(permit)) => {
                        // Forgotten as unwritten before the caller's check: a caller whose
                        // deadline passes after the check keeps its cancel, since the line is
                        // then written (the agent may read it from the first byte). A cancel for
                        // a line skipped here goes out for an id the agent never saw; the agent
                        // ignores it.
                        gated.writing(&id);
                        if next.verdict.is_closed() {
                            // Its deadline passed while it waited: never written.
                            drop(permit);
                            continue;
                        }
                        if next.before_write.take().is_some_and(|before_write| !before_write()) {
                            drop(permit);
                            let _ = next.verdict.send(Sent::Withdrawn);
                            continue;
                        }
                        let result = write_line(&mut stdin, &line).await;
                        if result.is_ok() && let Some(hook) = &hook {
                            hook(&line);
                        }
                        // Across the write and its flush only: the reply is awaited by the
                        // caller, never under the permit.
                        drop(permit);
                        if result.is_ok() {
                            let _ = next.verdict.send(Sent::Written);
                        } else {
                            let _ = next.verdict.send(Sent::WriteFailed);
                            break;
                        }
                    }
                }
            }
            out = lines.recv() => match out {
                Some(Out::Plain { line, ack }) => {
                    let result = write_line(&mut stdin, &line).await;
                    if result.is_ok() && let Some(hook) = &hook {
                        hook(&line);
                    }
                    let failed = result.is_err();
                    let _ = ack.send(result);
                    if failed {
                        break;
                    }
                }
                Some(Out::Gated { id, line, waiting: next }) => waiting.push_back((id, line, next)),
                None => break,
            },
        }
    }
    drop(acquiring);
    drop(waiting);
    let _ = stdin.shutdown().await;
}

async fn write_line<W: AsyncWrite + Unpin>(stdin: &mut W, line: &str) -> std::io::Result<()> {
    stdin.write_all(line.as_bytes()).await?;
    stdin.write_all(b"\n").await?;
    stdin.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::SinkExt;
    use tokio::io::AsyncBufReadExt;
    use tokio::sync::Semaphore;

    /// Gives a permit once `allow` has one; refuses when `refuse` is set.
    struct Gate {
        allow: Arc<Semaphore>,
        refuse: bool,
    }

    #[async_trait::async_trait]
    impl SendGate for Gate {
        async fn acquire(&self) -> Result<SendPermit, SendRefused> {
            if self.refuse {
                return Err(SendRefused);
            }
            self.allow.acquire().await.unwrap().forget();
            Ok(SendPermit::new(()))
        }
    }

    fn gate(allow: &Arc<Semaphore>, refuse: bool) -> Arc<dyn SendGate> {
        Arc::new(Gate {
            allow: Arc::clone(allow),
            refuse,
        })
    }

    fn request(id: &str, method: &str) -> String {
        serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {}}).to_string()
    }

    fn cancel(id: &str) -> String {
        serde_json::json!({"jsonrpc": "2.0", "method": "$/cancel_request", "params": {"requestId": id}})
            .to_string()
    }

    struct Pipe {
        sink: std::pin::Pin<Box<dyn futures::Sink<String, Error = std::io::Error> + Send>>,
        gated: Arc<GatedRequests>,
        read: tokio::io::Lines<tokio::io::BufReader<tokio::io::DuplexStream>>,
    }

    fn pipe() -> Pipe {
        let (stdin, agent) = tokio::io::duplex(1 << 16);
        let gated = Arc::new(GatedRequests::default());
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(write_lines(stdin, rx, Arc::clone(&gated), None));
        Pipe {
            sink: Box::pin(sink(tx, Arc::clone(&gated))),
            gated,
            read: tokio::io::BufReader::new(agent).lines(),
        }
    }

    impl Pipe {
        /// The connection ends: the sink (the writer's only sender) is dropped.
        fn end(self) -> tokio::io::Lines<tokio::io::BufReader<tokio::io::DuplexStream>> {
            drop(self.sink);
            self.read
        }
    }

    async fn read_line(
        read: &mut tokio::io::Lines<tokio::io::BufReader<tokio::io::DuplexStream>>,
    ) -> Option<String> {
        tokio::time::timeout(std::time::Duration::from_secs(10), read.next_line())
            .await
            .expect("a line or EOF in time")
            .unwrap()
    }

    async fn next_line(pipe: &mut Pipe) -> Option<String> {
        tokio::time::timeout(std::time::Duration::from_secs(10), pipe.read.next_line())
            .await
            .expect("a line or EOF in time")
            .unwrap()
    }

    #[tokio::test]
    async fn an_ungated_line_passes_a_gated_one_waiting_for_its_permit() {
        let mut pipe = pipe();
        let allow = Arc::new(Semaphore::new(0));
        let verdict = pipe.gated.register("\"g\"".into(), gate(&allow, false));
        pipe.sink
            .send(request("g", "session/prompt"))
            .await
            .unwrap();
        pipe.sink
            .send(request("u", "session/set_mode"))
            .await
            .unwrap();
        assert_eq!(
            next_line(&mut pipe).await.unwrap(),
            request("u", "session/set_mode")
        );
        allow.add_permits(1);
        assert_eq!(verdict.await, Ok(Sent::Written));
        assert_eq!(
            next_line(&mut pipe).await.unwrap(),
            request("g", "session/prompt")
        );
    }

    #[tokio::test]
    async fn a_permitted_line_whose_caller_stopped_waiting_is_never_written() {
        let mut pipe = pipe();
        let allow = Arc::new(Semaphore::new(0));
        let verdict = pipe.gated.register("\"g\"".into(), gate(&allow, false));
        pipe.sink.send(request("g", "session/new")).await.unwrap();
        // The caller's deadline: it stops waiting, and the library cancels the request.
        drop(verdict);
        allow.add_permits(1);
        pipe.sink.send(cancel("g")).await.unwrap();
        pipe.sink
            .send(request("u", "session/set_mode"))
            .await
            .unwrap();
        let mut read = pipe.end();
        let mut written = Vec::new();
        while let Some(line) = read_line(&mut read).await {
            written.push(line);
        }
        // The gated line is never written. Its cancel is dropped when the writer saw the caller
        // gone first; when the permit came first the id was already forgotten as unwritten
        // (review R1 P3) and the cancel goes out for an id the agent never saw, which it ignores.
        assert!(
            written
                .iter()
                .all(|line| *line == request("u", "session/set_mode") || *line == cancel("g")),
            "{written:?}"
        );
        assert!(
            written.contains(&request("u", "session/set_mode")),
            "{written:?}"
        );
    }

    /// The check right before the write runs once, with no gate as with one; a line it withdraws
    /// is never written and its caller learns it was withdrawn, not refused by a gate.
    #[tokio::test]
    async fn a_line_withdrawn_right_before_its_write_is_never_written() {
        for gated in [false, true] {
            let mut pipe = pipe();
            let allow = Arc::new(Semaphore::new(1));
            let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counted = Arc::clone(&checks);
            let verdict = pipe.gated.register_before_write(
                "\"g\"".into(),
                gated.then(|| gate(&allow, false)),
                Some(Box::new(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    false
                })),
            );
            pipe.sink
                .send(request("g", "session/prompt"))
                .await
                .unwrap();
            assert_eq!(verdict.await, Ok(Sent::Withdrawn), "gated: {gated}");
            assert_eq!(checks.load(std::sync::atomic::Ordering::SeqCst), 1);
            pipe.sink
                .send(request("u", "session/set_mode"))
                .await
                .unwrap();
            let mut read = pipe.end();
            assert_eq!(
                read_line(&mut read).await.unwrap(),
                request("u", "session/set_mode")
            );
            assert_eq!(read_line(&mut read).await, None);
        }
    }

    #[tokio::test]
    async fn a_refused_line_and_its_cancel_are_never_written() {
        let mut pipe = pipe();
        let allow = Arc::new(Semaphore::new(0));
        let verdict = pipe.gated.register("\"g\"".into(), gate(&allow, true));
        pipe.sink
            .send(request("g", "session/prompt"))
            .await
            .unwrap();
        assert_eq!(verdict.await, Ok(Sent::Refused));
        pipe.sink.send(cancel("g")).await.unwrap();
        // A cancel for a request the agent did receive still goes out.
        pipe.sink.send(cancel("other")).await.unwrap();
        let mut read = pipe.end();
        assert_eq!(read_line(&mut read).await.unwrap(), cancel("other"));
        assert_eq!(read_line(&mut read).await, None);
    }

    #[tokio::test]
    async fn closing_while_a_gated_line_waits_writes_nothing_and_closes_stdin() {
        let mut pipe = pipe();
        let allow = Arc::new(Semaphore::new(0));
        let verdict = pipe.gated.register("\"g\"".into(), gate(&allow, false));
        pipe.sink
            .send(request("g", "session/prompt"))
            .await
            .unwrap();
        let mut read = pipe.end();
        assert!(
            verdict.await.is_err(),
            "never written: the caller's verdict is dropped"
        );
        assert_eq!(read_line(&mut read).await, None);
    }

    /// Review R1 P3: once the writer begins a gated line the agent may read it, so a caller
    /// whose deadline passes mid-write keeps its `$/cancel_request` (the agent saw that id).
    #[tokio::test]
    async fn a_cancel_for_a_gated_line_already_being_written_goes_out() {
        use tokio::io::AsyncReadExt;
        // A pipe shorter than the line: its write is still under way while the agent reads
        // the first bytes.
        let (stdin, mut agent) = tokio::io::duplex(64);
        let gated = Arc::new(GatedRequests::default());
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(write_lines(stdin, rx, Arc::clone(&gated), None));
        let mut sink = Box::pin(sink(tx, Arc::clone(&gated)));
        let allow = Arc::new(Semaphore::new(1));
        let verdict = gated.register("\"g\"".into(), gate(&allow, false));
        let long = serde_json::json!({
            "jsonrpc": "2.0", "id": "g", "method": "session/prompt",
            "params": {"text": "x".repeat(4096)}
        })
        .to_string();
        sink.send(long).await.unwrap();
        let mut first = [0u8; 16];
        let read = tokio::time::timeout(std::time::Duration::from_secs(10), agent.read(&mut first))
            .await
            .expect("the writer began the gated line in time")
            .unwrap();
        assert!(read > 0, "the writer began the gated line");
        // The caller's deadline passes mid-write and the library cancels the request.
        drop(verdict);
        assert!(
            matches!(gated.classify(&cancel("g")), Line::Plain),
            "the agent is reading the request: its cancel must go out"
        );
    }

    #[test]
    fn unwritten_ids_are_bounded_and_plain_frames_bypass_json_parse_when_none_registered() {
        let gated = GatedRequests::default();
        let allow = Arc::new(Semaphore::new(0));
        // Happy path: writing clears both `unwritten` and `unwritten_order`.
        let _written = gated.register("\"ok\"".into(), gate(&allow, false));
        gated.lock().registered.remove("\"ok\"");
        gated.writing("\"ok\"");
        assert!(gated.lock().unwritten.is_empty());
        assert!(gated.lock().unwritten_order.is_empty());

        // Keep one registered entry at the front to ensure eviction skips registered IDs.
        let _front_registered = gated.register("\"pinned\"".into(), gate(&allow, false));
        for i in 0..(MAX_UNWRITTEN_IDS + 64) {
            let id = format!("\"req-{i}\"");
            let _rx = gated.register(id.clone(), gate(&allow, true));
            // Simulate request being dequeued from `registered` without being written.
            gated.lock().registered.remove(&id);
        }
        {
            let inner = gated.lock();
            assert!(
                inner.unwritten.len() <= MAX_UNWRITTEN_IDS,
                "unwritten set must stay bounded even with a pinned front entry"
            );
            assert_eq!(inner.unwritten_order.len(), inner.unwritten.len());
        }
        // Remove the pinned entry so `registered` is empty; non-cancel lines stay on fast path.
        gated.lock().registered.remove("\"pinned\"");
        assert!(matches!(
            gated.classify("not-even-json-payload"),
            Line::Plain
        ));
    }
}
