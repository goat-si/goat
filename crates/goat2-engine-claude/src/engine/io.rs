//! Claude CLI stdio: the bounded stdout line reader and the stdin writer task with its gated lines (P0-01.8).

use super::*;

/// Maximum single stdout JSONL line accepted from the Claude CLI (matching `goat2-engine-sdk`'s
/// `MAX_RECORD_BYTES`: tool output read bound plus 16 MiB envelope). Oversized lines are discarded
/// without OOM so the live session stays up.
pub(crate) const MAX_RECORD_BYTES: usize =
    goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES + 16 * 1024 * 1024;
pub(super) const READER_BUF_CAPACITY: usize = 64 * 1024;

/// LF-delimited bounded stdout reader using `fill_buf()` + lossy UTF-8 decoding.
/// Oversized lines are discarded without buffering past `max_line_bytes`, and invalid UTF-8 bytes
/// are replaced with U+FFFD so a single bad byte never tears down the live session.
pub(super) async fn read_bounded_lines<R, F, D>(
    stdout: R,
    max_line_bytes: usize,
    mut on_line: F,
    mut on_oversized: D,
) -> std::io::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    F: FnMut(&str),
    D: FnMut(usize),
{
    let mut reader = BufReader::with_capacity(READER_BUF_CAPACITY, stdout);
    let mut line: Vec<u8> = Vec::new();
    let mut dropping = false;
    let mut dropped_bytes: usize = 0;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if dropping {
                on_oversized(dropped_bytes);
            } else if !line.is_empty() {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                let text = String::from_utf8_lossy(&line);
                on_line(&text);
            }
            return Ok(());
        }
        let (chunk, newline) = match available.iter().position(|byte| *byte == b'\n') {
            Some(at) => (&available[..at], true),
            None => (available, false),
        };
        if dropping {
            dropped_bytes = dropped_bytes.saturating_add(chunk.len());
        } else if line.len().saturating_add(chunk.len()) > max_line_bytes {
            dropped_bytes = line.len().saturating_add(chunk.len());
            line.clear();
            line.shrink_to(0);
            dropping = true;
        } else {
            line.extend_from_slice(chunk);
        }
        let consumed = chunk.len() + usize::from(newline);
        reader.consume(consumed);
        if !newline {
            continue;
        }
        if dropping {
            on_oversized(dropped_bytes);
            dropping = false;
            dropped_bytes = 0;
        } else {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let text = String::from_utf8_lossy(&line);
            on_line(&text);
            line.clear();
            if line.capacity() > READER_BUF_CAPACITY {
                line.shrink_to(READER_BUF_CAPACITY);
            }
        }
    }
}

pub(super) struct Process {
    pub(super) child: ChildProcess,
    pub(super) generation: u64,
}

/// The stderr tail of one process generation and the signal that it is complete.
pub(super) type StderrSource = (
    u64,
    Arc<Mutex<StderrTail>>,
    tokio::sync::watch::Receiver<bool>,
);

/// How long an exit waits for Claude's last stderr lines before it is reported.
pub(super) const STDERR_DRAIN: Duration = Duration::from_millis(500);

/// A stdin line for the writer task.
pub(super) struct Outgoing {
    pub(super) line: String,
    /// For frames whose delivery matters: who to tell once it was written.
    pub(super) ack: Option<oneshot::Sender<Result<(), WriteError>>>,
    /// P0-01.8: a line that carries GOAT memory is written only under a permit of this gate.
    pub(super) gate: Option<Arc<dyn SendGate>>,
    /// The `initialize` request, the line a process started with `--await-initialize` needs first.
    pub(super) initialize: bool,
}

