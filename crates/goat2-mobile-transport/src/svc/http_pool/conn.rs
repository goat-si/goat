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

pub(crate) async fn build_request(
    target: &PoolTarget,
    req: &PoolRequest,
) -> Result<Request<ReqBody>, PoolError> {
    validate_http_path(&req.path)?;
    let body: ReqBody = match &req.body {
        RequestBody::Empty => Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed(),
        RequestBody::Bytes(b) => Full::new(b.clone()).map_err(|never| match never {}).boxed(),
        RequestBody::File { path, len } => {
            let file = tokio::fs::File::open(path)
                .await
                .map_err(|e| PoolError::Io(format!("open upload source: {e}")))?;
            ReaderBody {
                file,
                remaining: *len,
                buf: vec![0u8; 64 * 1024],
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
