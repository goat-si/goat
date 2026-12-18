//! One HTTP/1.1 session over a Pen stream, the request it sends and the response body that hands it back.

use super::*;

pub(crate) struct IoStats {
    pub(crate) read: AtomicU64,
    pub(crate) ended: AtomicBool,
    /// The owner generation the current request is written for (None: untagged). Checked before the first byte of
    /// each request reaches the stream.
    pub(crate) fence: Mutex<Option<OwnerFence>>,
    /// The current request's first byte was written.
    pub(crate) wrote: AtomicBool,
}

/// Counts bytes read (a reused session that died before the host sent a byte may be retried) and records the stream's
/// end.
pub(crate) struct CountingIo {
    pub(crate) inner: Box<dyn PoolIo>,
    pub(crate) stats: Arc<IoStats>,
}

impl AsyncRead for CountingIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let wanted = buf.remaining() > 0;
        let stats = Arc::clone(&self.stats);
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        match &r {
            Poll::Ready(Ok(())) => {
                let n = buf.filled().len() - before;
                stats.read.fetch_add(n as u64, Ordering::AcqRel);
                if n == 0 && wanted {
                    stats.ended.store(true, Ordering::Release);
                }
            }
            Poll::Ready(Err(_)) => stats.ended.store(true, Ordering::Release),
            Poll::Pending => {}
        }
        r
    }
}

impl AsyncWrite for CountingIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let stats = Arc::clone(&self.stats);
        // The last check before the first byte of a request: never written for a retired owner generation. Checked on
        // every poll until a byte went out, so a write that was pending across a retirement is refused too.
        if !buf.is_empty()
            && !stats.wrote.load(Ordering::Acquire)
            && lock(&stats.fence).as_ref().is_some_and(|f| !f.is_current())
        {
            stats.ended.store(true, Ordering::Release);
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "this phone key was signed out",
            )));
        }
        let r = Pin::new(&mut self.inner).poll_write(cx, buf);
        match &r {
            Poll::Ready(Ok(n)) if *n > 0 => stats.wrote.store(true, Ordering::Release),
            Poll::Ready(Err(_)) => stats.ended.store(true, Ordering::Release),
            _ => {}
        }
        r
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// One HTTP/1.1 connection over a Pen stream.
pub(crate) struct Session {
    pub(crate) id: u64,
    pub(crate) sender: http1::SendRequest<ReqBody>,
    pub(crate) conn: tokio::task::JoinHandle<()>,
    pub(crate) stats: Arc<IoStats>,
    pub(crate) epoch: u64,
    pub(crate) idle_at: Option<ClockReading>,
    pub(crate) idle_token: u64,
    /// The runtime the session's connection runs on: its close is always scheduled there, whoever drops it.
    pub(crate) rt: tokio::runtime::Handle,
}

impl Session {
    pub(crate) async fn start(io: Box<dyn PoolIo>, id: u64, epoch: u64) -> Result<Self, PoolError> {
        let stats = Arc::new(IoStats {
            read: AtomicU64::new(0),
            ended: AtomicBool::new(false),
            fence: Mutex::new(None),
            wrote: AtomicBool::new(false),
        });
        let io = CountingIo {
            inner: io,
            stats: Arc::clone(&stats),
        };
        let (sender, conn) = http1::Builder::new()
            .handshake::<_, ReqBody>(TokioIo::new(io))
            .await
            .map_err(|e| PoolError::Http(e.to_string()))?;
        let rt = tokio::runtime::Handle::current();
        let conn = rt.spawn(async move {
            let _ = conn.await;
        });
        Ok(Self {
            id,
            sender,
            conn,
            stats,
            epoch,
            idle_at: None,
            idle_token: 0,
            rt,
        })
    }

    /// Fit for another request: the connection did not end, saw no stray byte (hyper ends an idle connection that
    /// receives one) and its stream neither ended nor broke.
    pub(crate) fn healthy(&self) -> bool {
        !self.sender.is_closed()
            && !self.conn.is_finished()
            && !self.stats.ended.load(Ordering::Acquire)
    }

    /// Arms the owner fence for the next request written on this session.
    pub(crate) fn arm_write_fence(&self, fence: Option<OwnerFence>) {
        *lock(&self.stats.fence) = fence;
        self.stats.wrote.store(false, Ordering::Release);
    }

    /// Closes the session: the connection shuts its stream down, bounded by `bound`; past it the connection is aborted
    /// and this waits until its task (and the stream it owns) is gone. It returns only once the session is torn down.
    pub(crate) async fn close(self, bound: Duration) {
        let Session {
            sender, mut conn, ..
        } = self;
        drop(sender);
        if tokio::time::timeout(bound, &mut conn).await.is_err() {
            conn.abort();
            let _ = conn.await;
        }
    }

    /// [Self::close] on the session's own runtime, from any thread.
    pub(crate) fn spawn_close(self, bound: Duration) {
        let rt = self.rt.clone();
        rt.spawn(self.close(bound));
    }
}

