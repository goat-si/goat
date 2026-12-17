//! Packet transports: the real IPv4 multicast socket (Go's `ListenMulticastV4`) and an in-memory bus for hermetic
//! tests (Go's `MemoryBus`, `discovery.go:620-800`).

use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

use super::source::PacketSource;
use super::wire::{MULTICAST_ADDR_V4, MULTICAST_IPV4, PORT};

/// Packet I/O for an advertiser or browser. `recv_from` fails with `io::ErrorKind::ConnectionAborted` once the
/// transport is closed; loops stop on that error and retry on any other.
pub trait Transport: Send + Sync + 'static {
    /// Sends pkt to the multicast group (`dst` `None`) or to one source (a legacy unicast reply).
    fn send_to(
        &self,
        pkt: &[u8],
        dst: Option<&PacketSource>,
    ) -> impl Future<Output = io::Result<()>> + Send;
    /// Receives one packet into buf.
    fn recv_from(
        &self,
        buf: &mut [u8],
    ) -> impl Future<Output = io::Result<(usize, PacketSource)>> + Send;
}

fn closed_error() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "mdns: transport closed")
}

/// The pause before a receive loop reads again after a socket error other than the close (an ICMP-induced error, a
/// full buffer), so a lasting error does not spin a core.
pub(crate) const RECV_ERROR_BACKOFF: std::time::Duration = std::time::Duration::from_millis(10);

/// Resolves once the flag is true or its sender is gone. The borrow of the flag ends inside, so a `select!` branch
/// awaiting this keeps the enclosing future `Send`.
pub(crate) async fn until_true(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|v| *v).await;
}

/// Options of `MulticastTransport::listen_v4_with`.
#[derive(Debug, Clone, Copy, Default)]
pub struct MulticastOptions {
    /// The interface (by address) to join and send on; `None` lets the kernel choose, as Go's nil interface does.
    pub interface: Option<Ipv4Addr>,
    /// Whether this host's own sockets receive the packets sent. Go's `ListenMulticastUDP` turns this off
    /// (`net/udpsock_posix.go:273`), so two nodes on one host do not hear each other; only same-host tests turn it on.
    pub loopback: bool,
}

/// An IPv4 UDP socket bound to the wildcard address on port 5353 and joined to 224.0.0.251, with the socket options
/// Go's `net.ListenMulticastUDP` sets: `SO_REUSEADDR` (and `SO_REUSEPORT` on the BSDs), multicast loopback off.
#[derive(Debug)]
pub struct MulticastTransport {
    socket: UdpSocket,
    closed: watch::Sender<bool>,
}

impl MulticastTransport {
    /// Go's `mdns.ListenMulticastV4(nil)`. Must run inside a Tokio runtime.
    pub fn listen_v4() -> io::Result<Self> {
        Self::listen_v4_with(MulticastOptions::default())
    }

    /// Like `listen_v4`, with an interface and the loopback switch.
    pub fn listen_v4_with(opts: MulticastOptions) -> io::Result<Self> {
        use socket2::{Domain, Protocol, Socket, Type};
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        sock.set_reuse_address(true)?;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        ))]
        sock.set_reuse_port(true)?;
        sock.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT)).into())?;
        let iface = opts.interface.unwrap_or(Ipv4Addr::UNSPECIFIED);
        if opts.interface.is_some() {
            sock.set_multicast_if_v4(&iface)?;
        }
        sock.set_multicast_loop_v4(opts.loopback)?;
        sock.join_multicast_v4(&MULTICAST_IPV4, &iface)?;
        sock.set_nonblocking(true)?;
        let socket = UdpSocket::from_std(sock.into())?;
        Ok(Self {
            socket,
            closed: watch::channel(false).0,
        })
    }

    /// The bound local address.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Ends every pending and later `recv_from` with `ConnectionAborted`.
    pub fn close(&self) {
        self.closed.send_replace(true);
    }
}

