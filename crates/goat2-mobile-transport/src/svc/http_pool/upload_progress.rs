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

/// A file request body of a fixed length.
pub(crate) struct ReaderBody {
    pub(crate) file: tokio::fs::File,
    pub(crate) remaining: u64,
    pub(crate) buf: Vec<u8>,
    pub(crate) progress: Option<UploadProgressTracker>,
}

impl Body for ReaderBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        if self.remaining == 0 {
            return Poll::Ready(None);
        }
        let this = &mut *self;
        let want = this.buf.len().min(this.remaining as usize);
        let mut rb = ReadBuf::new(&mut this.buf[..want]);
        match Pin::new(&mut this.file).poll_read(cx, &mut rb) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(e)) => Poll::Ready(Some(Err(e))),
            Poll::Ready(Ok(())) => {
                let n = rb.filled().len();
                if n == 0 {
                    return Poll::Ready(Some(Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "upload source shrank",
                    ))));
                }
                this.remaining -= n as u64;
                if let Some(progress) = this.progress.as_mut() {
                    progress.record(n as u64);
                }
                Poll::Ready(Some(Ok(Frame::data(Bytes::copy_from_slice(
                    &this.buf[..n],
                )))))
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
            .await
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
        let mut reader = ReaderBody {
            file: tokio::fs::File::open(&path).await.expect("open"),
            remaining: payload.len() as u64,
            buf: vec![0u8; UPLOAD_CHUNK_BYTES],
            progress: Some(UploadProgressTracker::new(
                payload.len() as u64,
                Arc::new(move |s, t| lock(&seen_file).push((s, t))),
            )),
        };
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
}