/// Whether a connection may carry another request after `resp` (GOAT 1 penFetch.ts): a body delimited by its length or
/// by chunks, and no close asked. HEAD, 204 and 304 carry no delimiter, so a stray body after them could not be told
/// from the next response: the connection ends.
pub(crate) fn keep_after<B>(method: &Method, resp: &Response<B>) -> bool {
    let h = resp.headers();
    let close = h.get_all(header::CONNECTION).iter().any(|v| {
        v.to_str()
            .is_ok_and(|s| s.split(',').any(|t| t.trim().eq_ignore_ascii_case("close")))
    });
    let chunked = h
        .get(header::TRANSFER_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("chunked"));
    !close
        && resp.version() == Version::HTTP_11
        && *method != Method::HEAD
        && resp.status() != StatusCode::NO_CONTENT
        && resp.status() != StatusCode::NOT_MODIFIED
        && (h.contains_key(header::CONTENT_LENGTH) || chunked)
}

/// Minimum interval between intermediate upload progress callbacks (<= 10 Hz).
pub const UPLOAD_PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Lower bound on the byte delta before emitting an intermediate progress callback.
pub const UPLOAD_PROGRESS_MIN_DELTA_BYTES: u64 = 4 * 1024;
/// Upper bound on the byte delta before emitting an intermediate progress callback.
pub const UPLOAD_PROGRESS_MAX_DELTA_BYTES: u64 = 64 * 1024;
/// Chunk size used when streaming file or binary upload bodies.
const UPLOAD_CHUNK_BYTES: usize = 64 * 1024;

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

pub(crate) async fn build_request(
    target: &PoolTarget,
    req: &PoolRequest,
    on_progress: Option<UploadProgressCallback>,
) -> Result<Request<ReqBody>, PoolError> {
    validate_http_path(&req.path)?;
    let body: ReqBody = match &req.body {
        RequestBody::Empty => Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed(),
        RequestBody::Bytes(b) => match on_progress {
            Some(cb) if !b.is_empty() => ChunkedBytesBody {
                progress: UploadProgressTracker::new(b.len() as u64, cb),
                bytes: b.clone(),
                offset: 0,
            }
            .boxed(),
            _ => Full::new(b.clone()).map_err(|never| match never {}).boxed(),
        },
        RequestBody::File { path, len } => {
            let file = tokio::fs::File::open(path)
                .await
                .map_err(|e| PoolError::Io(format!("open upload source: {e}")))?;
            ReaderBody {
                file,
                remaining: *len,
                buf: vec![0u8; UPLOAD_CHUNK_BYTES],
                progress: on_progress.map(|cb| UploadProgressTracker::new(*len, cb)),
            }
            .boxed()
        }
    };
    let mut builder = Request::builder()
        .method(req.method.clone())
        .uri(req.path.as_str())
        .version(Version::HTTP_11);
    for (name, value) in &req.headers {
        builder = builder.header(name, value);
    }
    builder = builder.header(header::HOST, target.node_id.as_str());
    match &req.body {
        RequestBody::Empty => {}
        RequestBody::Bytes(b) => {
            builder = builder.header(header::CONTENT_LENGTH, b.len());
        }
        RequestBody::File { len, .. } => {
            builder = builder.header(header::CONTENT_LENGTH, *len);
        }
    }
    builder
        .body(body)
        .map_err(|e| PoolError::Invalid(format!("request: {e}")))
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

/// Keeps a response's session (and its owner tag) until the body ends.
pub(crate) struct Guard {
    pub(crate) pool: Option<Arc<PoolInner>>,
    pub(crate) key: String,
    pub(crate) session: Option<Session>,
    pub(crate) keep: bool,
    pub(crate) stop: Cancel,
    pub(crate) owner: Option<OwnerTag>,
    pub(crate) close_bound: Duration,
}

impl Guard {
    /// Hands the session back. `eof`: the whole body was read.
    pub(crate) fn finish(&mut self, eof: bool) {
        let Some(s) = self.session.take() else {
            return;
        };
        let current = self.owner.as_ref().is_none_or(|t| t.is_current());
        let reusable = eof && self.keep && !self.stop.is_canceled() && current;
        match &self.pool {
            Some(pool) => pool.release(&self.key, s, reusable),
            None => {
                s.spawn_close(self.close_bound);
            }
        }
        self.owner = None;
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.finish(false);
    }
}

/// A response on a pooled session.
pub struct PooledResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub version: Version,
    pub body: PooledBody,
}

impl std::fmt::Debug for PooledResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledResponse")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl PooledResponse {
    pub(crate) fn new(resp: Response<Incoming>, guard: Guard) -> Self {
        let (parts, body) = resp.into_parts();
        let cancel = guard.stop.canceled_owned();
        Self {
            status: parts.status,
            headers: parts.headers,
            version: parts.version,
            body: PooledBody {
                inner: body,
                guard: Some(guard),
                cancel,
            },
        }
    }
}

