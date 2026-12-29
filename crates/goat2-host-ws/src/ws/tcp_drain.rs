//! Lets go of a client that stopped reading its socket.
//!
//! The connection loop writes and checks its heartbeat in one task. Once the kernel's buffers are full a write waits, and
//! while it waits nobody looks at the heartbeat: a frozen client then keeps its connection, its subscriptions and its
//! queue for as long as its socket is open. [DrainGuard] looks once a second, while a write waits, at how far the client
//! has come, and ends the connection when that has not moved for as long as the heartbeat allows. On Linux it is what the
//! client has confirmed (tcpi_bytes_acked). A client that reads only a few KB a second can look the same, because the
//! kernel confirms in steps of its buffer. It loses its connection too. Elsewhere it is what the kernel has taken from
//! this host ([Counted]): once its buffers are full it takes more only when the client reads.
//!
//! Only the UI port has TCP sockets of its own here. Phones and other machines come through Pen.

use axum::{
    Router,
    extract::{ConnectInfo, Request, connect_info::Connected, ws::Message},
    middleware::map_request,
    serve::{IncomingStream, Listener, TapIo},
};
use futures_util::Sink;
use goat2_host_kit::net::with_tcp_nodelay;
use std::{
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};

/// How often a waiting write looks at the client's progress.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// A client's socket that counts the bytes the kernel took from this host.
pub struct Counted {
    stream: TcpStream,
    taken: Arc<AtomicU64>,
}

impl Counted {
    fn new(stream: TcpStream) -> Self {
        let taken = Arc::default();
        Self { stream, taken }
    }

    fn count(&self, written: Poll<std::io::Result<usize>>) -> Poll<std::io::Result<usize>> {
        if let Poll::Ready(Ok(n)) = &written {
            self.taken.fetch_add(*n as u64, Ordering::Relaxed);
        }
        written
    }
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Counted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.count(written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        self.count(written)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// How far a client has come with what this host wrote. On Linux it holds a second handle on the socket, which the
/// connection drops with the socket.
#[derive(Clone, Debug)]
pub(crate) struct Probe {
    taken: Arc<AtomicU64>,
    #[cfg(target_os = "linux")]
    socket: Option<Arc<std::os::fd::OwnedFd>>,
}

impl Probe {
    fn of(client: &Counted) -> Self {
        #[cfg(target_os = "linux")]
        use std::os::fd::AsFd as _;
        Self {
            taken: client.taken.clone(),
            #[cfg(target_os = "linux")]
            socket: (client.stream.as_fd().try_clone_to_owned().ok()).map(Arc::new),
        }
    }

    /// A number that moves while the client reads.
    fn progress(&self) -> u64 {
        #[cfg(target_os = "linux")]
        if let Some(acked) = self.acked() {
            return acked;
        }
        self.taken.load(Ordering::Relaxed)
    }
}

#[cfg(target_os = "linux")]
impl Probe {
    /// Bytes the client has confirmed so far. None when this kernel does not say.
    fn acked(&self) -> Option<u64> {
        use std::os::fd::AsRawFd as _;
        // SAFETY: tcp_info is integers only, so all zeroes is a value of it.
        let mut info: libc::tcp_info = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::tcp_info>() as libc::socklen_t;
        // SAFETY: an open socket, and a buffer with its own size.
        let rc = unsafe {
            libc::getsockopt(
                self.socket.as_ref()?.as_raw_fd(),
                libc::IPPROTO_TCP,
                libc::TCP_INFO,
                (&raw mut info).cast(),
                &raw mut len,
            )
        };
        // An older kernel fills in less.
        let needed = std::mem::offset_of!(libc::tcp_info, tcpi_bytes_acked) + size_of::<u64>();
        (rc == 0 && len as usize >= needed).then_some(info.tcpi_bytes_acked)
    }
}

/// What the UI port knows about a connection: the peer's address and its socket.
#[derive(Clone, Debug)]
pub struct UiPeer {
    addr: SocketAddr,
    pub(crate) probe: Option<Probe>,
}

/// The UI port: it hands out each connection with its [UiPeer].
struct UiListener(TapIo<TcpListener, fn(&mut TcpStream)>);

impl Listener for UiListener {
    type Io = Counted;
    type Addr = UiPeer;

    async fn accept(&mut self) -> (Counted, UiPeer) {
        let (stream, addr) = self.0.accept().await;
        let stream = Counted::new(stream);
        let probe = Some(Probe::of(&stream));
        (stream, UiPeer { addr, probe })
    }

    fn local_addr(&self) -> std::io::Result<UiPeer> {
        let addr = self.0.local_addr()?;
        Ok(UiPeer { addr, probe: None })
    }
}

impl Connected<IncomingStream<'_, UiListener>> for UiPeer {
    fn connect_info(stream: IncomingStream<'_, UiListener>) -> Self {
        stream.remote_addr().clone()
    }
}

/// Serves the UI port. Every handler finds the peer's address as ConnectInfo<SocketAddr>.
pub async fn serve(listener: TcpListener, app: Router) -> std::io::Result<()> {
    let app = app.layer(map_request(async |mut request: Request| {
        if let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<UiPeer>>() {
            let addr = peer.addr;
            request.extensions_mut().insert(ConnectInfo(addr));
        }
        request
    }));
    let service = app.into_make_service_with_connect_info::<UiPeer>();
    axum::serve(UiListener(with_tcp_nodelay(listener)), service).await
}

/// Time out of the given stretch in which this host itself did not run.
type StalledSince = Box<dyn Fn(Instant) -> Duration + Send>;

/// A client's sink that fails once the client has stopped reading.
pub(super) struct DrainGuard<S> {
    sink: S,
    probe: Option<Probe>,
    limit: Duration,
    stalled: StalledSince,
    waiting: Option<Waiting>,
}

/// A write that has to wait.
struct Waiting {
    progress: u64,
    /// When progress last moved.
    since: Instant,
    ask: Pin<Box<tokio::time::Sleep>>,
}

impl<S> DrainGuard<S> {
    /// Without a probe this is the sink alone. A client gets limit without any progress.
    pub(super) fn new(
        sink: S,
        probe: Option<Probe>,
        limit: Duration,
        stalled: StalledSince,
    ) -> Self {
        Self {
            sink,
            probe,
            limit,
            stalled,
            waiting: None,
        }
    }

