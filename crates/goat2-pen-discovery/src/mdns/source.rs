//! RFC 6762 §6.7 / §11 on-link source checks (`pen/internal/mdns/discovery.go:900-990`) and the host's interface
//! prefixes they compare against (Go's `net.Interfaces` plus `Addrs`: `getifaddrs` on Unix, `GetAdaptersAddresses`
//! on Windows), cached for five seconds as Go caches them.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::record::is_valid_source_ip;
use super::wire::PORT;

const LOCAL_PREFIX_CACHE_TTL: Duration = Duration::from_secs(5);

/// When the interface prefixes were last read, and what they were.
type PrefixCache = Option<(std::time::Instant, Vec<Prefix>)>;

/// Where a packet came from. `Other` is a non-UDP test endpoint (Go's `MemoryBus` label addresses), which every
/// source check allows, as Go does for any `net.Addr` that is not a `*net.UDPAddr`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PacketSource {
    Udp(SocketAddr),
    Other(String),
}

/// An IP prefix, kept masked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Prefix {
    addr: IpAddr,
    bits: u8,
}

fn mask(addr: IpAddr, bits: u8) -> IpAddr {
    match addr {
        IpAddr::V4(v4) => {
            let m = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - bits)
            };
            IpAddr::V4((u32::from(v4) & m).into())
        }
        IpAddr::V6(v6) => {
            let m = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - bits)
            };
            IpAddr::V6((u128::from(v6) & m).into())
        }
    }
}

impl Prefix {
    /// The prefix of addr with bits leading bits, masked; `None` when bits is longer than the address.
    pub fn new(addr: IpAddr, bits: u8) -> Option<Self> {
        let max = if addr.is_ipv4() { 32 } else { 128 };
        (bits <= max).then(|| Prefix {
            addr: mask(addr, bits),
            bits,
        })
    }

    /// Whether ip is in the prefix; an address of the other family never is (Go's `netip.Prefix.Contains`).
    pub fn contains(&self, ip: IpAddr) -> bool {
        ip.is_ipv4() == self.addr.is_ipv4() && mask(ip, self.bits) == self.addr
    }
}

impl FromStr for Prefix {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let (a, b) = s
            .split_once('/')
            .ok_or_else(|| format!("prefix {s:?} has no length"))?;
        let addr: IpAddr = a.parse().map_err(|e| format!("prefix {s:?}: {e}"))?;
        let bits: u8 = b.parse().map_err(|e| format!("prefix {s:?}: {e}"))?;
        Prefix::new(addr, bits).ok_or_else(|| format!("prefix {s:?}: length out of range"))
    }
}

impl std::fmt::Display for Prefix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.addr, self.bits)
    }
}

const LINK_LOCAL_V6: Prefix = Prefix {
    addr: IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0)),
    bits: 10,
};

/// Whether src is a valid on-link mDNS packet source (`discovery.go:953`): non-UDP test sources are allowed; a UDP
/// source must be structurally valid and inside fe80::/10 or one of local_prefixes (the host's interface prefixes
/// when local_prefixes is empty).
pub fn is_valid_on_link_source(src: &PacketSource, local_prefixes: &[Prefix]) -> bool {
    let PacketSource::Udp(sa) = src else {
        return true;
    };
    let ip = sa.ip().to_canonical();
    if !is_valid_source_ip(ip) {
        return false;
    }
    if LINK_LOCAL_V6.contains(ip) {
        return true;
    }
    if local_prefixes.is_empty() {
        return cached_local_interface_prefixes()
            .iter()
            .any(|p| p.contains(ip));
    }
    local_prefixes.iter().any(|p| p.contains(ip))
}

/// Whether a query came from a legacy (ephemeral port) querier that gets a unicast reply (`discovery.go:1205`).
pub(crate) fn is_unicast_query_source(src: &PacketSource) -> bool {
    match src {
        PacketSource::Udp(sa) => sa.port() != 0 && sa.port() != PORT,
        PacketSource::Other(_) => false,
    }
}

/// The per-source rate-limit key: the unmapped IP of a UDP source (`discovery.go:895`).
pub(crate) fn source_rate_key(src: &PacketSource) -> String {
    match src {
        PacketSource::Udp(sa) => sa.ip().to_canonical().to_string(),
        PacketSource::Other(label) => format!("other:{label}"),
    }
}