/// A response body. Reading it to its end returns the session to the pool; dropping it early closes the session. It
/// ends with an error when the request is cancelled (its owner's sweep included).
pub struct PooledBody {
    inner: Incoming,
    guard: Option<Guard>,
    cancel: BoxFuture<'static, ()>,
}

impl std::fmt::Debug for PooledBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledBody").finish_non_exhaustive()
    }
}

impl PooledBody {
    pub(crate) fn done(&mut self, eof: bool) {
        if let Some(mut g) = self.guard.take() {
            g.finish(eof);
        }
    }

    /// The next chunk of data; `None` at the end.
    pub async fn chunk(&mut self) -> Option<Result<Bytes, std::io::Error>> {
        loop {
            match self.frame().await? {
                Ok(f) => {
                    if let Ok(data) = f.into_data() {
                        return Some(Ok(data));
                    }
                }
                Err(e) => return Some(Err(e)),
            }
        }
    }
}

impl Body for PooledBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        let this = &mut *self;
        if this.guard.is_some() && this.cancel.as_mut().poll(cx).is_ready() {
            this.done(false);
            return Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "request canceled",
            ))));
        }
        if this.guard.is_none() && this.inner.is_end_stream() {
            return Poll::Ready(None);
        }
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => {
                this.done(true);
                Poll::Ready(None)
            }
            Poll::Ready(Some(Err(e))) => {
                this.done(false);
                Poll::Ready(Some(Err(std::io::Error::other(e))))
            }
            Poll::Ready(Some(Ok(frame))) => {
                if this.inner.is_end_stream() {
                    this.done(true);
                }
                Poll::Ready(Some(Ok(frame)))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// The pool's entry in an owner registry (held weakly by the registry, owned by the pool).
pub(crate) struct PoolSweeper(pub(crate) std::sync::Weak<PoolInner>);

impl OwnerSweeper for PoolSweeper {
    /// Stops the pools of `owner`'s generations below `below`: cancels their dial's setup (a session that comes up
    /// anyway is closed when the dial returns), fails their waiting requests and closes their idle sessions (each stays
    /// counted until its close returns). A busy session belongs to a request, which the owner's tag cancels; it is
    /// closed when it comes back.
    fn sweep_owner(&self, owner: &Arc<Owner>, below: u64) -> usize {
        let Some(pool) = self.0.upgrade() else {
            return 0;
        };
        let mut st = lock(&pool.state);
        let keys: Vec<String> = st
            .nodes
            .iter()
            .filter(|(_, np)| np.owner.as_ref().is_some_and(|o| o.is_below(owner, below)))
            .map(|(k, _)| k.clone())
            .collect();
        let mut n = 0;
        for key in keys {
            let Some(np) = st.nodes.get_mut(&key) else {
                continue;
            };
            if let Some(d) = &np.dialing {
                d.cancel();
                n += 1;
            }
            n += np.waiters.len();
            fail_waiters(np, PoolError::Retired);
            let idle = std::mem::take(&mut np.idle);
            n += idle.len();
            for s in idle {
                pool.drop_locked(&key, s);
            }
            pool.gc_locked(&mut st, &key);
        }
        n
    }
}

/// Gives `s` to the oldest waiter still waiting, as a lease; returns it when there is none. A waiter whose request was
/// dropped (its receiver closed) is skipped, so the session is never stranded in a dead hand-over.
pub(crate) fn hand_locked(
    pool: &Arc<PoolInner>,
    np: &mut NodePool,
    key: &str,
    s: Session,
    reused: bool,
) -> Option<Session> {
    let mut lease = Lease::new(pool, key, s);
    while let Some(w) = np.waiters.pop_front() {
        match w.tx.send(Ok((lease, reused))) {
            Ok(()) => return None,
            Err(Ok((back, _))) => lease = back,
            Err(Err(_)) => return None,
        }
    }
    lease.take()
}

/// A session out of the pool for one request. Dropping it gives the slot back (the session is closed); [Lease::release]
/// gives it back reusable.
pub(crate) struct Lease {
    pool: Arc<PoolInner>,
    key: String,
    session: Option<Session>,
}

impl Lease {
    pub(crate) fn new(pool: &Arc<PoolInner>, key: &str, s: Session) -> Self {
        Self {
            pool: Arc::clone(pool),
            key: key.to_owned(),
            session: Some(s),
        }
    }

    pub(crate) fn session_mut(&mut self) -> Result<&mut Session, PoolError> {
        self.session
            .as_mut()
            .ok_or_else(|| PoolError::Http("the session lease was already spent".into()))
    }

    pub(crate) fn take(&mut self) -> Option<Session> {
        self.session.take()
    }

    pub(crate) fn release(mut self, reusable: bool) {
        if let Some(s) = self.session.take() {
            self.pool.release(&self.key, s, reusable);
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            self.pool.release(&self.key, s, false);
        }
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
                path: std::path::PathBuf::from("unused"),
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
