//! This machine's interface addresses as Go's `net.Interfaces` plus `Addrs` list them (name, MTU, flags, every
//! address of an interface that is up), and the address of the default route.
//!
//! On Unix the list comes from `getifaddrs` (the MTU from `SIOCGIFMTU`, on Linux from sysfs); on Windows from
//! `GetAdaptersAddresses`, with Go's flag mapping (`interface_windows.go`: up and running when the adapter is up,
//! loopback for the software loopback type, point-to-point for PPP and tunnel adapters) and the adapter's friendly
//! name. The `Win32_NetworkManagement_IpHelper` feature of `windows-sys` comes with `goat2-pen-discovery`, which
//! reads the same table for its on-link checks; cargo unifies the features of the one `windows-sys` in the build.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/addrs.go` (`interfaceAddrs`, `collectIfaceAddrs`) and
//! `lanaddrs.go` (`defaultRouteAddr`).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use socket2::{Domain, Protocol, Socket, Type};

use super::rules::{IfaceAddr, unmap};

/// One interface as the OS lists it (Go's `sysIface`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SysIface {
    pub name: String,
    pub mtu: i32,
    pub up: bool,
    pub running: bool,
    pub loopback: bool,
    pub point_to_point: bool,
    pub addrs: Vec<IpAddr>,
}

/// `collectIfaceAddrs`: an interface that is down gives none; each address carries its interface's flags.
pub fn collect(ifaces: &[SysIface]) -> Vec<IfaceAddr> {
    let mut out = Vec::new();
    for i in ifaces.iter().filter(|i| i.up) {
        for a in &i.addrs {
            out.push(IfaceAddr {
                name: i.name.clone(),
                mtu: i.mtu,
                addr: unmap(*a),
                loopback: i.loopback,
                point_to_point: i.point_to_point,
                no_carrier: !i.running,
            });
        }
    }
    out
}

/// This machine's interface addresses (empty when they cannot be read).
pub fn system() -> Vec<IfaceAddr> {
    collect(&imp::interfaces())
}

/// `defaultRouteAddr`: the IPv4 address this machine would send from toward the internet; connecting a UDP socket
/// picks the route and sends nothing (192.0.2.1 is a documentation address). The socket is never bound by hand: the
/// connect gives it the route's source address and an ephemeral port, as Go's `DialUDP` does.
pub fn default_route_addr() -> Option<IpAddr> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).ok()?;
    s.connect(&SocketAddr::from((Ipv4Addr::new(192, 0, 2, 1), 9)).into())
        .ok()?;
    let ip = unmap(s.local_addr().ok()?.as_socket()?.ip());
    (!ip.is_unspecified()).then_some(ip)
}

#[cfg(unix)]
mod imp {
    use std::ffi::CStr;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::SysIface;

