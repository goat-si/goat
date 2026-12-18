//! Throttled upload progress tracking and chunked request body adapters for [super::HttpPool].

use super::*;

/// Minimum interval between intermediate upload progress callbacks (<= 10 Hz).
pub const UPLOAD_PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Lower bound on the byte delta before emitting an intermediate progress callback.
pub const UPLOAD_PROGRESS_MIN_DELTA_BYTES: u64 = 4 * 1024;
/// Upper bound on the byte delta before emitting an intermediate progress callback.
pub const UPLOAD_PROGRESS_MAX_DELTA_BYTES: u64 = 64 * 1024;
/// Chunk size used when streaming file or binary upload bodies.
pub(crate) const UPLOAD_CHUNK_BYTES: usize = 64 * 1024;

/// Callback receiving `(bytes_sent, total_bytes)` as an upload body streams.
pub type UploadProgressCallback = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// Throttles upload progress callbacks to at most 10 Hz with meaningful byte deltas while
/// guaranteeing a single terminal `(total, total)` callback once the entire body has streamed.
pub struct UploadProgressTracker {
    total: u64,
    sent: u64,
    last_reported: u64,
    last_emitted_at: Option<std::time::Instant>,
    terminal_emitted: bool,
    min_delta: u64,
    callback: UploadProgressCallback,
}

impl UploadProgressTracker {
    pub fn new(total: u64, callback: UploadProgressCallback) -> Self {
        let min_delta = (total / 100)
            .clamp(
                UPLOAD_PROGRESS_MIN_DELTA_BYTES,
                UPLOAD_PROGRESS_MAX_DELTA_BYTES,
            )
            .min(total.max(1));
        Self {
            total,
            sent: 0,
            last_reported: 0,
            last_emitted_at: None,
            terminal_emitted: false,
            min_delta,
            callback,
        }
    }

    pub fn record(&mut self, delta: u64) {
        self.record_at(delta, std::time::Instant::now());
    }

    pub fn record_at(&mut self, delta: u64, now: std::time::Instant) {
        if delta == 0 || self.total == 0 {
            return;
        }
        self.sent = self.sent.saturating_add(delta).min(self.total);
        if self.sent >= self.total {
            if !self.terminal_emitted {
                self.terminal_emitted = true;
                self.last_reported = self.total;
                self.last_emitted_at = Some(now);
                (self.callback)(self.total, self.total);
            }
            return;
        }
        let interval_ok = self
            .last_emitted_at
            .is_none_or(|prev| now.saturating_duration_since(prev) >= UPLOAD_PROGRESS_MIN_INTERVAL);
        let delta_ok = self.sent.saturating_sub(self.last_reported) >= self.min_delta;
        if interval_ok && delta_ok {
            self.last_reported = self.sent;
            self.last_emitted_at = Some(now);
            (self.callback)(self.sent, self.total);
        }
    }
}

/// An empty upload body never streams a byte, so its body never reports progress: once the response arrives, the
/// caller still gets its single terminal `(0, 0)` callback.
pub(crate) fn report_empty_upload_done(
    body: &RequestBody,
    on_progress: Option<&UploadProgressCallback>,
) {
    let empty = match body {
        RequestBody::Empty => true,
        RequestBody::Bytes(b) => b.is_empty(),
        RequestBody::File { len, .. } => *len == 0,
    };
    if empty && let Some(cb) = on_progress {
        cb(0, 0);
    }
}