impl Transport for MulticastTransport {
    async fn send_to(&self, pkt: &[u8], dst: Option<&PacketSource>) -> io::Result<()> {
        if *self.closed.borrow() {
            return Err(closed_error());
        }
        let to = match dst {
            None => MULTICAST_ADDR_V4,
            Some(PacketSource::Udp(sa)) => *sa,
            Some(PacketSource::Other(label)) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("mdns: no UDP address {label:?}"),
                ));
            }
        };
        self.socket.send_to(pkt, to).await.map(|_| ())
    }

    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, PacketSource)> {
        let mut closed = self.closed.subscribe();
        if *closed.borrow_and_update() {
            return Err(closed_error());
        }
        tokio::select! {
            r = self.socket.recv_from(buf) => r.map(|(n, from)| (n, PacketSource::Udp(from))),
            _ = until_true(&mut closed) => Err(closed_error()),
        }
    }
}

type Packet = (Vec<u8>, PacketSource);

struct Member {
    id: u64,
    addr: PacketSource,
    tx: mpsc::Sender<Packet>,
}

/// A deterministic in-memory multicast bus. A send to a member's address is unicast to it; any other send (the
/// group) reaches every other member. Each member's inbox holds 64 packets and drops the rest, as Go's does.
#[derive(Default)]
pub struct MemoryBus {
    members: Mutex<Vec<Member>>,
    next_id: AtomicU64,
}

impl std::fmt::Debug for MemoryBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryBus").finish_non_exhaustive()
    }
}

impl MemoryBus {
    /// An empty bus.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Attaches a member with a label address (a non-UDP source).
    pub fn join(self: &Arc<Self>, label: &str) -> MemoryTransport {
        self.join_with_addr(PacketSource::Other(label.to_owned()))
    }

    /// Attaches a member with an explicit address, for example a UDP address with an ephemeral port.
    pub fn join_with_addr(self: &Arc<Self>, addr: PacketSource) -> MemoryTransport {
        let (tx, rx) = mpsc::channel(64);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.lock().push(Member {
            id,
            addr: addr.clone(),
            tx,
        });
        MemoryTransport {
            bus: Arc::clone(self),
            id,
            addr,
            rx: tokio::sync::Mutex::new(rx),
            closed: watch::channel(false).0,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Member>> {
        self.members.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(&self, from: u64, from_addr: &PacketSource, dst: Option<&PacketSource>, pkt: &[u8]) {
        let members = self.lock();
        let unicast = dst.and_then(|d| members.iter().find(|m| m.id != from && &m.addr == d));
        let targets: Vec<&Member> = match unicast {
            Some(m) => vec![m],
            None => members.iter().filter(|m| m.id != from).collect(),
        };
        for m in targets {
            let _ = m.tx.try_send((pkt.to_vec(), from_addr.clone()));
        }
    }
}

/// One member of a `MemoryBus`.
pub struct MemoryTransport {
    bus: Arc<MemoryBus>,
    id: u64,
    addr: PacketSource,
    rx: tokio::sync::Mutex<mpsc::Receiver<Packet>>,
    closed: watch::Sender<bool>,
}

impl std::fmt::Debug for MemoryTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryTransport")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl MemoryTransport {
    /// This member's address on the bus.
    pub fn local_addr(&self) -> &PacketSource {
        &self.addr
    }

    /// Takes the next packet already in the inbox, without waiting.
    pub fn try_recv(&self) -> Option<(Vec<u8>, PacketSource)> {
        self.rx.try_lock().ok()?.try_recv().ok()
    }

    /// Detaches the member and ends pending reads.
    pub fn close(&self) {
        self.closed.send_replace(true);
        self.bus.lock().retain(|m| m.id != self.id);
    }
}

impl Transport for MemoryTransport {
    async fn send_to(&self, pkt: &[u8], dst: Option<&PacketSource>) -> io::Result<()> {
        if *self.closed.borrow() {
            return Err(closed_error());
        }
        self.bus.send(self.id, &self.addr, dst, pkt);
        Ok(())
    }

    async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, PacketSource)> {
        let mut closed = self.closed.subscribe();
        if *closed.borrow_and_update() {
            return Err(closed_error());
        }
        let mut rx = self.rx.lock().await;
        tokio::select! {
            p = rx.recv() => match p {
                Some((data, from)) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    Ok((n, from))
                }
                None => Err(closed_error()),
            },
            _ = until_true(&mut closed) => Err(closed_error()),
        }
    }
}
