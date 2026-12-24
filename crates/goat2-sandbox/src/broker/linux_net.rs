//! Network namespaces and the listeners in them.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::watch::ArmedWatch;
use super::{READY, failed};
use crate::egress_proxy::{Slot, Upload, accept_loop, no_ipv6, relay};
use crate::error::SandboxError;
use crate::linux::protect_ns::enter_user_namespace_with;
use crate::policy::{MAX_ALLOW_LOCAL_PORTS, NetworkPolicy};

pub use crate::linux::EGRESS_PROXY_PORT as PROXY_PORT;
/// Refusals of the private network itself, for example where user namespaces are blocked.
pub const NAMESPACE_STAGE: &str = "linux_network_namespace";
const MAX_FORWARDED: usize = 256;
const MAX_LISTENERS: usize = 2 * MAX_ALLOW_LOCAL_PORTS;

fn no_namespace(reason: impl std::fmt::Display) -> SandboxError {
    SandboxError::EnforcementFailed {
        stage: NAMESPACE_STAGE,
        detail: format!(
            "{reason}: named local ports and host lists need a private network, which takes an \
             unprivileged user namespace; allow them for goat2-sandbox-exec (on Ubuntu: an AppArmor profile with \
             userns, see kernel.apparmor_restrict_unprivileged_userns)"
        ),
    }
}

/// The loopback ports the program may connect to in its private network.
pub fn ports(network: &NetworkPolicy) -> Vec<u16> {
    match network {
        NetworkPolicy::LoopbackOnly { allow_local_ports }
        | NetworkPolicy::ProxyOnly {
            allow_local_ports, ..
        } => allow_local_ports.clone(),
        NetworkPolicy::Allowlist { .. } => vec![PROXY_PORT],
        NetworkPolicy::Deny => Vec::new(),
    }
}

/// Move this process into a network namespace that has nothing but a loopback interface.
pub(crate) fn enter_private_network() -> Result<(), SandboxError> {
    // SAFETY: a plain syscall without pointers; the launcher has one thread.
    if unsafe { libc::unshare(libc::CLONE_NEWNET) } != 0 {
        enter_user_namespace_with(libc::CLONE_NEWNET).map_err(no_namespace)?;
    }
    bring_loopback_up().map_err(|error| no_namespace(format!("no loopback interface ({error})")))
}