impl Outgoing {
    pub(super) fn new(
        frame: &Value,
        ack: Option<oneshot::Sender<Result<(), WriteError>>>,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Self {
        let subtype = frame.pointer("/request/subtype").and_then(Value::as_str);
        Self {
            line: frame.to_string(),
            ack,
            gate,
            initialize: subtype == Some("initialize"),
        }
    }
}

/// Why a line was not written.
pub(super) enum WriteError {
    /// Its gate refused it: nothing was written.
    Refused,
    /// The writer ended (the process is being replaced or stopped) before this gated line got
    /// its permit: nothing was written.
    Closed,
    /// The write failed: Claude stopped reading its input.
    Failed(String),
}

/// How a frame that needs delivery fared.
pub(super) enum Delivery {
    Written,
    NotRunning,
    /// Its [SendGate] refused it: nothing was written.
    Refused,
    Failed(String),
}

pub(super) type Acquiring =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<SendPermit, SendRefused>> + Send>>;

/// The writer task of one process generation: writes each line, a newline and a flush, in order.
/// Gated lines (P0-01.8) wait for their permit one at a time, in their own order, while ungated
/// lines keep being written (a control answer, an interrupt or a steer never waits for a memory
/// pause). A permitted line is written only if its caller still waits for it, under the permit,
/// which is dropped right after the flush and before the caller hears of it. A refused line is
/// never written. A line already being written finishes before the next one starts: a pipe takes
/// one line at a time.
///
/// Order: an ungated line queued after a gated one can be written before it. That is safe because
/// no ungated line refers to a turn whose user frame is unwritten: the host calls start_turn,
/// steer, interrupt and answer_request one at a time, and `stop_gate` keeps an interrupt and a
/// configuration change out of a turn start, so what passes a waiting line is the driver's own
/// answer to a control request Claude sent, a keep-alive or a control withdrawal.
///
/// With `initialize_first` (`--await-initialize`) every other line is held, in order, until
/// `initialize` is written: Claude exits on any other first line. A held line that is never written
/// answers Closed, as a gated one does.
///
/// Returns why a write failed (the process is then closed); None when every sender is gone (the
/// process is being replaced or stopped).
pub(super) async fn write_lines<W: AsyncWrite + Unpin>(
    mut stdin: W,
    mut rx: mpsc::UnboundedReceiver<Outgoing>,
    hook: Option<WriteHook>,
    initialize_first: bool,
) -> Option<String> {
    let mut gated: VecDeque<Outgoing> = VecDeque::new();
    let mut held: VecDeque<Outgoing> = VecDeque::new();
    let mut waiting = initialize_first;
    let mut acquiring: Option<Acquiring> = None;
    let failure = loop {
        if !waiting && let Some(out) = held.pop_front() {
            if out.gate.is_some() {
                gated.push_back(out);
            } else if let Err(reason) = write_line(&mut stdin, out, None, hook.as_ref()).await {
                break Some(reason);
            }
            continue;
        }
        if acquiring.is_none()
            && let Some(gate) = gated.front().and_then(|next| next.gate.clone())
        {
            acquiring = Some(Box::pin(async move { gate.acquire().await }));
        }
        tokio::select! {
            biased;
            out = rx.recv() => match out {
                Some(out) if waiting && !out.initialize => held.push_back(out),
                Some(out) if out.gate.is_some() => gated.push_back(out),
                Some(out) => {
                    waiting &= !out.initialize;
                    if let Err(reason) = write_line(&mut stdin, out, None, hook.as_ref()).await {
                        break Some(reason);
                    }
                }
                None => break None,
            },
            permit = async {
                match acquiring.as_mut() {
                    Some(acquire) => acquire.await,
                    None => std::future::pending().await,
                }
            } => {
                acquiring = None;
                let Some(out) = gated.pop_front() else {
                    continue;
                };
                match permit {
                    // The caller stopped waiting: a line nobody waits for is not written.
                    Ok(permit) if out.ack.as_ref().is_some_and(oneshot::Sender::is_closed) => {
                        drop(permit);
                    }
                    Ok(permit) => {
                        waiting &= !out.initialize;
                        if let Err(reason) =
                            write_line(&mut stdin, out, Some(permit), hook.as_ref()).await
                        {
                            break Some(reason);
                        }
                    }
                    Err(SendRefused) => {
                        if let Some(ack) = out.ack {
                            let _ = ack.send(Err(WriteError::Refused));
                        }
                    }
                }
            }
        }
    };
    drop(acquiring);
    // Lines still waiting for a permit or for `initialize` were never written.
    for out in gated.into_iter().chain(held) {
        if let Some(ack) = out.ack {
            let _ = ack.send(Err(WriteError::Closed));
        }
    }
    if let Some(reason) = &failure {
        rx.close();
        while let Some(out) = rx.recv().await {
            if let Some(ack) = out.ack {
                let error = match out.gate {
                    Some(_) => WriteError::Closed,
                    None => WriteError::Failed(reason.clone()),
                };
                let _ = ack.send(Err(error));
            }
        }
    }
    failure
}

/// Write one line, a newline and a flush. `permit` (a gated line's) is held across them only:
/// dropped after the flush, before the caller is told, never across a reply.
pub(super) async fn write_line<W: AsyncWrite + Unpin>(
    stdin: &mut W,
    out: Outgoing,
    permit: Option<SendPermit>,
    hook: Option<&WriteHook>,
) -> Result<(), String> {
    let written = async {
        stdin.write_all(out.line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await
    }
    .await;
    match written {
        Ok(()) => {
            // A test seam (None in production); it runs before the permit is dropped, so tests
            // can see that a gated line was written under its permit.
            if let Some(hook) = hook {
                hook(&out.line);
            }
            drop(permit);
            if let Some(ack) = out.ack {
                let _ = ack.send(Ok(()));
            }
            Ok(())
        }
        Err(error) => {
            drop(permit);
            let reason = format!("Claude stopped reading its input: {error}");
            if let Some(ack) = out.ack {
                let _ = ack.send(Err(WriteError::Failed(reason.clone())));
            }
            Err(reason)
        }
    }
}

pub(super) enum SpawnAttemptError {
    PreCompactionRejected,
    Fatal(String),
}

impl SpawnAttemptError {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::PreCompactionRejected => "Claude rejected precomputeCompactionEnabled".to_owned(),
            Self::Fatal(msg) => msg,
        }
    }
}

