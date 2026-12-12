//! OS-level post-connect TCP 4-tuple socket ownership verification for loopback OAuth callbacks.
//!
//! Eliminates check-then-connect TOCTOU races: the caller opens the TCP connection FIRST (writing
//! zero bytes), obtains `(our_local_addr, peer_addr)`, and verifies that the connected peer socket
//! belongs to the provider flow's child process (or its process group) BEFORE writing a single byte
//! of the OAuth authorization code.

use std::net::SocketAddr;

/// Process identity of the provider sign-in CLI expected to own the loopback callback listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListenerOwner {
    /// Direct child PID of the login CLI (e.g. `codex`, `claude`, `grok`, `cursor-agent`).
    pub pid: u32,
    /// Optional process group ID when the login CLI leads its own process group and may spawn a
    /// helper subprocess that holds the HTTP callback listener.
    pub pgid: Option<u32>,
}

/// Outcome of verifying who owns the connected peer endpoint `(peer_addr -> our_local_addr)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipCheck {
    /// Proven: the child PID (or a member of its process group) owns the established peer socket
    /// (or owns the listening socket on that exact address family & port with no foreign holder).
    Verified,
    /// Proven: a different process outside the child's process group holds the peer socket.
    ForeignOwner,
    /// The child owns the listening socket, or the connection is still in the kernel accept queue;
    /// caller may retry briefly before failing closed.
    PendingAccept,
    /// Ownership could not be verified on this OS or process table was inaccessible (fail closed).
    Unverifiable,
}

/// Returns true when the current OS implements post-connect TCP 4-tuple socket ownership
/// verification (macOS `libproc`, Linux `/proc`). Unsupported OSes fail closed.
pub fn owner_verification_supported() -> bool {
    cfg!(any(target_os = "macos", target_os = "linux"))
}