/// The kernel gives the interface 127.0.0.1 and ::1 when it comes up.
fn bring_loopback_up() -> io::Result<()> {
    let socket = new_socket(libc::AF_INET, libc::SOCK_DGRAM)?;
    // SAFETY: an all-zero ifreq is valid.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    for (to, from) in request.ifr_name.iter_mut().zip(b"lo") {
        *to = *from as libc::c_char;
    }
    request.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short;
    // SAFETY: the request outlives the call and names an interface.
    if unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFFLAGS as _, &request) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn new_socket(family: i32, kind: i32) -> io::Result<OwnedFd> {
    // SAFETY: returns a new descriptor.
    let fd = unsafe { libc::socket(family, kind | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor was just made and belongs to nobody else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Listen on 127.0.0.1 and ::1 for each of "ports" in this process's network namespace. "early": the interface may
/// not be up yet, because Bubblewrap insists on doing that itself.
pub(crate) fn bind_loopback(ports: &[u16], early: bool) -> Result<Vec<TcpListener>, SandboxError> {
    let mut listeners = Vec::new();
    for port in ports {
        for ip in [
            IpAddr::from(Ipv4Addr::LOCALHOST),
            IpAddr::from(Ipv6Addr::LOCALHOST),
        ] {
            match listen(SocketAddr::new(ip, *port), early) {
                Ok(listener) => listeners.push(listener),
                Err(error) if ip.is_ipv6() && no_ipv6(&error) => {}
                Err(error) => {
                    return Err(failed(format!(
                        "cannot listen on {ip} port {port}: {error}"
                    )));
                }
            }
        }
    }
    Ok(listeners)
}

fn listen(address: SocketAddr, early: bool) -> io::Result<TcpListener> {
    const IPV6_FREEBIND: i32 = 78;
    let on: i32 = 1;
    let set = |socket: &OwnedFd, level, name| {
        // SAFETY: passes one int of the size given.
        let rc = unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                level,
                name,
                (&raw const on).cast(),
                size_of::<i32>() as libc::socklen_t,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    let bind = |socket: &OwnedFd, address: *const libc::sockaddr, size: usize| {
        // SAFETY: "address" points at a socket address of "size" bytes for the whole call.
        let rc = unsafe {
            let rc = libc::bind(socket.as_raw_fd(), address, size as libc::socklen_t);
            if rc == 0 {
                libc::listen(socket.as_raw_fd(), 128)
            } else {
                rc
            }
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    let socket = match address {
        SocketAddr::V4(v4) => {
            let socket = new_socket(libc::AF_INET, libc::SOCK_STREAM)?;
            if early {
                set(&socket, libc::IPPROTO_IP, libc::IP_FREEBIND)?;
            }
            // SAFETY: an all-zero sockaddr_in is valid.
            let mut raw: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            raw.sin_family = libc::AF_INET as libc::sa_family_t;
            raw.sin_port = v4.port().to_be();
            raw.sin_addr.s_addr = u32::from_ne_bytes(v4.ip().octets());
            bind(&socket, (&raw const raw).cast(), size_of_val(&raw))?;
            socket
        }
        SocketAddr::V6(v6) => {
            let socket = new_socket(libc::AF_INET6, libc::SOCK_STREAM)?;
            set(&socket, libc::IPPROTO_IPV6, libc::IPV6_V6ONLY)?;
            if early {
                set(&socket, libc::IPPROTO_IPV6, IPV6_FREEBIND)?;
            }
            // SAFETY: an all-zero sockaddr_in6 is valid.
            let mut raw: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
            raw.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            raw.sin6_port = v6.port().to_be();
            raw.sin6_addr.s6_addr = v6.ip().octets();
            bind(&socket, (&raw const raw).cast(), size_of_val(&raw))?;
            socket
        }
    };
    Ok(TcpListener::from(socket))
}

/// Two connected sockets between processes of the launcher. On Linux they are close-on-exec from the start.
pub(crate) fn link() -> Result<(UnixStream, UnixStream), SandboxError> {
    UnixStream::pair().map_err(failed)
}

/// Room for the ancillary data of [MAX_LISTENERS] descriptors, aligned for its header.
type Ancillary = [u64; 80];

/// Pass the listeners to the process at the other end of "link".
pub(crate) fn send_listeners(
    link: &UnixStream,
    listeners: &[TcpListener],
) -> Result<(), SandboxError> {
    let fds: Vec<RawFd> = listeners.iter().map(AsRawFd::as_raw_fd).collect();
    if fds.is_empty() || fds.len() > MAX_LISTENERS {
        return Err(failed(format!("{} listeners cannot be passed", fds.len())));
    }
    let size = size_of_val(fds.as_slice());
    let mut control: Ancillary = [0; 80];
    let mut byte = [1u8];
    let mut data = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    // SAFETY: the message points at buffers that outlive the call, and "control" has room for MAX_LISTENERS
    // descriptors, which the length check above enforces.
    let sent = unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut data;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(size as u32) as _;
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(size as u32) as _;
        std::ptr::copy_nonoverlapping(fds.as_ptr().cast::<u8>(), libc::CMSG_DATA(header), size);
        libc::sendmsg(link.as_raw_fd(), &message, libc::MSG_NOSIGNAL)
    };
    if sent == 1 {
        Ok(())
    } else {
        Err(failed(format!(
            "cannot pass the listeners: {}",
            io::Error::last_os_error()
        )))
    }
}

/// Take the listeners from "link". Each must listen on a loopback address and one of "ports", so that nothing
/// else can ever be served.
fn receive_listeners(link: &UnixStream, ports: &[u16]) -> Result<Vec<TcpListener>, SandboxError> {
    link.set_read_timeout(Some(READY)).map_err(failed)?;
    let mut control: Ancillary = [0; 80];
    let mut byte = [0u8];
    let mut data = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut listeners = Vec::new();
    // SAFETY: the message points at buffers that outlive the calls. The kernel wrote the headers, and each
    // descriptor in them is new and belongs to this process.
    let (got, flags) = unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut data;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = size_of_val(&control) as _;
        let got = libc::recvmsg(link.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC);
        let mut header = if got > 0 {
            libc::CMSG_FIRSTHDR(&message)
        } else {
            std::ptr::null_mut()
        };
        while !header.is_null() {
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let bytes = (*header).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let first = libc::CMSG_DATA(header).cast::<RawFd>();
                for at in 0..bytes / size_of::<RawFd>() {
                    listeners.push(TcpListener::from_raw_fd(first.add(at).read_unaligned()));
                }
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
        (got, message.msg_flags)
    };
    if got != 1 || flags & libc::MSG_CTRUNC != 0 || listeners.is_empty() {
        return Err(failed("no listeners from the private network"));
    }
    for listener in &listeners {
        let address = listener.local_addr().map_err(failed)?;
        if !address.ip().is_loopback() || !ports.contains(&address.port()) {
            return Err(failed(format!("an unexpected listener on {address}")));
        }
    }
    Ok(listeners)
}

/// The launcher's side: the helper has the listeners and serves them.
pub(crate) fn wait_for_ready(link: &mut UnixStream) -> Result<(), SandboxError> {
    link.set_read_timeout(Some(READY)).map_err(failed)?;
    let mut answer = [0u8];
    link.read_exact(&mut answer)
        .map_err(|error| failed(format!("the network helper did not start: {error}")))
}

/// Where the helper gets its listeners from.
pub(crate) enum Listeners {
    /// The launcher opens them in its own new namespace.
    FromLauncher,
    /// The helper opens them in the namespace Bubblewrap made.
    InsideBwrap(HelperGate),
}

impl Listeners {
    pub(crate) fn descriptors(&self) -> Vec<RawFd> {
        match self {
            Self::FromLauncher => Vec::new(),
            Self::InsideBwrap(gate) => vec![gate.info.as_raw_fd(), gate.open.as_raw_fd()],
        }
    }

    pub(crate) fn collect(
        self,
        link: &UnixStream,
        ports: &[u16],
        watch: &ArmedWatch,
    ) -> Result<(Vec<TcpListener>, Option<HelperGate>), SandboxError> {
        match self {
            Self::FromLauncher => receive_listeners(link, ports).map(|listeners| (listeners, None)),
            Self::InsideBwrap(gate) => {
                let (child, listeners) = match gate.read_child(watch) {
                    Ok(child) => (Some(child), listen_beside(child, ports)),
                    Err(error) => (None, Err(error)),
                };
                match listeners {
                    Ok(listeners) => Ok((listeners, Some(gate))),
                    Err(error) => {
                        // Bubblewrap takes a closed gate for an open one, so it has to go first.
                        if let Some(child) = child {
                            // SAFETY: signals the process Bubblewrap named, which waits at the gate.
                            unsafe { libc::kill(child, libc::SIGKILL) };
                        }
                        watch.kill();
                        watch.gone_within(5000);
                        Err(error)
                    }
                }
            }
        }
    }
}

/// The descriptors Bubblewrap gets as --info-fd and --block-fd.
#[derive(Debug)]
pub struct BwrapGate {
    pub(crate) info: OwnedFd,
    pub(crate) wait: OwnedFd,
}

/// The helper's ends of the same pipes.
#[derive(Debug)]
pub(crate) struct HelperGate {
    info: OwnedFd,
    open: OwnedFd,
}

pub(crate) fn bwrap_gate() -> Result<(BwrapGate, HelperGate), SandboxError> {
    let new_pipe = || {
        let mut ends = [0; 2];
        // SAFETY: writes two new descriptors into the array.
        if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(failed(io::Error::last_os_error()));
        }
        // SAFETY: both were just made and belong to nobody else.
        Ok(unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) })
    };
    let (info_read, info_write) = new_pipe()?;
    let (wait, open) = new_pipe()?;
    Ok((
        BwrapGate {
            info: info_write,
            wait,
        },
        HelperGate {
            info: info_read,
            open,
        },
    ))
}

#[derive(serde::Deserialize)]
struct BwrapInfo {
    #[serde(rename = "child-pid")]
    child_pid: libc::pid_t,
    #[serde(rename = "net-namespace")]
    net_namespace: Option<u64>,
}

impl HelperGate {
    /// Let the program start.
    pub(crate) fn open(self) -> io::Result<()> {
        std::fs::File::from(self.open).write_all(b"1")
    }

    /// The process that will become the program, checked to live in a network of its own.
    fn read_child(&self, watch: &ArmedWatch) -> Result<libc::pid_t, SandboxError> {
        let deadline = Instant::now() + READY;
        let mut said = Vec::new();
        let info: BwrapInfo = loop {
            if Instant::now() > deadline || watch.gone_within(0) || said.len() > 4096 {
                return Err(failed("Bubblewrap did not describe its sandbox"));
            }
            let mut poll = libc::pollfd {
                fd: self.info.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: polls one live descriptor.
            if unsafe { libc::poll(&mut poll, 1, 100) } != 1 {
                continue;
            }
            let mut chunk = [0u8; 1024];
            // SAFETY: reads into a buffer of the size given.
            let got = unsafe {
                libc::read(
                    self.info.as_raw_fd(),
                    chunk.as_mut_ptr().cast(),
                    chunk.len(),
                )
            };
            if got <= 0 {
                return Err(failed("Bubblewrap closed its description early"));
            }
            said.extend_from_slice(&chunk[..got as usize]);
            if let Ok(info) = serde_json::from_slice(&said) {
                break info;
            }
        };
        let theirs = namespace_inode(&format!("/proc/{}/ns/net", info.child_pid))?;
        if info.child_pid <= 1
            || theirs == namespace_inode("/proc/self/ns/net")?
            || info.net_namespace.is_some_and(|named| named != theirs)
        {
            return Err(failed("Bubblewrap's program has no network of its own"));
        }
        Ok(info.child_pid)
    }
}

fn namespace_inode(path: &str) -> Result<u64, SandboxError> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .map(|meta| meta.ino())
        .map_err(|error| failed(format!("cannot look at {path}: {error}")))
}

/// Open the listeners in the network namespace of "child". A process cannot come back from another user
/// namespace, so a short-lived one goes there and sends the listeners over a Unix socket.
fn listen_beside(child: libc::pid_t, ports: &[u16]) -> Result<Vec<TcpListener>, SandboxError> {
    let network = std::fs::File::open(format!("/proc/{child}/ns/net")).map_err(failed)?;
    let own_user = namespace_inode("/proc/self/ns/user")?;
    let (here, there) = link()?;
    // SAFETY: the helper still has one thread here.
    let visitor = unsafe { libc::fork() };
    if visitor < 0 {
        return Err(failed(io::Error::last_os_error()));
    }
    if visitor == 0 {
        let done = enter_network_of(&network, own_user)
            .and_then(|()| bind_loopback(ports, true))
            .and_then(|listeners| send_listeners(&there, &listeners));
        // SAFETY: ends this process at once.
        unsafe { libc::_exit(i32::from(done.is_err())) }
    }
    drop(there);
    let listeners = receive_listeners(&here, ports);
    let mut status = 0;
    // SAFETY: waits for the child made above, which only binds and sends.
    unsafe { libc::waitpid(visitor, &mut status, 0) };
    listeners
}

fn enter_network_of(network: &std::fs::File, own_user: u64) -> Result<(), SandboxError> {
    use std::os::unix::fs::MetadataExt;
    /// _IO(0xb7, 1): the user namespace that owns a namespace.
    const NS_GET_USERNS: u32 = 0xb701;
    let last = |what: &str| failed(format!("{what}: {}", io::Error::last_os_error()));
    // SAFETY: returns a new descriptor for a namespace.
    let owner = unsafe { libc::ioctl(network.as_raw_fd(), NS_GET_USERNS as _) };
    if owner < 0 {
        return Err(last("cannot find the owner of Bubblewrap's network"));
    }
    // SAFETY: the descriptor was just made and belongs to nobody else.
    let owner = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(owner) });
    // Entering the namespace one is in already is an error (Bubblewrap started by root makes none).
    if owner.metadata().map_err(failed)?.ino() != own_user {
        // SAFETY: a plain syscall on a live descriptor; this process has one thread.
        if unsafe { libc::setns(owner.as_raw_fd(), libc::CLONE_NEWUSER) } != 0 {
            return Err(last("cannot enter Bubblewrap's user namespace"));
        }
    }
    // SAFETY: as above.
    if unsafe { libc::setns(network.as_raw_fd(), libc::CLONE_NEWNET) } != 0 {
        return Err(last("cannot enter Bubblewrap's network"));
    }
    Ok(())
}