#[cfg(unix)]
fn read_at_once(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

#[cfg(windows)]
fn read_at_once(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

#[cfg(not(any(unix, windows)))]
fn read_at_once(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::io::{Read, Seek, SeekFrom};
    let mut cloned = file.try_clone()?;
    cloned.seek(SeekFrom::Start(offset))?;
    cloned.read(buf)
}

fn read_chunk_at(file: &std::fs::File, offset: u64, want: usize) -> std::io::Result<Bytes> {
    let mut buf = vec![0u8; want];
    loop {
        match read_at_once(file, &mut buf, offset) {
            Ok(n) => {
                buf.truncate(n);
                return Ok(Bytes::from(buf));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

/// A positional file request body of a fixed length. Each instance tracks its own `offset` and
/// reads via `pread` / `seek_read`, so concurrent or retried bodies sharing an `Arc<std::fs::File>`
/// never race on a shared kernel file offset.
pub(crate) struct ReaderBody {
    file: Arc<std::fs::File>,
    offset: u64,
    remaining: u64,
    in_flight: Option<tokio::task::JoinHandle<std::io::Result<Bytes>>>,
    progress: Option<UploadProgressTracker>,
}

impl ReaderBody {
    pub(crate) fn new(
        file: Arc<std::fs::File>,
        len: u64,
        progress: Option<UploadProgressTracker>,
    ) -> Self {
        Self {
            file,
            offset: 0,
            remaining: len,
            in_flight: None,
            progress,
        }
    }
}

impl Drop for ReaderBody {
    fn drop(&mut self) {
        if let Some(handle) = self.in_flight.take() {
            handle.abort();
        }
    }
}

impl Body for ReaderBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        let this = &mut *self;
        if this.remaining == 0 {
            return Poll::Ready(None);
        }
        let handle = this.in_flight.get_or_insert_with(|| {
            let file = Arc::clone(&this.file);
            let offset = this.offset;
            let want = this.remaining.min(UPLOAD_CHUNK_BYTES as u64) as usize;
            tokio::task::spawn_blocking(move || read_chunk_at(&file, offset, want))
        });
        match Pin::new(handle).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(join_res) => {
                this.in_flight = None;
                let chunk = match join_res {
                    Ok(Ok(chunk)) => chunk,
                    Ok(Err(e)) => return Poll::Ready(Some(Err(e))),
                    Err(e) => {
                        return Poll::Ready(Some(Err(std::io::Error::other(format!(
                            "upload reader task failed: {e}"
                        )))));
                    }
                };
                let n = chunk.len();
                if n == 0 {
                    return Poll::Ready(Some(Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "upload source shrank",
                    ))));
                }
                this.offset += n as u64;
                this.remaining -= n as u64;
                if let Some(progress) = this.progress.as_mut() {
                    progress.record(n as u64);
                }
                Poll::Ready(Some(Ok(Frame::data(chunk))))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.remaining == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}

/// Streams an in-memory `Bytes` buffer in zero-copy 64 KiB slices while reporting throttled progress.
pub(crate) struct ChunkedBytesBody {
    pub(crate) bytes: Bytes,
    pub(crate) offset: usize,
    pub(crate) progress: UploadProgressTracker,
}

impl Body for ChunkedBytesBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        let this = &mut *self;
        if this.offset >= this.bytes.len() {
            return Poll::Ready(None);
        }
        let end = (this.offset + UPLOAD_CHUNK_BYTES).min(this.bytes.len());
        let chunk = this.bytes.slice(this.offset..end);
        let n = chunk.len() as u64;
        this.offset = end;
        this.progress.record(n);
        Poll::Ready(Some(Ok(Frame::data(chunk))))
    }

    fn is_end_stream(&self) -> bool {
        self.offset >= self.bytes.len()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact((self.bytes.len() - self.offset) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_progress_tracker_throttles_to_10hz_and_emits_terminal_once() {
        let events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let seen = Arc::clone(&events);
        let total = 10 * 1024 * 1024; // 10 MiB
        let mut tracker = UploadProgressTracker::new(
            total,
            Arc::new(move |sent, tot| {
                lock(&seen).push((sent, tot));
            }),
        );

        let t0 = std::time::Instant::now();
        // 160 rapid 64 KiB chunks within 16ms: must NOT flood!
        for i in 0..160u64 {
            tracker.record_at(64 * 1024, t0 + Duration::from_micros(i * 100));
        }
        // Extra record after terminal is ignored.
        tracker.record_at(64 * 1024, t0 + Duration::from_secs(1));

        let recorded = lock(&events).clone();
        // Only the initial chunk and the terminal 100% callback should fire inside one 100ms window.
        assert_eq!(
            recorded.len(),
            2,
            "expected throttled events, got {recorded:?}"
        );
        assert_eq!(recorded[0], (64 * 1024, total));
        assert_eq!(recorded[1], (total, total));
    }

    #[test]
    fn upload_progress_tracker_enforces_interval_and_meaningful_delta_over_time() {
        let events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let seen = Arc::clone(&events);
        let total = 1024 * 1024; // 1 MiB -> min_delta = 10485 (~10 KiB)
        let mut tracker = UploadProgressTracker::new(
            total,
            Arc::new(move |sent, tot| {
                lock(&seen).push((sent, tot));
            }),
        );

        let t0 = std::time::Instant::now();
        // Tiny 1 KiB chunks spaced 150ms apart must coalesce until meaningful delta is reached.
        for i in 0..11u64 {
            tracker.record_at(1024, t0 + Duration::from_millis(i * 150));
        }
        assert_eq!(lock(&events).len(), 1);
        assert_eq!(lock(&events)[0], (11 * 1024, total));

        // 50ms later with 64 KiB chunk: suppressed because < 100ms since last emission.
        tracker.record_at(64 * 1024, t0 + Duration::from_millis(10 * 150 + 50));
        assert_eq!(lock(&events).len(), 1);

        // 100ms after last emission with another 64 KiB chunk: emitted.
        tracker.record_at(64 * 1024, t0 + Duration::from_millis(10 * 150 + 100));
        assert_eq!(lock(&events).len(), 2);
        assert_eq!(lock(&events)[1], ((11 + 128) * 1024, total));

        // Terminal remaining bytes emit 100% immediately even < 100ms later.
        tracker.record_at(
            total - (11 + 128) * 1024,
            t0 + Duration::from_millis(10 * 150 + 110),
        );
        let recorded = lock(&events).clone();
        assert_eq!(recorded.len(), 3);
        assert_eq!(recorded[2], (total, total));
        assert!(recorded.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn empty_upload_bodies_report_one_terminal_event_and_others_none() {
        let events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let seen = Arc::clone(&events);
        let cb: UploadProgressCallback = Arc::new(move |s, t| lock(&seen).push((s, t)));
        for body in [
            RequestBody::Empty,
            RequestBody::Bytes(Bytes::new()),
            RequestBody::File {
                file: Arc::new(tempfile::tempfile().expect("tempfile")),
                len: 0,
            },
        ] {
            report_empty_upload_done(&body, Some(&cb));
        }
        assert_eq!(lock(&events).clone(), vec![(0, 0); 3]);
        // A body with bytes reports through its tracker while streaming, never here.
        report_empty_upload_done(&RequestBody::Bytes(Bytes::from_static(b"x")), Some(&cb));
        assert_eq!(lock(&events).len(), 3);
        report_empty_upload_done(&RequestBody::Empty, None);
    }

    #[tokio::test]
    async fn build_request_streams_and_rewinds_opened_fd_after_path_is_swapped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("upload.bin");
        let original = b"original-fd-payload-0123456789".to_vec();
        tokio::fs::write(&path, &original).await.expect("write");

        let opened = tokio::fs::File::open(&path).await.expect("open");
        let meta = opened.metadata().await.expect("fstat");
        assert!(meta.is_file());
        let body = RequestBody::File {
            file: Arc::new(opened.into_std().await),
            len: meta.len(),
        };

        // Unlink and replace the path with a different file before any request is built.
        tokio::fs::remove_file(&path).await.expect("unlink");
        tokio::fs::write(&path, b"swapped-longer-file-contents-that-must-not-be-read")
            .await
            .expect("swap");

        let req = PoolRequest {
            method: Method::PUT,
            path: "/api/upload".into(),
            headers: HeaderMap::new(),
            body,
        };
        let target = PoolTarget {
            phone_key: "phone".into(),
            node_id: "node".into(),
            node_noise_pub: "pub".into(),
            service: "goat2".into(),
        };

        // Build and stream twice (initial + retry rewind) to prove FD reuse without path lookup.
        for _ in 0..2 {
            let events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
            let seen = Arc::clone(&events);
            let http_req = build_request(
                &target,
                &req,
                Some(Arc::new(move |s, t| lock(&seen).push((s, t)))),
            )
            .expect("build_request");
            assert_eq!(
                http_req
                    .headers()
                    .get(header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok()),
                Some(original.len().to_string().as_str())
            );
            let collected = http_req
                .into_body()
                .collect()
                .await
                .expect("collect")
                .to_bytes();
            assert_eq!(collected.as_ref(), original.as_slice());
            assert_eq!(
                lock(&events).last().copied(),
                Some((original.len() as u64, original.len() as u64))
            );
        }
    }

    #[tokio::test]
    async fn reader_body_and_chunked_bytes_report_terminal_progress() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("payload.bin");
        let payload: Vec<u8> = (0..(200 * 1024)).map(|i| (i % 251) as u8).collect();
        tokio::fs::write(&path, &payload).await.expect("write");

        let file_events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let seen_file = Arc::clone(&file_events);
        let mut reader = ReaderBody::new(
            Arc::new(std::fs::File::open(&path).expect("open")),
            payload.len() as u64,
            Some(UploadProgressTracker::new(
                payload.len() as u64,
                Arc::new(move |s, t| lock(&seen_file).push((s, t))),
            )),
        );
        let mut out = Vec::new();
        while let Some(frame) = reader.frame().await {
            out.extend_from_slice(&frame.expect("frame").into_data().expect("data"));
        }
        assert_eq!(out, payload);
        let file_recorded = lock(&file_events).clone();
        assert_eq!(
            file_recorded.last().copied(),
            Some((payload.len() as u64, payload.len() as u64))
        );

        let bytes_events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let seen_bytes = Arc::clone(&bytes_events);
        let mut chunked = ChunkedBytesBody {
            bytes: Bytes::from(payload.clone()),
            offset: 0,
            progress: UploadProgressTracker::new(
                payload.len() as u64,
                Arc::new(move |s, t| lock(&seen_bytes).push((s, t))),
            ),
        };
        let mut out2 = Vec::new();
        while let Some(frame) = chunked.frame().await {
            out2.extend_from_slice(&frame.expect("frame").into_data().expect("data"));
        }
        assert_eq!(out2, payload);
        let bytes_recorded = lock(&bytes_events).clone();
        assert_eq!(
            bytes_recorded.last().copied(),
            Some((payload.len() as u64, payload.len() as u64))
        );
    }

    #[tokio::test]
    async fn concurrent_reader_bodies_sharing_one_file_do_not_corrupt_offsets() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("concurrent.bin");
        // Multiple 64 KiB chunks with non-periodic content so any offset race fails loudly.
        let payload: Vec<u8> = (0..(512 * 1024 + 137))
            .map(|i| ((i * 31 + (i >> 8)) % 251) as u8)
            .collect();
        tokio::fs::write(&path, &payload).await.expect("write");

        let shared_file = Arc::new(std::fs::File::open(&path).expect("open"));
        let req = PoolRequest {
            method: Method::PUT,
            path: "/api/upload".into(),
            headers: HeaderMap::new(),
            body: RequestBody::File {
                file: shared_file,
                len: payload.len() as u64,
            },
        };
        let target = PoolTarget {
            phone_key: "phone".into(),
            node_id: "node".into(),
            node_noise_pub: "pub".into(),
            service: "goat2".into(),
        };

        let events_a = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let events_b = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let seen_a = Arc::clone(&events_a);
        let seen_b = Arc::clone(&events_b);

        // Build BOTH bodies before draining either so they share the exact same Arc<std::fs::File>.
        let mut body_a = build_request(
            &target,
            &req,
            Some(Arc::new(move |s, t| lock(&seen_a).push((s, t)))),
        )
        .expect("build_request a")
        .into_body();
        let mut body_b = build_request(
            &target,
            &req,
            Some(Arc::new(move |s, t| lock(&seen_b).push((s, t)))),
        )
        .expect("build_request b")
        .into_body();

        let mut out_a = Vec::with_capacity(payload.len());
        let mut out_b = Vec::with_capacity(payload.len());

        // Interleave first two chunks of each body to deterministically catch any shared cursor.
        for _ in 0..2 {
            let fa = body_a
                .frame()
                .await
                .expect("frame a")
                .expect("ok a")
                .into_data()
                .expect("data a");
            let fb = body_b
                .frame()
                .await
                .expect("frame b")
                .expect("ok b")
                .into_data()
                .expect("data b");
            out_a.extend_from_slice(&fa);
            out_b.extend_from_slice(&fb);
        }

        // Drain the remaining chunks of both bodies concurrently.
        let (rest_a, rest_b) = tokio::join!(
            async {
                let mut rest = Vec::new();
                while let Some(frame) = body_a.frame().await {
                    rest.extend_from_slice(&frame.expect("frame a").into_data().expect("data a"));
                }
                rest
            },
            async {
                let mut rest = Vec::new();
                while let Some(frame) = body_b.frame().await {
                    rest.extend_from_slice(&frame.expect("frame b").into_data().expect("data b"));
                }
                rest
            },
        );
        out_a.extend_from_slice(&rest_a);
        out_b.extend_from_slice(&rest_b);

        assert_eq!(out_a, payload);
        assert_eq!(out_b, payload);
        assert_eq!(
            lock(&events_a).last().copied(),
            Some((payload.len() as u64, payload.len() as u64))
        );
        assert_eq!(
            lock(&events_b).last().copied(),
            Some((payload.len() as u64, payload.len() as u64))
        );
    }
}