    /// The address of one `getifaddrs` entry, for the IPv4 and IPv6 families.
    ///
    /// # Safety
    /// `sa` is null or a sockaddr of the family it names, from a live getifaddrs list.
    unsafe fn read(sa: *const libc::sockaddr) -> Option<IpAddr> {
        if sa.is_null() {
            return None;
        }
        // SAFETY: a non-null sockaddr from getifaddrs has a readable family field.
        match i32::from(unsafe { (*sa).sa_family }) {
            libc::AF_INET => {
                // SAFETY: an AF_INET entry is a whole sockaddr_in.
                let sin = unsafe { std::ptr::read_unaligned(sa.cast::<libc::sockaddr_in>()) };
                Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(
                    sin.sin_addr.s_addr,
                ))))
            }
            libc::AF_INET6 => {
                // SAFETY: an AF_INET6 entry is a whole sockaddr_in6.
                let sin6 = unsafe { std::ptr::read_unaligned(sa.cast::<libc::sockaddr_in6>()) };
                Some(IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr)))
            }
            _ => None,
        }
    }

    #[cfg(target_os = "linux")]
    fn mtu(name: &str) -> i32 {
        std::fs::read_to_string(format!("/sys/class/net/{name}/mtu"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    #[cfg(not(target_os = "linux"))]
    fn mtu(name: &str) -> i32 {
        let bytes = name.as_bytes();
        if bytes.len() >= libc::IFNAMSIZ {
            return 0;
        }
        // SAFETY: a plain datagram socket, closed below.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
        if fd < 0 {
            return 0;
        }
        // SAFETY: ifreq is plain old data; zeroed is a valid value.
        let mut ifr: libc::ifreq = unsafe { std::mem::zeroed() };
        for (d, s) in ifr.ifr_name.iter_mut().zip(bytes) {
            *d = *s as libc::c_char;
        }
        // SAFETY: SIOCGIFMTU reads ifr_name and writes the MTU into ifr, which outlives the call.
        let rc = unsafe { libc::ioctl(fd, libc::SIOCGIFMTU, &mut ifr) };
        // SAFETY: fd is this function's socket.
        unsafe { libc::close(fd) };
        if rc < 0 {
            return 0;
        }
        // SAFETY: a successful SIOCGIFMTU wrote the MTU member of the union.
        unsafe { ifr.ifr_ifru.ifru_mtu }
    }

    pub(super) fn interfaces() -> Vec<SysIface> {
        let mut out: Vec<SysIface> = Vec::new();
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills ifap with a list freed below with freeifaddrs.
        if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            // SAFETY: cur is a node of the list getifaddrs returned, valid until freeifaddrs.
            let ifa = unsafe { &*cur };
            cur = ifa.ifa_next;
            if ifa.ifa_name.is_null() {
                continue;
            }
            // SAFETY: ifa_name is a NUL-terminated name inside the list.
            let name = unsafe { CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned();
            let flags = ifa.ifa_flags;
            let pos = match out.iter().position(|i| i.name == name) {
                Some(p) => p,
                None => {
                    out.push(SysIface {
                        mtu: mtu(&name),
                        up: flags & (libc::IFF_UP as libc::c_uint) != 0,
                        running: flags & (libc::IFF_RUNNING as libc::c_uint) != 0,
                        loopback: flags & (libc::IFF_LOOPBACK as libc::c_uint) != 0,
                        point_to_point: flags & (libc::IFF_POINTOPOINT as libc::c_uint) != 0,
                        name,
                        addrs: Vec::new(),
                    });
                    out.len() - 1
                }
            };
            // SAFETY: ifa_addr is null or a sockaddr of this entry.
            if let Some(ip) = unsafe { read(ifa.ifa_addr) } {
                out[pos].addrs.push(ip);
            }
        }
        // SAFETY: ifap came from getifaddrs and is freed once.
        unsafe { libc::freeifaddrs(ifap) };
        out
    }
}

#[cfg(windows)]
mod imp {
    use std::mem::size_of;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, IF_TYPE_PPP, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
    };

    use super::SysIface;

    /// # Safety
    /// `sa.lpSockaddr` is null or points to `sa.iSockaddrLength` readable bytes.
    unsafe fn read(sa: &SOCKET_ADDRESS) -> Option<IpAddr> {
        let len = usize::try_from(sa.iSockaddrLength).ok()?;
        if sa.lpSockaddr.is_null() || len < size_of::<SOCKADDR>() {
            return None;
        }
        let p = sa.lpSockaddr.cast_const();
        // SAFETY: at least a SOCKADDR is readable, and each family's struct is read only when len covers it.
        unsafe {
            match (*p).sa_family {
                AF_INET if len >= size_of::<SOCKADDR_IN>() => {
                    let sin = std::ptr::read_unaligned(p.cast::<SOCKADDR_IN>());
                    Some(IpAddr::V4(Ipv4Addr::from(
                        sin.sin_addr.S_un.S_addr.to_ne_bytes(),
                    )))
                }
                AF_INET6 if len >= size_of::<SOCKADDR_IN6>() => {
                    let sin6 = std::ptr::read_unaligned(p.cast::<SOCKADDR_IN6>());
                    Some(IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.u.Byte)))
                }
                _ => None,
            }
        }
    }

    /// A NUL-terminated UTF-16 string.
    ///
    /// # Safety
    /// `p` is null or a NUL-terminated UTF-16 string.
    unsafe fn wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut n = 0usize;
        // SAFETY: the string is NUL-terminated, so every index up to the NUL is readable.
        while unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        // SAFETY: n code units are readable.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
    }

    pub(super) fn interfaces() -> Vec<SysIface> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        let mut filled: Option<Vec<u64>> = None;
        for _ in 0..3 {
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            // SAFETY: buf holds size bytes, 8-byte aligned, as GetAdaptersAddresses requires.
            let rc = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_UNSPEC),
                    flags,
                    std::ptr::null(),
                    buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                    &mut size,
                )
            };
            match rc {
                0 => {
                    filled = Some(buf);
                    break;
                }
                ERROR_BUFFER_OVERFLOW => continue,
                _ => return Vec::new(),
            }
        }
        let Some(buf) = filled else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut adapter = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !adapter.is_null() {
            // SAFETY: adapter is a node of the list GetAdaptersAddresses wrote into buf, which outlives the loop.
            let a = unsafe { &*adapter };
            adapter = a.Next;
            let up = a.OperStatus == IfOperStatusUp;
            // SAFETY: FriendlyName is a NUL-terminated string inside buf.
            let name = unsafe { wide(a.FriendlyName) };
            let mut i = SysIface {
                name,
                mtu: i32::try_from(a.Mtu).unwrap_or(-1),
                up,
                running: up,
                loopback: a.IfType == IF_TYPE_SOFTWARE_LOOPBACK,
                point_to_point: a.IfType == IF_TYPE_PPP || a.IfType == IF_TYPE_TUNNEL,
                addrs: Vec::new(),
            };
            let mut uni = a.FirstUnicastAddress;
            while !uni.is_null() {
                // SAFETY: uni is a node of the adapter's unicast list inside buf.
                let u = unsafe { &*uni };
                uni = u.Next;
                // SAFETY: Address describes a sockaddr of iSockaddrLength bytes inside buf.
                if let Some(ip) = unsafe { read(&u.Address) } {
                    i.addrs.push(ip);
                }
            }
            out.push(i);
        }
        out
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    pub(super) fn interfaces() -> Vec<super::SysIface> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn down_interfaces_give_nothing_and_flags_carry_over() {
        let ifaces = [
            SysIface {
                name: "en0".into(),
                mtu: 1500,
                up: true,
                running: false,
                addrs: vec!["::ffff:10.0.0.1".parse().unwrap()],
                ..SysIface::default()
            },
            SysIface {
                name: "en1".into(),
                up: false,
                running: true,
                addrs: vec!["10.0.0.2".parse().unwrap()],
                ..SysIface::default()
            },
        ];
        let got = collect(&ifaces);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].addr, "10.0.0.1".parse::<IpAddr>().unwrap());
        assert!(got[0].no_carrier);
    }

    #[test]
    fn this_machine_lists_its_loopback() {
        let all = system();
        assert!(
            all.iter()
                .any(|a| a.loopback && a.addr == IpAddr::from(Ipv4Addr::LOCALHOST)),
            "{all:?}"
        );
    }
}