fn cached_local_interface_prefixes() -> Vec<Prefix> {
    static CACHE: OnceLock<Mutex<PrefixCache>> = OnceLock::new();
    let mut g = CACHE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    if let Some((at, prefixes)) = g.as_ref()
        && now.duration_since(*at) < LOCAL_PREFIX_CACHE_TTL
    {
        return prefixes.clone();
    }
    let prefixes = local_interface_prefixes();
    *g = Some((now, prefixes.clone()));
    prefixes
}

/// The masked prefixes of every address on every interface that is up; empty when they cannot be read.
pub fn local_interface_prefixes() -> Vec<Prefix> {
    imp::local_interface_prefixes()
}

#[cfg(unix)]
mod imp {
    use std::mem::{offset_of, size_of};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::{Prefix, contiguous_prefix_len};

    const SIN: usize = size_of::<libc::sockaddr_in>();
    const SIN6: usize = size_of::<libc::sockaddr_in6>();

    /// The first N bytes of the sockaddr at sa, zero-filled past what it holds. On the BSDs a structure holds only
    /// `sa_len` bytes: `getifaddrs` hands out compact netmasks shorter than their family's struct (Apple Libinfo
    /// `getifaddrs.c` copies the rounded `sa_len`), and a missing tail is zero mask bits. Elsewhere getifaddrs gives
    /// the whole struct of the family.
    ///
    /// # Safety
    /// sa must be non-null and point to a sockaddr from getifaddrs that, off the BSDs, is at least N bytes long.
    unsafe fn bytes<const N: usize>(sa: *const libc::sockaddr) -> [u8; N] {
        let mut out = [0u8; N];
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        ))]
        // SAFETY: sa_len is the first byte of every BSD sockaddr, and getifaddrs never hands out an empty one.
        let held = usize::from(unsafe { (*sa).sa_len });
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        )))]
        let held = N;
        // SAFETY: at most the bytes the structure holds, and at most N, into a local of N bytes.
        unsafe { std::ptr::copy_nonoverlapping(sa.cast::<u8>(), out.as_mut_ptr(), held.min(N)) };
        out
    }

    /// One interface address and its mask's prefix length; `None` for another family, a missing mask or a mask
    /// that is not contiguous (Go's `IPNet.String` then has no prefix length and `netip.ParsePrefix` skips it).
    ///
    /// # Safety
    /// Both pointers are null or sockaddrs from the same getifaddrs entry.
    unsafe fn read(
        addr: *const libc::sockaddr,
        mask: *const libc::sockaddr,
    ) -> Option<(IpAddr, u32)> {
        if addr.is_null() || mask.is_null() {
            return None;
        }
        // SAFETY: addr is a full sockaddr of the family it names, so its family field is readable.
        match i32::from(unsafe { (*addr).sa_family }) {
            libc::AF_INET => {
                let at = offset_of!(libc::sockaddr_in, sin_addr);
                // SAFETY: an AF_INET address and its netmask are (at most) sockaddr_in sized.
                let (a, m) = unsafe { (bytes::<SIN>(addr), bytes::<SIN>(mask)) };
                let ip = u32::from_be_bytes(a[at..at + 4].try_into().ok()?);
                let bits = contiguous_prefix_len(
                    u32::from_be_bytes(m[at..at + 4].try_into().ok()?).into(),
                    32,
                )?;
                Some((IpAddr::V4(Ipv4Addr::from(ip)), bits))
            }
            libc::AF_INET6 => {
                let at = offset_of!(libc::sockaddr_in6, sin6_addr);
                // SAFETY: an AF_INET6 address and its netmask are (at most) sockaddr_in6 sized.
                let (a, m) = unsafe { (bytes::<SIN6>(addr), bytes::<SIN6>(mask)) };
                let ip: [u8; 16] = a[at..at + 16].try_into().ok()?;
                let bits = contiguous_prefix_len(
                    u128::from_be_bytes(m[at..at + 16].try_into().ok()?),
                    128,
                )?;
                Some((IpAddr::V6(Ipv6Addr::from(ip)), bits))
            }
            _ => None,
        }
    }

    pub(super) fn local_interface_prefixes() -> Vec<Prefix> {
        let mut out = Vec::new();
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills ifap with a list we free below with freeifaddrs.
        if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            // SAFETY: cur is a node of the list getifaddrs returned and stays valid until freeifaddrs.
            let ifa = unsafe { &*cur };
            cur = ifa.ifa_next;
            if ifa.ifa_flags & (libc::IFF_UP as libc::c_uint) == 0 {
                continue;
            }
            // SAFETY: ifa_addr and ifa_netmask are null or sockaddrs of this entry.
            let Some((addr, bits)) = (unsafe { read(ifa.ifa_addr, ifa.ifa_netmask) }) else {
                continue;
            };
            if let Some(p) = u8::try_from(bits).ok().and_then(|b| Prefix::new(addr, b)) {
                out.push(p);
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
        GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
    };

    use super::Prefix;

    /// The address of a unicast entry, read only when the entry says it holds the whole struct of its family.
    ///
    /// # Safety
    /// sa.lpSockaddr is null or points to sa.iSockaddrLength readable bytes.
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

    pub(super) fn local_interface_prefixes() -> Vec<Prefix> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        let mut filled: Option<Vec<u64>> = None;
        // Go's net.adapterAddresses also retries on ERROR_BUFFER_OVERFLOW with the size it reports.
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
        // Only a buffer GetAdaptersAddresses filled successfully is ever walked.
        let Some(buf) = filled else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut adapter = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !adapter.is_null() {
            // SAFETY: adapter is a node of the list GetAdaptersAddresses wrote into buf, which outlives the loop.
            let a = unsafe { &*adapter };
            adapter = a.Next;
            if a.OperStatus != IfOperStatusUp {
                continue;
            }
            let mut uni = a.FirstUnicastAddress;
            while !uni.is_null() {
                // SAFETY: uni is a node of the adapter's unicast list inside buf.
                let u = unsafe { &*uni };
                uni = u.Next;
                // SAFETY: Address describes a sockaddr of iSockaddrLength bytes inside buf.
                if let Some(addr) = unsafe { read(&u.Address) } {
                    if let Some(p) = Prefix::new(addr, u.OnLinkPrefixLength) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    pub(super) fn local_interface_prefixes() -> Vec<super::Prefix> {
        Vec::new()
    }
}

/// The prefix length of a netmask held in the low `width` bits of mask, when its ones are contiguous from the top.
#[cfg_attr(not(unix), allow(dead_code))]
fn contiguous_prefix_len(mask: u128, width: u32) -> Option<u32> {
    let shifted = mask << (128 - width);
    let ones = shifted.leading_ones();
    (shifted.count_ones() == ones).then_some(ones)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_mask_and_contain() {
        let p: Prefix = "10.1.2.3/8".parse().unwrap();
        assert_eq!(p.to_string(), "10.0.0.0/8");
        assert!(p.contains("10.200.0.1".parse().unwrap()));
        assert!(!p.contains("::ffff:10.0.0.1".parse().unwrap()));
        assert!("10.0.0.0/33".parse::<Prefix>().is_err());
    }

    #[test]
    fn on_link_rules() {
        let local = ["192.168.1.0/24".parse().unwrap()];
        let udp = |s: &str| PacketSource::Udp(s.parse().unwrap());
        assert!(is_valid_on_link_source(&udp("192.168.1.9:5353"), &local));
        assert!(is_valid_on_link_source(
            &udp("[::ffff:192.168.1.9]:5353"),
            &local
        ));
        assert!(is_valid_on_link_source(&udp("[fe80::1]:5353"), &local));
        assert!(!is_valid_on_link_source(&udp("192.168.2.9:5353"), &local));
        assert!(!is_valid_on_link_source(
            &udp("169.254.169.254:5353"),
            &["169.254.0.0/16".parse().unwrap()]
        ));
        assert!(is_valid_on_link_source(
            &PacketSource::Other("mem".into()),
            &local
        ));
    }

    #[test]
    fn netmasks_must_be_contiguous() {
        assert_eq!(contiguous_prefix_len(0xFFFF_FF00, 32), Some(24));
        assert_eq!(contiguous_prefix_len(0, 32), Some(0));
        assert_eq!(contiguous_prefix_len(0xFFFF_FFFF, 32), Some(32));
        assert_eq!(contiguous_prefix_len(0xFF00_FF00, 32), None);
        assert_eq!(contiguous_prefix_len(u128::MAX << 64, 128), Some(64));
    }

    #[test]
    fn the_host_has_interface_prefixes() {
        // Every host this runs on has at least a loopback interface that is up.
        assert!(
            local_interface_prefixes()
                .iter()
                .any(|p| p.contains("127.0.0.1".parse().unwrap()))
        );
    }
}
