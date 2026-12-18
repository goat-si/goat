//! Opening and closing the backend listeners: Go's `net.Listen` address rules (`:port` is every interface, both
//! families), the listen errors explained with their `directErrorCode`, Windows' relay-only rule, and each listener's
//! [`DirectServer`] registered with the admission gate.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/direct.go` (`relayOnly`, `listenTCP`,
//! `openDirectLocked`, `closeListenerLocked`, `closeDirectLocked`, the error texts) and `lanaddrs.go`
//! (`listenFailure`, the `DirectErr*` codes).
//!
//! [`DirectServer`]: goat2_pen_net::direct::DirectServer

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::direct::{DirectOptions, DirectServer};
use goat2_pen_net::socket::NetEnv;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::sync::watch;

use super::direct::{Bound, Direct};
use crate::runtime::Core;
use crate::runtime::hub::Live;

/// lan on Windows, which never listens beyond loopback (`errRelayOnly`).
pub const ERR_RELAY_ONLY: &str =
    "connections on this network are off on Windows; this machine uses its relays";
/// Tailnet mode with no Tailscale address (`errNoTailnet`).
pub const ERR_NO_TAILNET: &str =
    "no Tailscale address on this machine; this machine uses its relays until one appears";

/// `DirectErrWindowsRelayOnly`.
pub const ERR_WINDOWS_RELAY_ONLY: &str = "windows_relay_only";
/// `DirectErrPortInUse`.
pub const ERR_PORT_IN_USE: &str = "port_in_use";
/// `DirectErrPortForbidden`.
pub const ERR_PORT_FORBIDDEN: &str = "port_forbidden";
/// `DirectErrAddressUnavailable`.
pub const ERR_ADDRESS_UNAVAILABLE: &str = "address_unavailable";
/// `DirectErrListenFailed`.
pub const ERR_LISTEN_FAILED: &str = "listen_failed";
/// `DirectErrNoTailnet`.
pub const ERR_CODE_NO_TAILNET: &str = "no_tailnet";
/// `DirectErrLANNoAddress`.
pub const ERR_LAN_NO_ADDRESS: &str = "lan_no_address";
/// `DirectErrLANUnreachable`.
pub const ERR_LAN_UNREACHABLE: &str = "lan_unreachable";

/// `relayOnly`: on Windows every address beyond loopback (`localhost` stays allowed).
pub fn relay_only(addr: &str, windows: bool) -> bool {
    if !windows {
        return false;
    }
    let Some((host, _)) = split_host_port(addr) else {
        return true;
    };
    if host == "localhost" {
        return false;
    }
    !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// `net.SplitHostPort` for the forms a listen address takes: `host:port`, `[v6]:port`, `:port`.
pub fn split_host_port(addr: &str) -> Option<(&str, &str)> {
    if let Some(rest) = addr.strip_prefix('[') {
        let (host, port) = rest.split_once("]:")?;
        return Some((host, port));
    }
    let (host, port) = addr.rsplit_once(':')?;
    (!host.contains(':')).then_some((host, port))
}

/// The port of a listen address, when it names one.
pub fn port_of(addr: &str) -> Option<&str> {
    split_host_port(addr)
        .map(|(_, p)| p)
        .filter(|p| !p.is_empty())
}

/// Whether opening `addr` needs no name lookup: every interface (`:port`) or an IP literal.
pub fn is_literal(addr: &str) -> bool {
    split_host_port(addr).is_none_or(|(h, _)| h.is_empty() || h.parse::<IpAddr>().is_ok())
}

fn os_text(e: &io::Error) -> String {
    let s = e.to_string();
    let s = s.split(" (os error").next().unwrap_or(&s).to_owned();
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => s,
    }
}

