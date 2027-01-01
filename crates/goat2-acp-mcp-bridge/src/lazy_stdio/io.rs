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
/// Maximum raw bytes buffered when extracting a top-level JSON-RPC `id` from an oversized line.
const MAX_OVERSIZED_ID_BYTES: usize = 1024;
/// Quotes plus a Unicode escape for every character of the longest routing key.
const MAX_KEY_BYTES: usize = 2 + 6 * "method".len();

#[derive(Debug, PartialEq)]
pub(super) enum OversizedMeta {
    Request(Value),
    Response(Value),
    Notification,
    Unrecoverable,
}

pub(super) enum Line {
    Data(Vec<u8>),
    TooLong(OversizedMeta),
    Eof,
}

/// Reads one newline-terminated line of at most `max` bytes; a longer line is discarded in O(1)
/// memory while extracting any top-level JSON-RPC `id` and `method` presence so callers can fail
/// the matching inflight request without wedging the session or idle reclaim.
pub(super) async fn read_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> io::Result<Line> {
    let mut buf = Vec::new();
    let mut scanner: Option<TopLevelJsonScanner> = None;
    let mut any = false;
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            return Ok(if let Some(scanner) = scanner {
                Line::TooLong(scanner.finish())
            } else if buf.len() > max {
                let mut scan = TopLevelJsonScanner::new();
                scan.feed(&buf);
                Line::TooLong(scan.finish())
            } else if any {
                Line::Data(buf)
            } else {
                Line::Eof
            });
        }
        any = true;
        let (mut chunk, used, done) = match avail.iter().position(|b| *b == b'\n') {
            Some(pos) => (&avail[..pos], pos + 1, true),
            None => (avail, avail.len(), false),
        };
        if let Some(scan) = scanner.as_mut() {
            scan.feed(chunk);
        } else {
            if done {
                if chunk.last() == Some(&b'\r') {
                    chunk = &chunk[..chunk.len() - 1];
                } else if chunk.is_empty() && buf.last() == Some(&b'\r') {
                    buf.pop();
                }
            }
            // Allow one extra trailing `\r` when not done yet in case `\r\n` splits across chunks.
            let limit = if !done && chunk.last() == Some(&b'\r') {
                max.saturating_add(1)
            } else {
                max
            };
            if buf.len() + chunk.len() > limit {
                let mut scan = TopLevelJsonScanner::new();
                scan.feed(&buf);
                buf = Vec::new();
                scan.feed(chunk);
                scanner = Some(scan);
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        reader.consume(used);
        if done {
            return Ok(if let Some(scanner) = scanner {
                Line::TooLong(scanner.finish())
            } else {
                if buf.len() > max && buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                Line::Data(buf)
            });
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Id,
    Method,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    Start,
    ObjExpectKeyOrEnd,
    ObjKey {
        escaped: bool,
    },
    ObjExpectColon,
    CaptureIdStart,
    CaptureIdString {
        escaped: bool,
    },
    CaptureIdNumber,
    SkipValueStart,
    SkipString {
        escaped: bool,
    },
    SkipNested {
        depth: usize,
        in_string: bool,
        escaped: bool,
    },
    SkipPrimitive,
    ObjExpectCommaOrEnd,
    Done,
    Unrecoverable,
}

/// Streaming single-pass lexer that extracts top-level `"id"` (non-null string/number) and
/// top-level `"method"` presence from a single JSON object without allocating unbounded memory.
struct TopLevelJsonScanner {
    state: ScanState,
    field: Field,
    key_buf: Vec<u8>,
    id_buf: Vec<u8>,
    id: Option<Value>,
    has_method: bool,
}

impl TopLevelJsonScanner {
    fn new() -> Self {
        Self {
            state: ScanState::Start,
            field: Field::Other,
            key_buf: Vec::with_capacity(MAX_KEY_BYTES),
            id_buf: Vec::new(),
            id: None,
            has_method: false,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if matches!(self.state, ScanState::Done | ScanState::Unrecoverable) {
                return;
            }
            self.step(b);
        }
    }

    fn finish(self) -> OversizedMeta {
        if self.state != ScanState::Done {
            return OversizedMeta::Unrecoverable;
        }
        match (self.has_method, self.id) {
            (true, Some(id)) => OversizedMeta::Request(id),
            (false, Some(id)) => OversizedMeta::Response(id),
            (true, None) => OversizedMeta::Notification,
            (false, None) => OversizedMeta::Unrecoverable,
        }
    }

    fn finish_id(&mut self) {
        self.state = match serde_json::from_slice(&self.id_buf) {
            Ok(id) => {
                self.id = Some(id);
                ScanState::ObjExpectCommaOrEnd
            }
            Err(_) => ScanState::Unrecoverable,
        };
    }

    fn step(&mut self, b: u8) {
        let mut reprocess = true;
        while reprocess {
            reprocess = false;
            match self.state {
                ScanState::Start => {
                    if b.is_ascii_whitespace() {
                        return;
                    }
                    self.state = if b == b'{' {
                        ScanState::ObjExpectKeyOrEnd
                    } else {
                        ScanState::Unrecoverable
                    };
                }
                ScanState::ObjExpectKeyOrEnd => {
                    if b.is_ascii_whitespace() {
                        return;
                    }
                    match b {
                        b'}' => self.state = ScanState::Done,
                        b'"' => {
                            self.key_buf.clear();
                            self.key_buf.push(b'"');
                            self.state = ScanState::ObjKey { escaped: false };
                        }
                        _ => self.state = ScanState::Unrecoverable,
                    }
                }
                ScanState::ObjKey { escaped } => {
                    let fits = self.key_buf.len() < MAX_KEY_BYTES;
                    if fits {
                        self.key_buf.push(b);
                    }
                    if !escaped && b == b'"' {
                        self.field = if fits {
                            match serde_json::from_slice::<String>(&self.key_buf).as_deref() {
                                Ok("id") => Field::Id,
                                Ok("method") => Field::Method,
                                Ok(_) => Field::Other,
                                Err(_) => {
                                    self.state = ScanState::Unrecoverable;
                                    return;
                                }
                            }
                        } else {
                            Field::Other
                        };
                        self.state = ScanState::ObjExpectColon;
                    } else {
                        self.state = ScanState::ObjKey {
                            escaped: !escaped && b == b'\\',
                        };
                    }
                }
                ScanState::ObjExpectColon => {
                    if b.is_ascii_whitespace() {
                        return;
                    }
                    if b != b':' {
                        self.state = ScanState::Unrecoverable;
                        return;
                    }
                    match self.field {
                        Field::Id if self.id.is_some() => self.state = ScanState::Unrecoverable,
                        Field::Id => self.state = ScanState::CaptureIdStart,
                        Field::Method => {
                            self.has_method = true;
                            self.state = ScanState::SkipValueStart;
                        }
                        _ => self.state = ScanState::SkipValueStart,
                    }
                }
                ScanState::CaptureIdStart => {
                    if b.is_ascii_whitespace() {
                        return;
                    }
                    self.id_buf.push(b);
                    self.state = match b {
                        b'"' => ScanState::CaptureIdString { escaped: false },
                        b'-' | b'0'..=b'9' => ScanState::CaptureIdNumber,
                        _ => ScanState::Unrecoverable,
                    };
                }
                ScanState::CaptureIdString { escaped } => {
                    if self.id_buf.len() == MAX_OVERSIZED_ID_BYTES {
                        self.state = ScanState::Unrecoverable;
                        return;
                    }
                    self.id_buf.push(b);
                    if !escaped && b == b'"' {
                        self.finish_id();
                    } else {
                        self.state = ScanState::CaptureIdString {
                            escaped: !escaped && b == b'\\',
                        };
                    }
                }
                ScanState::CaptureIdNumber => {
                    if b.is_ascii_whitespace() || b == b',' || b == b'}' {
                        self.finish_id();
                        reprocess = true;
                    } else if self.id_buf.len() == MAX_OVERSIZED_ID_BYTES {
                        self.state = ScanState::Unrecoverable;
                    } else {
                        self.id_buf.push(b);
                    }
                }
                ScanState::SkipValueStart => {
                    if b.is_ascii_whitespace() {
                        return;
                    }
                    self.state = match b {
                        b'"' => ScanState::SkipString { escaped: false },
                        b'{' | b'[' => ScanState::SkipNested {
                            depth: 1,
                            in_string: false,
                            escaped: false,
                        },
                        _ => ScanState::SkipPrimitive,
                    };
                }
                ScanState::SkipString { escaped } => {
                    if escaped {
                        self.state = ScanState::SkipString { escaped: false };
                    } else if b == b'\\' {
                        self.state = ScanState::SkipString { escaped: true };
                    } else if b == b'"' {
                        self.state = ScanState::ObjExpectCommaOrEnd;
                    }
                }
                ScanState::SkipNested {
                    depth,
                    in_string,
                    escaped,
                } => {
                    if in_string {
                        if escaped {
                            self.state = ScanState::SkipNested {
                                depth,
                                in_string: true,
                                escaped: false,
                            };
                        } else if b == b'\\' {
                            self.state = ScanState::SkipNested {
                                depth,
                                in_string: true,
                                escaped: true,
                            };
                        } else if b == b'"' {
                            self.state = ScanState::SkipNested {
                                depth,
                                in_string: false,
                                escaped: false,
                            };
                        }
                    } else {
                        match b {
                            b'"' => {
                                self.state = ScanState::SkipNested {
                                    depth,
                                    in_string: true,
                                    escaped: false,
                                };
                            }
                            b'{' | b'[' => {
                                self.state = ScanState::SkipNested {
                                    depth: depth.saturating_add(1),
                                    in_string: false,
                                    escaped: false,
                                };
                            }
                            b'}' | b']' => {
                                if depth <= 1 {
                                    self.state = ScanState::ObjExpectCommaOrEnd;
                                } else {
                                    self.state = ScanState::SkipNested {
                                        depth: depth - 1,
                                        in_string: false,
                                        escaped: false,
                                    };
                                }
                            }
                            _ => {}
                        }
                    }
                }
                ScanState::SkipPrimitive => {
                    if b.is_ascii_whitespace() || b == b',' || b == b'}' {
                        self.state = ScanState::ObjExpectCommaOrEnd;
                        reprocess = true;
                    }
                }
                ScanState::ObjExpectCommaOrEnd => {
                    if b.is_ascii_whitespace() {
                        return;
                    }
                    self.state = match b {
                        b',' => ScanState::ObjExpectKeyOrEnd,
                        b'}' => ScanState::Done,
                        _ => ScanState::Unrecoverable,
                    };
                }
                ScanState::Done | ScanState::Unrecoverable => return,
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn oversized_escaped_keys_survive_one_byte_reads() {
        use OversizedMeta::{Notification, Request, Response, Unrecoverable};
        for (fields, expected) in [
            (
                r#""\u0069d":"req\u002d1","method":"ping""#,
                Request(json!("req-1")),
            ),
            (
                r#""id":"req-1","\u006d\u0065\u0074\u0068\u006f\u0064":"ping""#,
                Request(json!("req-1")),
            ),
            (r#""result":{},"i\u0064":"req-1""#, Response(json!("req-1"))),
            (r#""meth\u006fd":"ping","params":{"id":1}"#, Notification),
            (r#""method":"ping","id":1,"i\u0064":2"#, Unrecoverable),
            (r#""method":"ping","id":null"#, Unrecoverable),
        ] {
            let frame = format!(r#"{{"\uD834\uDD1E":0,"i\\d":42,{fields}}}"#);
            let mut reader = BufReader::with_capacity(1, frame.as_bytes());
            let Line::TooLong(meta) = read_line(&mut reader, 8).await.unwrap() else {
                panic!("expected oversized frame");
            };
            assert_eq!(meta, expected, "{fields}");
        }
    }

    #[tokio::test]
    async fn read_line_extracts_top_level_id_from_oversized_objects_in_any_key_order() {
        // ID first
        let line1 = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":42,\"result\":\"{}\"}}\n",
            "a".repeat(200)
        );
        let mut r = BufReader::with_capacity(17, line1.as_bytes());
        match read_line(&mut r, 64).await.unwrap() {
            Line::TooLong(meta) => assert_eq!(meta, OversizedMeta::Response(json!(42))),
            _ => panic!("expected TooLong"),
        }

        // ID last, with escaped quotes and nested decoy "id": 999 inside result
        let line2 = format!(
            "{{\"jsonrpc\":\"2.0\",\"result\":{{\"nested\":{{\"id\":999}},\"text\":\"escaped \\\"id\\\":888 {}\"}},\"id\":\"req-last\"}}\n",
            "b".repeat(200)
        );
        let mut r = BufReader::with_capacity(13, line2.as_bytes());
        match read_line(&mut r, 64).await.unwrap() {
            Line::TooLong(meta) => assert_eq!(meta, OversizedMeta::Response(json!("req-last"))),
            _ => panic!("expected TooLong"),
        }

        // Client request with method and id
        let line3 = format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"tools/call\",\"params\":{{\"x\":\"{}\"}},\"id\":-7}}\n",
            "c".repeat(200)
        );
        let mut r = BufReader::with_capacity(19, line3.as_bytes());
        match read_line(&mut r, 64).await.unwrap() {
            Line::TooLong(meta) => assert_eq!(meta, OversizedMeta::Request(json!(-7))),
            _ => panic!("expected TooLong"),
        }

        // A batch has no single recoverable id.
        let line4 = format!(
            "[{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":\"{}\"}}]\n",
            "d".repeat(200)
        );
        let mut r = BufReader::with_capacity(23, line4.as_bytes());
        match read_line(&mut r, 64).await.unwrap() {
            Line::TooLong(meta) => assert_eq!(meta, OversizedMeta::Unrecoverable),
            _ => panic!("expected TooLong"),
        }

        // A present but over-limit id cannot be treated as a notification.
        let line5 = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":\"{}\",\"method\":\"ping\"}}\n",
            "z".repeat(MAX_OVERSIZED_ID_BYTES + 100)
        );
        let mut r = BufReader::with_capacity(31, line5.as_bytes());
        match read_line(&mut r, 64).await.unwrap() {
            Line::TooLong(meta) => assert_eq!(meta, OversizedMeta::Unrecoverable),
            _ => panic!("expected TooLong"),
        }

        // Exact max length followed by CRLF stays Data
        let exact = format!("{}\r\n", "x".repeat(64));
        let mut r = BufReader::with_capacity(65, exact.as_bytes());
        match read_line(&mut r, 64).await.unwrap() {
            Line::Data(bytes) => assert_eq!(bytes.len(), 64),
            _ => panic!("expected Data for exact max + CRLF"),
        }

        // Exact max length followed by CR then EOF (no LF) exceeds max and is TooLong
        let cr_eof = format!("{}\r", "x".repeat(64));
        let mut r = BufReader::with_capacity(65, cr_eof.as_bytes());
        match read_line(&mut r, 64).await.unwrap() {
            Line::TooLong(meta) => assert_eq!(meta, OversizedMeta::Unrecoverable),
            _ => panic!("expected TooLong for exact max + CR at EOF"),
        }
    }
}
