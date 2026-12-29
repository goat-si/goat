//! Bounded line framing, backpressure byte budgets, and writer tasks for `lazy-stdio`.

use serde_json::{Value, json};
use std::{
    future::Future,
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt},
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc},
    time::Instant,
};

pub(super) const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Bytes waiting for one side before the loop stops reading the other side.
pub(super) const MAX_PENDING_BYTES: usize = 32 * 1024 * 1024;
/// Lines a reader may hand to the loop ahead of it; their bytes also count against [MAX_PENDING_BYTES].
pub(super) const READ_AHEAD_LINES: usize = 4;

pub(super) enum Line {
    Data(Vec<u8>),
    TooLong,
    Eof,
}

/// Reads one newline-terminated line of at most `max` bytes; a longer line is skipped whole.
pub(super) async fn read_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> io::Result<Line> {
    let mut buf = Vec::new();
    let mut too_long = false;
    let mut any = false;
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            return Ok(if too_long {
                Line::TooLong
            } else if any {
                Line::Data(buf)
            } else {
                Line::Eof
            });
        }
        any = true;
        let (chunk, used, done) = match avail.iter().position(|b| *b == b'\n') {
            Some(pos) => (&avail[..pos], pos + 1, true),
            None => (avail, avail.len(), false),
        };
        if !too_long {
            if buf.len() + chunk.len() > max {
                too_long = true;
                buf = Vec::new();
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        reader.consume(used);
        if done {
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Data(buf)
            });
        }
    }
}

/// A writer task for one pipe: the loop queues lines and never waits for the peer to read them.
pub(super) struct Outbox {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    pending: Arc<AtomicUsize>,
}

impl Outbox {
    /// `on_error` runs once if a write fails; the task then drops the writer (closing the pipe).
    pub(super) fn spawn<W, F>(mut writer: W, drained: Arc<Notify>, on_error: F) -> Self
    where
        W: AsyncWrite + Unpin + Send + 'static,
        F: Future<Output = ()> + Send + 'static,
    {
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let pending = Arc::new(AtomicUsize::new(0));
        let counter = pending.clone();
        tokio::spawn(async move {
            let mut failed = false;
            while let Some(bytes) = rx.recv().await {
                if !failed {
                    failed =
                        writer.write_all(&bytes).await.is_err() || writer.flush().await.is_err();
                    if failed {
                        rx.close();
                    }
                }
                counter.fetch_sub(bytes.len(), Ordering::AcqRel);
                drained.notify_one();
            }
            drop(writer);
            if failed {
                on_error.await;
            }
        });
        Self { tx, pending }
    }

    pub(super) fn send(&self, msg: &Value) {
        let Ok(mut bytes) = serde_json::to_vec(msg) else {
            return;
        };
        bytes.push(b'\n');
        let len = bytes.len();
        self.pending.fetch_add(len, Ordering::AcqRel);
        if self.tx.send(bytes).is_err() {
            self.pending.fetch_sub(len, Ordering::AcqRel);
        }
    }

    pub(super) fn pending(&self) -> usize {
        self.pending.load(Ordering::Acquire)
    }
}

/// Takes `len` bytes (at least one, at most the whole budget) from `budget`; None once the budget is closed.
pub(super) async fn budget(budget: &Arc<Semaphore>, len: usize) -> Option<OwnedSemaphorePermit> {
    let permits = u32::try_from(len.clamp(1, MAX_PENDING_BYTES)).unwrap_or(u32::MAX);
    budget.clone().acquire_many_owned(permits).await.ok()
}

pub(super) async fn sleep_until_opt(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

pub(super) fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

pub(super) fn id_key(id: &Value) -> String {
    id.to_string()
}

pub(super) fn has_cursor(msg: &Value) -> bool {
    msg.get("params")
        .and_then(|p| p.get("cursor"))
        .is_some_and(|c| !c.is_null())
}

pub(super) fn protocol_version(v: Option<&Value>) -> Option<&str> {
    v?.get("protocolVersion")?.as_str()
}