    /// Follows one answer of the sink: a write that waits is watched until it goes through.
    fn watch(
        &mut self,
        cx: &mut Context<'_>,
        written: Poll<Result<(), axum::Error>>,
    ) -> Poll<Result<(), axum::Error>> {
        if written.is_ready() {
            self.waiting = None;
            return written;
        }
        let Some(probe) = &self.probe else {
            return Poll::Pending;
        };
        let waiting = self.waiting.get_or_insert_with(|| Waiting {
            progress: probe.progress(),
            since: Instant::now(),
            ask: Box::pin(tokio::time::sleep(ASK_EVERY)),
        });
        loop {
            ready!(waiting.ask.as_mut().poll(cx));
            let progress = probe.progress();
            if progress != waiting.progress {
                (waiting.progress, waiting.since) = (progress, Instant::now());
            }
            let silent = waiting.since.elapsed();
            if silent >= self.limit
                && silent.saturating_sub((self.stalled)(waiting.since)) >= self.limit
            {
                tracing::info!(
                    silent_ms = silent.as_millis() as u64,
                    "client stopped reading, connection closed"
                );
                return Poll::Ready(Err(axum::Error::new(std::io::Error::from(
                    std::io::ErrorKind::TimedOut,
                ))));
            }
            waiting
                .ask
                .as_mut()
                .reset(tokio::time::Instant::now() + ASK_EVERY);
        }
    }
}

impl<S: Sink<Message, Error = axum::Error> + Unpin> Sink<Message> for DrainGuard<S> {
    type Error = axum::Error;

    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), axum::Error>> {
        let written = Pin::new(&mut self.sink).poll_ready(cx);
        self.watch(cx, written)
    }

    fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), axum::Error> {
        Pin::new(&mut self.sink).start_send(message)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), axum::Error>> {
        let written = Pin::new(&mut self.sink).poll_flush(cx);
        self.watch(cx, written)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), axum::Error>> {
        let written = Pin::new(&mut self.sink).poll_close(cx);
        self.watch(cx, written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    async fn served(app: Router) -> SocketAddr {
        let listener = super::super::test_listener();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { serve(listener, app).await.unwrap() });
        addr
    }

    #[tokio::test]
    async fn a_handler_still_finds_the_address_of_its_caller() {
        let app = Router::new().route(
            "/",
            axum::routing::get(async |ConnectInfo(addr): ConnectInfo<SocketAddr>| addr.to_string()),
        );
        let mut client = TcpStream::connect(served(app).await).await.unwrap();
        client
            .write_all(b"GET / HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut answer = String::new();
        // The end of the answer also shows that the second handle does not hold the connection open.
        tokio::time::timeout(Duration::from_secs(10), client.read_to_string(&mut answer))
            .await
            .unwrap()
            .unwrap();
        let own = client.local_addr().unwrap().to_string();
        assert!(answer.ends_with(&own), "{answer}");
    }

    /// Raw bytes to a client over a real socket, as the WebSocket under the guard writes them.
    struct Bytes(Counted, Vec<u8>);

    impl Sink<Message> for Bytes {
        type Error = axum::Error;
        fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), axum::Error>> {
            self.poll_flush(cx)
        }
        fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), axum::Error> {
            self.1.extend_from_slice(&message.into_data());
            Ok(())
        }
        fn poll_flush(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<Result<(), axum::Error>> {
            let Self(socket, left) = &mut *self;
            while !left.is_empty() {
                let n = ready!(tokio::io::AsyncWrite::poll_write(
                    Pin::new(&mut *socket),
                    cx,
                    left
                ));
                left.drain(..n.map_err(axum::Error::new)?);
            }
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), axum::Error>> {
            self.poll_flush(cx)
        }
    }

    async fn guarded(limit: Duration, stalled: StalledSince) -> (DrainGuard<Bytes>, TcpStream) {
        let listener = super::super::test_listener();
        let client = tokio::net::TcpSocket::new_v4().unwrap();
        client.set_recv_buffer_size(4096).unwrap();
        let addr = listener.local_addr().unwrap();
        let (client, host) = tokio::join!(client.connect(addr), listener.accept());
        let host = Counted::new(host.unwrap().0);
        let probe = Probe::of(&host);
        let guard = DrainGuard::new(Bytes(host, Vec::new()), Some(probe), limit, stalled);
        (guard, client.unwrap())
    }

    /// Writes 4 MB. The kernel holds well under 1 MB of it.
    async fn write_much(guard: &mut DrainGuard<Bytes>) -> Result<(), axum::Error> {
        use futures_util::SinkExt as _;
        for _ in 0..64 {
            guard
                .send(Message::Binary(vec![7; 64 * 1024].into()))
                .await?;
        }
        Ok(())
    }

    /// As on a system whose kernel does not say what the client confirmed.
    fn only_count(guard: &mut DrainGuard<Bytes>) {
        #[cfg(target_os = "linux")]
        if let Some(probe) = &mut guard.probe {
            probe.socket = None;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = guard;
    }

    #[tokio::test]
    async fn a_client_that_stops_reading_ends_the_write() {
        let (mut guard, _client) =
            guarded(Duration::from_secs(2), Box::new(|_| Duration::ZERO)).await;
        let started = Instant::now();
        let written = tokio::time::timeout(Duration::from_secs(20), write_much(&mut guard)).await;
        assert!(written.expect("the write still waits").is_err());
        assert!(started.elapsed() >= Duration::from_secs(2));
    }

    #[tokio::test]
    async fn a_client_that_stops_reading_ends_the_write_without_the_kernels_word() {
        let (mut guard, _client) =
            guarded(Duration::from_secs(2), Box::new(|_| Duration::ZERO)).await;
        only_count(&mut guard);
        let written = tokio::time::timeout(Duration::from_secs(20), write_much(&mut guard)).await;
        assert!(written.expect("the write still waits").is_err());
    }

    async fn read_slowly(mut guard: DrainGuard<Bytes>, mut client: TcpStream) {
        let reading = tokio::spawn(async move {
            let (mut buffer, mut got) = (vec![0; 512 * 1024], 0);
            while got < 64 * 64 * 1024 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                got += client.read(&mut buffer).await.unwrap();
            }
        });
        write_much(&mut guard).await.unwrap();
        reading.await.unwrap();
    }

    #[tokio::test]
    async fn a_client_that_reads_slowly_gets_everything() {
        let limit = Duration::from_secs(2);
        let (guard, client) = guarded(limit, Box::new(|_| Duration::ZERO)).await;
        read_slowly(guard, client).await;
        let (mut guard, client) = guarded(limit, Box::new(|_| Duration::ZERO)).await;
        only_count(&mut guard);
        read_slowly(guard, client).await;
    }

    #[tokio::test]
    async fn time_in_which_the_host_did_not_run_is_not_the_clients() {
        let (mut guard, _client) =
            guarded(Duration::from_secs(1), Box::new(|since| since.elapsed())).await;
        let written = tokio::time::timeout(Duration::from_secs(4), write_much(&mut guard)).await;
        assert!(written.is_err(), "the write ended");
    }
}