/// Verify that the peer side of the established loopback TCP connection `(our_local, peer)` is
/// owned by `owner`.
pub fn verify_connected_peer_owner(
    our_local: SocketAddr,
    peer: SocketAddr,
    owner: ListenerOwner,
) -> OwnershipCheck {
    if owner.pid == 0 {
        return OwnershipCheck::Unverifiable;
    }
    #[cfg(target_os = "macos")]
    {
        macos::verify(our_local, peer, owner)
    }
    #[cfg(target_os = "linux")]
    {
        linux::verify(our_local, peer, owner)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (our_local, peer, owner);
        OwnershipCheck::Unverifiable
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    use super::{ListenerOwner, OwnershipCheck};

    const PROC_PIDLISTFDS: libc::c_int = 1;
    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const PROX_FDTYPE_SOCKET: u32 = 2;
    const PROC_PGRP_ONLY: u32 = 2;
    const SOCKINFO_TCP: i32 = 2;
    const INI_IPV4: u8 = 0x1;
    const INI_IPV6: u8 = 0x2;
    const TSI_S_LISTEN: i32 = 1;
    const TSI_S_ESTABLISHED: i32 = 4;

    // Stable macOS XNU `struct socket_fdinfo` layout (arm64 & x86_64, 792 bytes).
    const SOCKET_FDINFO_SIZE: usize = 792;
    const OFF_SOI_KIND: usize = 256;
    const OFF_INSI_FPORT: usize = 264;
    const OFF_INSI_LPORT: usize = 268;
    const OFF_INSI_VFLAG: usize = 288;
    const OFF_INSI_FADDR_V6: usize = 296;
    const OFF_INSI_FADDR_V4: usize = 308;
    const OFF_INSI_LADDR_V6: usize = 312;
    const OFF_INSI_LADDR_V4: usize = 324;
    const OFF_TCPSI_STATE: usize = 344;

    #[repr(C, align(8))]
    struct RawSocketFdInfo([u8; SOCKET_FDINFO_SIZE]);

    fn read_i32(buf: &[u8; SOCKET_FDINFO_SIZE], off: usize) -> i32 {
        i32::from_ne_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    }

    fn pids_in_owner(owner: ListenerOwner) -> Vec<libc::c_int> {
        let mut pids = vec![owner.pid as libc::c_int];
        if let Some(pgid) = owner.pgid.filter(|&g| g > 0) {
            // SAFETY: proc_listpids with null buffer returns required byte size.
            let needed =
                unsafe { libc::proc_listpids(PROC_PGRP_ONLY, pgid, std::ptr::null_mut(), 0) };
            if needed > 0 {
                let cap = (needed as usize / std::mem::size_of::<libc::c_int>()).saturating_add(16);
                let mut buf = vec![0 as libc::c_int; cap];
                // SAFETY: buf has cap * size_of::<c_int>() writable bytes.
                let bytes = unsafe {
                    libc::proc_listpids(
                        PROC_PGRP_ONLY,
                        pgid,
                        buf.as_mut_ptr().cast(),
                        (buf.len() * std::mem::size_of::<libc::c_int>()) as libc::c_int,
                    )
                };
                if bytes > 0 {
                    let count = bytes as usize / std::mem::size_of::<libc::c_int>();
                    for &p in &buf[..count.min(buf.len())] {
                        if p > 0 && !pids.contains(&p) {
                            pids.push(p);
                        }
                    }
                }
            }
        }
        pids
    }

    fn all_user_pids() -> Vec<libc::c_int> {
        // SAFETY: proc_listpids(PROC_ALL_PIDS=1) queries active PIDs.
        let needed = unsafe { libc::proc_listpids(1, 0, std::ptr::null_mut(), 0) };
        if needed <= 0 {
            return Vec::new();
        }
        let cap = (needed as usize / std::mem::size_of::<libc::c_int>()).saturating_add(32);
        let mut buf = vec![0 as libc::c_int; cap];
        // SAFETY: buf has valid writable length.
        let bytes = unsafe {
            libc::proc_listpids(
                1,
                0,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<libc::c_int>()) as libc::c_int,
            )
        };
        if bytes <= 0 {
            return Vec::new();
        }
        let count = bytes as usize / std::mem::size_of::<libc::c_int>();
        buf[..count.min(buf.len())]
            .iter()
            .copied()
            .filter(|&p| p > 0)
            .collect()
    }

    #[derive(Default)]
    struct PidSocketMatch {
        owns_established: bool,
        owns_listen: bool,
    }

    fn inspect_pid(pid: libc::c_int, our_local: SocketAddr, peer: SocketAddr) -> PidSocketMatch {
        let mut matched = PidSocketMatch::default();
        // SAFETY: proc_pidinfo with null buffer queries required byte count.
        let needed =
            unsafe { libc::proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        if needed <= 0 {
            return matched;
        }
        let fd_size = std::mem::size_of::<libc::proc_fdinfo>();
        let cap = (needed as usize / fd_size).saturating_add(16);
        let mut fds = vec![
            libc::proc_fdinfo {
                proc_fd: 0,
                proc_fdtype: 0,
            };
            cap
        ];
        // SAFETY: fds buffer is properly aligned and sized.
        let bytes = unsafe {
            libc::proc_pidinfo(
                pid,
                PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                (fds.len() * fd_size) as libc::c_int,
            )
        };
        if bytes <= 0 {
            return matched;
        }
        let count = (bytes as usize / fd_size).min(fds.len());
        let si_size = SOCKET_FDINFO_SIZE as libc::c_int;
        for fd in &fds[..count] {
            if fd.proc_fdtype != PROX_FDTYPE_SOCKET {
                continue;
            }
            let mut raw = RawSocketFdInfo([0u8; SOCKET_FDINFO_SIZE]);
            // SAFETY: raw is 8-byte aligned with exact sizeof(struct socket_fdinfo) = 792 bytes.
            let got = unsafe {
                libc::proc_pidfdinfo(
                    pid,
                    fd.proc_fd,
                    PROC_PIDFDSOCKETINFO,
                    raw.0.as_mut_ptr().cast(),
                    si_size,
                )
            };
            if got != si_size {
                continue;
            }
            let buf = &raw.0;
            if read_i32(buf, OFF_SOI_KIND) != SOCKINFO_TCP {
                continue;
            }
            let fport = u16::from_be(read_i32(buf, OFF_INSI_FPORT) as u16);
            let lport = u16::from_be(read_i32(buf, OFF_INSI_LPORT) as u16);
            if lport != peer.port() {
                continue;
            }
            let vflag = buf[OFF_INSI_VFLAG];
            let (local_ip, remote_ip) = match peer.ip() {
                IpAddr::V4(_) if (vflag & INI_IPV4) != 0 => (
                    IpAddr::V4(Ipv4Addr::new(
                        buf[OFF_INSI_LADDR_V4],
                        buf[OFF_INSI_LADDR_V4 + 1],
                        buf[OFF_INSI_LADDR_V4 + 2],
                        buf[OFF_INSI_LADDR_V4 + 3],
                    )),
                    IpAddr::V4(Ipv4Addr::new(
                        buf[OFF_INSI_FADDR_V4],
                        buf[OFF_INSI_FADDR_V4 + 1],
                        buf[OFF_INSI_FADDR_V4 + 2],
                        buf[OFF_INSI_FADDR_V4 + 3],
                    )),
                ),
                IpAddr::V6(_) if (vflag & INI_IPV6) != 0 => {
                    let mut l6 = [0u8; 16];
                    let mut f6 = [0u8; 16];
                    l6.copy_from_slice(&buf[OFF_INSI_LADDR_V6..OFF_INSI_LADDR_V6 + 16]);
                    f6.copy_from_slice(&buf[OFF_INSI_FADDR_V6..OFF_INSI_FADDR_V6 + 16]);
                    (
                        IpAddr::V6(Ipv6Addr::from(l6)),
                        IpAddr::V6(Ipv6Addr::from(f6)),
                    )
                }
                _ => continue,
            };
            let tcp_state = read_i32(buf, OFF_TCPSI_STATE);
            if tcp_state == TSI_S_ESTABLISHED
                && fport == our_local.port()
                && local_ip == peer.ip()
                && remote_ip == our_local.ip()
            {
                matched.owns_established = true;
            } else if tcp_state == TSI_S_LISTEN
                && (local_ip == peer.ip() || local_ip.is_unspecified())
            {
                matched.owns_listen = true;
            }
        }
        matched
    }

    pub(super) fn verify(
        our_local: SocketAddr,
        peer: SocketAddr,
        owner: ListenerOwner,
    ) -> OwnershipCheck {
        let owned_pids = pids_in_owner(owner);
        let mut owner_listens = false;
        for &pid in &owned_pids {
            let m = inspect_pid(pid, our_local, peer);
            if m.owns_established {
                return OwnershipCheck::Verified;
            }
            if m.owns_listen {
                owner_listens = true;
            }
        }
        // Check if any OTHER process holds the established 4-tuple OR listens on this (family, port).
        // Even if the child owns a LISTEN socket (e.g. wildcard 0.0.0.0:<port>), any foreign LISTEN
        // socket on the same family and port (e.g. specific 127.0.0.1:<port> via SO_REUSEADDR or
        // SO_REUSEPORT) could receive the handshake — reject unconditionally.
        for pid in all_user_pids() {
            if owned_pids.contains(&pid) {
                continue;
            }
            let m = inspect_pid(pid, our_local, peer);
            if m.owns_established || m.owns_listen {
                return OwnershipCheck::ForeignOwner;
            }
        }
        if owner_listens {
            // The child is the sole listener on this (family, port), but has not yet called
            // accept() to own the established 4-tuple. Return PendingAccept so the caller retries
            // briefly and NEVER writes bytes before the established 4-tuple is proven owned.
            OwnershipCheck::PendingAccept
        } else {
            OwnershipCheck::ForeignOwner
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashSet;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    use super::{ListenerOwner, OwnershipCheck};

    fn parse_ipv4_hex(hex: &str) -> Option<Ipv4Addr> {
        let raw = u32::from_str_radix(hex, 16).ok()?;
        // /proc/net/tcp stores IPv4 in host byte order of network-order u32.
        Some(Ipv4Addr::from(u32::from_be(
            raw.to_ne_bytes()
                .into_iter()
                .fold(0u32, |acc, b| (acc << 8) | u32::from(b)),
        )))
    }

    fn parse_ipv4_proc(hex: &str) -> Option<Ipv4Addr> {
        let raw = u32::from_str_radix(hex, 16).ok()?;
        Some(Ipv4Addr::from(raw.to_le_bytes()))
    }

    fn parse_ipv6_proc(hex: &str) -> Option<Ipv6Addr> {
        if hex.len() != 32 {
            return None;
        }
        let mut bytes = [0u8; 16];
        for (chunk_idx, chunk) in hex.as_bytes().chunks_exact(8).enumerate() {
            let s = std::str::from_utf8(chunk).ok()?;
            let word = u32::from_str_radix(s, 16).ok()?;
            let le = word.to_le_bytes();
            bytes[chunk_idx * 4..chunk_idx * 4 + 4].copy_from_slice(&le);
        }
        Some(Ipv6Addr::from(bytes))
    }

    fn parse_addr_port(field: &str, v6: bool) -> Option<SocketAddr> {
        let (ip_hex, port_hex) = field.split_once(':')?;
        let port = u16::from_str_radix(port_hex, 16).ok()?;
        let ip = if v6 {
            IpAddr::V6(parse_ipv6_proc(ip_hex)?)
        } else {
            let _ = parse_ipv4_hex;
            IpAddr::V4(parse_ipv4_proc(ip_hex)?)
        };
        Some(SocketAddr::new(ip, port))
    }

    fn owner_pids(owner: ListenerOwner) -> HashSet<u32> {
        let mut set = HashSet::new();
        set.insert(owner.pid);
        let Some(pgid) = owner.pgid.filter(|&g| g > 0) else {
            return set;
        };
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return set;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let Some((_, rest)) = stat.rsplit_once(')') else {
                continue;
            };
            // Fields after ')': state(0), ppid(1), pgrp(2)
            let pgrp = rest
                .split_whitespace()
                .nth(2)
                .and_then(|s| s.parse::<u32>().ok());
            if pgrp == Some(pgid) {
                set.insert(pid);
            }
        }
        set
    }

    fn socket_inodes_for_pids(pids: &HashSet<u32>) -> HashSet<u64> {
        let mut inodes = HashSet::new();
        for &pid in pids {
            let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                if let Ok(target) = std::fs::read_link(fd.path())
                    && let Some(text) = target.to_str()
                    && let Some(num) = text
                        .strip_prefix("socket:[")
                        .and_then(|s| s.strip_suffix(']'))
                    && let Ok(inode) = num.parse::<u64>()
                {
                    inodes.insert(inode);
                }
            }
        }
        inodes
    }

    pub(super) fn verify(
        our_local: SocketAddr,
        peer: SocketAddr,
        owner: ListenerOwner,
    ) -> OwnershipCheck {
        let v6 = peer.is_ipv6();
        let path = if v6 {
            "/proc/net/tcp6"
        } else {
            "/proc/net/tcp"
        };
        let Ok(content) = std::fs::read_to_string(path) else {
            return OwnershipCheck::Unverifiable;
        };
        let mut established_inode: Option<u64> = None;
        let mut listen_inodes: Vec<u64> = Vec::new();
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 {
                continue;
            }
            let Some(local) = parse_addr_port(cols[1], v6) else {
                continue;
            };
            let Some(remote) = parse_addr_port(cols[2], v6) else {
                continue;
            };
            let state = cols[3];
            let Ok(inode) = cols[9].parse::<u64>() else {
                continue;
            };
            // 01 = TCP_ESTABLISHED, 0A = TCP_LISTEN
            if state == "01" && local == peer && remote == our_local {
                established_inode = Some(inode);
            } else if state == "0A"
                && local.port() == peer.port()
                && (local.ip() == peer.ip() || local.ip().is_unspecified())
                && inode != 0
            {
                listen_inodes.push(inode);
            }
        }
        let owned = socket_inodes_for_pids(&owner_pids(owner));
        if let Some(inode) = established_inode
            && inode != 0
        {
            return if owned.contains(&inode) {
                OwnershipCheck::Verified
            } else {
                OwnershipCheck::ForeignOwner
            };
        }
        // Reject if ANY foreign process holds a LISTEN socket on this (family, port) (e.g.
        // SO_REUSEADDR specific-address steal or SO_REUSEPORT). Never return Verified before
        // accept() assigns a non-zero inode owned by the child.
        if listen_inodes.is_empty() || listen_inodes.iter().any(|i| !owned.contains(i)) {
            return OwnershipCheck::ForeignOwner;
        }
        OwnershipCheck::PendingAccept
    }
}
