//! Resolves a permitted host once and connects to the address that was checked.

use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use super::rules::{Target, TargetHost, is_public_address};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// For an address with another one behind it. A dead one must not use up the client's patience.
const NEXT_TIMEOUT: Duration = Duration::from_secs(3);
/// Addresses of one name that are tried before the proxy gives up.
const MAX_ATTEMPTS: usize = 4;

type Resolve = dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync;

/// Why no connection was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialError {
    /// The host's address is private, local, reserved or this machine's own.
    Refused,
    Unreachable,
}

/// Name lookup and address judgement. Tests replace both; everything else uses [Dialer::system].
pub struct Dialer {
    resolve: Box<Resolve>,
    permits: fn(IpAddr) -> bool,
}

impl std::fmt::Debug for Dialer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dialer")
    }
}

impl Dialer {
    pub fn system() -> Self {
        Self {
            // The final dot keeps the resolver from appending its search domains.
            resolve: Box::new(|name, port| {
                Ok((format!("{name}."), port).to_socket_addrs()?.collect())
            }),
            permits: |ip| is_public_address(ip) && !is_own_address(ip),
        }
    }

    #[cfg(test)]
    pub fn for_tests(
        resolve: impl Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync + 'static,
        permits: fn(IpAddr) -> bool,
    ) -> Self {
        Self {
            resolve: Box::new(resolve),
            permits,
        }
    }

    /// Connect to "target", which the rules already allow. The name is looked up exactly once. One address
    /// that must not be opened refuses the whole answer, so a mixed answer cannot be used to probe.
    pub fn open(&self, target: &Target) -> Result<TcpStream, DialError> {
        let addresses = match &target.host {
            TargetHost::Address(ip) => vec![SocketAddr::new(*ip, target.port)],
            TargetHost::Name(name) => {
                (self.resolve)(name, target.port).map_err(|_| DialError::Unreachable)?
            }
        };
        let addresses: Vec<SocketAddr> = addresses
            .into_iter()
            .map(|found| SocketAddr::new(found.ip().to_canonical(), target.port))
            .collect();
        if addresses.is_empty() {
            return Err(DialError::Unreachable);
        }
        if !addresses.iter().all(|address| (self.permits)(address.ip())) {
            return Err(DialError::Refused);
        }
        let tried = addresses.len().min(MAX_ATTEMPTS);
        for (at, address) in addresses.iter().take(tried).enumerate() {
            let patience = if at + 1 < tried {
                NEXT_TIMEOUT
            } else {
                CONNECT_TIMEOUT
            };
            let Ok(stream) = TcpStream::connect_timeout(address, patience) else {
                continue;
            };
            let (Ok(peer), Ok(local)) = (stream.peer_addr(), stream.local_addr()) else {
                continue;
            };
            let same_machine = local.ip().to_canonical() == peer.ip().to_canonical();
            if peer.ip().to_canonical() != address.ip()
                || (same_machine && !(self.permits)(local.ip()))
            {
                return Err(DialError::Refused);
            }
            return Ok(stream);
        }
        Err(DialError::Unreachable)
    }
}

/// Whether "ip" belongs to this machine. A name that points at the machine's own public address would
/// otherwise reach services that only trust local callers.
fn is_own_address(ip: IpAddr) -> bool {
    interface_addresses().contains(&ip) || routes_to_itself(ip)
}

/// Connecting a datagram socket sends nothing, but picks the source address. For an own address that is
/// the address itself.
fn routes_to_itself(ip: IpAddr) -> bool {
    let any = if ip.is_ipv4() { "0.0.0.0" } else { "::" };
    any.parse::<IpAddr>()
        .ok()
        .and_then(|any| UdpSocket::bind((any, 0)).ok())
        .and_then(|socket| {
            socket.connect((ip, 9)).ok()?;
            socket.local_addr().ok()
        })
        .is_some_and(|local| local.ip().to_canonical() == ip)
}

#[cfg(unix)]
fn interface_addresses() -> Vec<IpAddr> {
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: "list" is a valid out pointer.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return found;
    }
    let mut at = list;
    while !at.is_null() {
        // SAFETY: getifaddrs built a linked list that stays valid until freeifaddrs.
        let entry = unsafe { &*at };
        if !entry.ifa_addr.is_null() {
            // SAFETY: the family tells which structure the address really is.
            unsafe {
                match i32::from((*entry.ifa_addr).sa_family) {
                    libc::AF_INET => {
                        let v4 = entry.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                        found.push(IpAddr::from(v4.sin_addr.s_addr.to_ne_bytes()));
                    }
                    libc::AF_INET6 => {
                        let v6 = entry.ifa_addr.cast::<libc::sockaddr_in6>().read_unaligned();
                        found.push(IpAddr::from(v6.sin6_addr.s6_addr));
                    }
                    _ => {}
                }
            }
        }
        at = entry.ifa_next;
    }
    // SAFETY: frees the list getifaddrs made, once.
    unsafe { libc::freeifaddrs(list) };
    found
}

/// The datagram check alone decides elsewhere.
#[cfg(not(unix))]
fn interface_addresses() -> Vec<IpAddr> {
    Vec::new()
}