fn errno_codes() -> [(i32, &'static str); 3] {
    #[cfg(unix)]
    {
        [
            (libc::EADDRINUSE, ERR_PORT_IN_USE),
            (libc::EACCES, ERR_PORT_FORBIDDEN),
            (libc::EADDRNOTAVAIL, ERR_ADDRESS_UNAVAILABLE),
        ]
    }
    #[cfg(not(unix))]
    {
        // WSAEADDRINUSE, WSAEACCES, WSAEADDRNOTAVAIL (winerror.h)
        [
            (10048, ERR_PORT_IN_USE),
            (10013, ERR_PORT_FORBIDDEN),
            (10049, ERR_ADDRESS_UNAVAILABLE),
        ]
    }
}

/// `listenFailure`: a listen error on `addr` as `directError` text and its code.
pub fn listen_failure(addr: &str, e: &io::Error, windows: bool) -> (String, &'static str) {
    let port = port_of(addr).unwrap_or_default();
    let Some(code) = e
        .raw_os_error()
        .and_then(|n| errno_codes().into_iter().find(|(c, _)| *c == n))
        .map(|(_, code)| code)
    else {
        return (format!("listen tcp {addr}: {e}"), ERR_LISTEN_FAILED);
    };
    let err = format!("listen tcp {addr}: bind: {}", os_text(e));
    let msg = match code {
        ERR_PORT_IN_USE => format!(
            "{err}; port {port} is already used on this machine by another program or another GOAT channel"
        ),
        ERR_PORT_FORBIDDEN => {
            let mut m = format!("{err}; this machine does not allow listening on port {port}");
            if windows {
                m.push_str(" (Windows reserves port ranges for Hyper-V, WSL and Docker; \"netsh interface ipv4 show excludedportrange protocol=tcp\" lists them)");
            }
            m
        }
        _ => format!("{err}; that address is not on this machine (the network changed?)"),
    };
    (msg, code)
}

fn listen_on(sa: SocketAddr, dual: bool) -> io::Result<std::net::TcpListener> {
    let s = Socket::new(Domain::for_address(sa), Type::STREAM, Some(Protocol::TCP))?;
    #[cfg(unix)]
    s.set_reuse_address(true)?;
    if dual {
        s.set_only_v6(false)?;
    }
    s.bind(&sa.into())?;
    s.listen(1024)?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

/// `net.Listen("tcp", addr)`: an empty host listens on every interface of both families (IPv4 alone where IPv6 is
/// missing), an IP literal on that address, a name on its first address.
pub fn bind(addr: &str) -> io::Result<std::net::TcpListener> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, "missing port in address");
    let (host, port) = split_host_port(addr).ok_or_else(bad)?;
    let port: u16 = port
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "unknown port"))?;
    if host.is_empty() {
        return listen_on(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)), true)
            .or_else(|_| listen_on(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)), false));
    }
    let sa = match host.parse::<IpAddr>() {
        Ok(ip) => SocketAddr::new(ip, port),
        Err(_) => (host, port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such host"))?,
    };
    listen_on(sa, false)
}

impl Direct {
    /// Opens a listener on an address that may name a host: the lookup runs here (never under a core lock), then
    /// [`Direct::open`] on its first address, as Go's `net.Listen` takes the first one.
    pub(crate) async fn open_named(
        self: &Arc<Self>,
        core: &Arc<Core>,
        run: &Cancel,
        addr: &str,
        private_only: bool,
    ) -> bool {
        if is_literal(addr) {
            return self.open(core, run, addr, private_only);
        }
        let found = tokio::select! {
            r = tokio::net::lookup_host(addr) => r.map(|mut a| a.next()),
            () = run.cancelled() => return false,
        };
        match found {
            Ok(Some(sa)) => self.open(core, run, &sa.to_string(), private_only),
            Ok(None) => {
                self.lock().fail(
                    &format!("listen tcp {addr}: no such host"),
                    ERR_LISTEN_FAILED,
                );
                false
            }
            Err(e) => {
                self.lock()
                    .fail(&format!("listen tcp {addr}: {e}"), ERR_LISTEN_FAILED);
                false
            }
        }
    }

