//! Lets go of a client that stopped reading its socket (Linux).
//!
//! The connection loop writes and checks its heartbeat in one task. Once the kernel's buffers are full a write waits, and
//! while it waits nobody looks at the heartbeat: a frozen client then keeps its connection, its subscriptions and its
//! queue for as long as its socket is open. [DrainGuard] asks the kernel how much the client has confirmed
//! (tcpi_bytes_acked) once a second while a write waits, and ends the connection when that has not moved for as long
//! as the heartbeat allows. A client that reads only a few KB a second can look the same, because the kernel
//! confirms in steps of its buffer. It loses its connection too.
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
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};
use tokio::net::{TcpListener, TcpStream};

/// How often a waiting write asks the kernel.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// A second handle on a client's socket, to ask the kernel about it. The connection drops it with the socket.
#[derive(Clone, Debug)]
pub(crate) struct Probe(
    #[cfg(target_os = "linux")] std::sync::Arc<std::os::fd::OwnedFd>,
    #[cfg(not(target_os = "linux"))] std::convert::Infallible,
);

#[cfg(target_os = "linux")]
impl Probe {
    fn of(stream: &TcpStream) -> Option<Self> {
        use std::os::fd::AsFd as _;
        let socket = stream.as_fd().try_clone_to_owned().ok()?;
        Some(Self(std::sync::Arc::new(socket)))
    }

    /// Bytes the client has confirmed so far. None when this kernel does not say.
    fn acked(&self) -> Option<u64> {
        use std::os::fd::AsRawFd as _;
        // SAFETY: tcp_info is integers only, so all zeroes is a value of it.
        let mut info: libc::tcp_info = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::tcp_info>() as libc::socklen_t;
        // SAFETY: an open socket, and a buffer with its own size.
        let rc = unsafe {
            libc::getsockopt(
                self.0.as_raw_fd(),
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

#[cfg(not(target_os = "linux"))]
impl Probe {
    fn of(_: &TcpStream) -> Option<Self> {
        None
    }

    fn acked(&self) -> Option<u64> {
        match self.0 {}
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
    type Io = TcpStream;
    type Addr = UiPeer;

    async fn accept(&mut self) -> (TcpStream, UiPeer) {
        let (stream, addr) = self.0.accept().await;
        let probe = Probe::of(&stream);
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
    acked: u64,
    /// When acked last moved.
    since: Instant,
    ask: Pin<Box<tokio::time::Sleep>>,
}

impl<S> DrainGuard<S> {
    /// Without a probe this is the sink alone. A client gets limit without one confirmed byte.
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
        // A kernel that does not say leaves the write waiting as before.
        let Some(probe) = &self.probe else {
            return Poll::Pending;
        };
        let waiting = match &mut self.waiting {
            Some(waiting) => waiting,
            empty => {
                let Some(acked) = probe.acked() else {
                    self.probe = None;
                    return Poll::Pending;
                };
                empty.insert(Waiting {
                    acked,
                    since: Instant::now(),
                    ask: Box::pin(tokio::time::sleep(ASK_EVERY)),
                })
            }
        };
        loop {
            ready!(waiting.ask.as_mut().poll(cx));
            let Some(acked) = probe.acked() else {
                self.probe = None;
                return Poll::Pending;
            };
            if acked != waiting.acked {
                (waiting.acked, waiting.since) = (acked, Instant::now());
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
    struct Bytes(TcpStream, Vec<u8>);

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
        let host = host.unwrap().0;
        let probe = Probe::of(&host);
        let guard = DrainGuard::new(Bytes(host, Vec::new()), probe, limit, stalled);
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

    #[cfg(target_os = "linux")]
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
    async fn a_client_that_reads_slowly_gets_everything() {
        let (mut guard, mut client) =
            guarded(Duration::from_secs(2), Box::new(|_| Duration::ZERO)).await;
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
    async fn time_in_which_the_host_did_not_run_is_not_the_clients() {
        let (mut guard, _client) =
            guarded(Duration::from_secs(1), Box::new(|since| since.elapsed())).await;
        let written = tokio::time::timeout(Duration::from_secs(4), write_much(&mut guard)).await;
        assert!(written.is_err(), "the write ended");
    }
}