/// A launch record made before its CLI starts; removed again unless [Self::keep] hands it to the
/// started child.
pub(super) struct RecordGuard {
    registry: crate::process::orphans::ProcessRegistry,
    pub(super) marker: String,
    pub(super) prefix: PathBuf,
    kept: bool,
}

impl RecordGuard {
    pub(super) fn new(
        registry: &crate::process::orphans::ProcessRegistry,
        marker: &str,
    ) -> Result<Self, String> {
        let prefix = registry.register(marker).map_err(|error| {
            format!(
                "GOAT could not record the Claude process before starting it ({})",
                error.kind()
            )
        })?;
        Ok(Self {
            registry: registry.clone(),
            marker: marker.to_owned(),
            prefix,
            kept: false,
        })
    }

    pub(super) fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for RecordGuard {
    fn drop(&mut self) {
        if !self.kept {
            self.registry.forget(&self.marker);
        }
    }
}

/// Withdraws a control request that has no answer yet when its caller no longer waits.
pub(super) struct WithdrawnControl<'a> {
    pub(super) inner: &'a Inner,
    pub(super) id: &'a str,
    /// Claude was sent the request.
    pub(super) sent: bool,
}

impl Drop for WithdrawnControl<'_> {
    fn drop(&mut self) {
        let waiting = self
            .inner
            .controls
            .lock()
            .is_ok_and(|mut controls| controls.remove(self.id).is_some());
        if waiting && self.sent {
            self.inner
                .write(&json!({"type": "control_cancel_request", "request_id": self.id}));
        }
    }
}