/// The server at "address", or at the other loopback address with the same port. The program's connection is accepted
/// either way, so a client that tries ::1 first would never get to a server that only listens on 127.0.0.1.
fn connect_loopback(address: SocketAddr) -> Option<TcpStream> {
    let other: IpAddr = if address.is_ipv4() {
        Ipv6Addr::LOCALHOST.into()
    } else {
        Ipv4Addr::LOCALHOST.into()
    };
    [address, SocketAddr::new(other, address.port())]
        .iter()
        .find_map(|address| TcpStream::connect_timeout(address, Duration::from_secs(5)).ok())
}

/// Forwards each connection to the same port on this machine's loopback.
pub(crate) struct Forwarder {
    open: Arc<AtomicUsize>,
}

impl Forwarder {
    pub(crate) fn new() -> Self {
        Self {
            open: Arc::default(),
        }
    }

    pub(crate) fn active(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }

    pub(crate) fn serve(&self, listeners: Vec<TcpListener>) -> io::Result<()> {
        for listener in listeners {
            let address = listener.local_addr()?;
            let open = Arc::clone(&self.open);
            std::thread::Builder::new().spawn(move || {
                accept_loop(&listener, &AtomicBool::new(false), |client| {
                    let Some(slot) = Slot::take(&open, MAX_FORWARDED) else {
                        return;
                    };
                    let _ = std::thread::Builder::new().spawn(move || {
                        let _slot = slot;
                        if let Some(server) = connect_loopback(address) {
                            let _ = relay(&client, &server, Upload::Tunnel);
                        }
                    });
                });
            })?;
        }
        Ok(())
    }
}