    /// `openDirectLocked` (`op` held): adds a listener on `addr`, admitted by the gate, or records why it could not.
    pub(crate) fn open(
        self: &Arc<Self>,
        core: &Arc<Core>,
        run: &Cancel,
        addr: &str,
        private_only: bool,
    ) -> bool {
        let fail = |msg: &str, code: &str| {
            // A run that ended reports nothing: the stop already set the board.
            let mut st = self.lock();
            if st.stopping || run.is_cancelled() {
                return;
            }
            st.fail(msg, code);
            drop(st);
            core.log(&format!(
                "direct: cannot listen on {addr}: {msg}; this node is reached through its relays only"
            ));
        };
        if !is_literal(addr) {
            // Names are looked up first (`open_named`), never here: the bind below runs under `mu`.
            fail(
                &format!("listen tcp {addr}: not an address"),
                ERR_LISTEN_FAILED,
            );
            return false;
        }
        let opened = {
            // Under `mu` with the stop's check (the stop sets `stopping` under `mu` first): no bind after the run
            // ended. A literal bind is one quick syscall, never a network wait.
            let st = self.lock();
            if st.stopping || run.is_cancelled() {
                return false;
            }
            match &self.opts.listen {
                Some(f) => f(addr),
                None => bind(addr).and_then(|l| l.local_addr().map(|a| (l, a))),
            }
        };
        let (std_ln, local) = match opened {
            Ok(x) => x,
            Err(e) => {
                let (msg, code) = listen_failure(addr, &e, self.opts.windows);
                fail(&msg, code);
                return false;
            }
        };
        let ln = match std_ln
            .set_nonblocking(true)
            .and_then(|()| tokio::net::TcpListener::from_std(std_ln))
        {
            Ok(l) => l,
            Err(e) => {
                fail(&format!("listen tcp {addr}: {e}"), ERR_LISTEN_FAILED);
                return false;
            }
        };
        let life = run.child();
        let self_key = self.keys().sign_pub.clone();
        let closer = life.clone();
        let admitted = core.admit(Live {
            // A view that revokes this node (its own leave included) ends its listeners.
            keep: Box::new(move |v| !v.revoked.contains_key(&self_key)),
            close: Box::new(move |_| closer.cancel()),
        });
        let key = match admitted {
            Ok(k) => k,
            Err(e) => {
                life.cancel();
                fail(&e.to_string(), "");
                return false;
            }
        };
        let (done_tx, done) = watch::channel(false);
        let bound = Arc::new(Bound {
            addr: local,
            life: life.clone(),
            done,
        });
        {
            let mut st = self.lock();
            if st.stopping {
                drop(st);
                life.cancel();
                core.release(key);
                return false;
            }
            st.listeners.push(Arc::clone(&bound));
            st.fail("", "");
        }
        core.log(&format!("direct: listening on {local}"));
        let log_core = Arc::clone(core);
        let keys = self.keys();
        let ds = DirectServer::new(
            NetEnv::system(),
            DirectOptions {
                node_id: keys.node_id.clone(),
                noise_pub: keys.noise_pub.clone(),
                accept: Arc::clone(&self.accept),
                life: life.clone(),
                logf: Some(Arc::new(move |l: &str| log_core.log(l))),
                private_peers_only: private_only,
                ping_interval: std::time::Duration::ZERO,
                pong_timeout: std::time::Duration::ZERO,
            },
        );
        let (me, core) = (Arc::clone(self), Arc::clone(core));
        tokio::spawn(async move {
            ds.serve(ln).await;
            // However the server ended, this listener is over: its sockets end too, and only it leaves the list.
            life.cancel();
            let gone_by_itself = {
                let mut st = me.lock();
                let n = st.listeners.len();
                st.listeners.retain(|l| !Arc::ptr_eq(l, &bound));
                n != st.listeners.len()
            };
            if gone_by_itself {
                // Closed by the gate (a revoke of this node) rather than by a close here: the board follows.
                me.report(&core);
            }
            ds.wait().await;
            core.release(key);
            let _ = done_tx.send(true);
        });
        true
    }

    /// `closeListenerLocked` (`op` held): ends one listener and its sessions and returns once they are gone.
    pub(crate) async fn close_listener(&self, bound: &Arc<Bound>) {
        self.lock().listeners.retain(|l| !Arc::ptr_eq(l, bound));
        bound.life.cancel();
        bound.wait_done().await;
    }

    /// `closeDirectLocked` (`op` held): removes the serve route this node added, ends every listener and its
    /// sessions, returns once they are gone, and forgets the self-probe verdicts.
    pub(crate) async fn close_direct(self: &Arc<Self>, core: &Arc<Core>) {
        self.release_serve(core).await;
        let ls = {
            let mut st = self.lock();
            st.tailnet.clear();
            st.fail("", "");
            std::mem::take(&mut st.listeners)
        };
        for l in &ls {
            l.life.cancel();
        }
        for l in &ls {
            l.wait_done().await;
        }
        self.forget_lan_probes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_split_as_go_does() {
        assert_eq!(split_host_port(":47021"), Some(("", "47021")));
        assert_eq!(split_host_port("[::1]:9"), Some(("::1", "9")));
        assert_eq!(split_host_port("127.0.0.1:0"), Some(("127.0.0.1", "0")));
        assert_eq!(split_host_port("::1:9"), None);
        assert!(relay_only(":47021", true));
        assert!(relay_only("10.0.0.1:1", true));
        assert!(!relay_only("127.0.0.1:1", true));
        assert!(!relay_only("localhost:1", true));
        assert!(!relay_only(":47021", false));
    }

    #[test]
    fn a_port_in_use_is_explained() {
        let held = bind("127.0.0.1:0").unwrap();
        let addr = held.local_addr().unwrap().to_string();
        let e = bind(&addr).unwrap_err();
        let (msg, code) = listen_failure(&addr, &e, false);
        assert_eq!(code, ERR_PORT_IN_USE, "{msg}");
        assert!(
            msg.starts_with(&format!("listen tcp {addr}: bind: ")),
            "{msg}"
        );
        assert!(
            msg.ends_with("by another program or another GOAT channel"),
            "{msg}"
        );
        let (msg, code) = listen_failure("nowhere", &bind("nowhere").unwrap_err(), false);
        assert_eq!(code, ERR_LISTEN_FAILED, "{msg}");
    }
}
