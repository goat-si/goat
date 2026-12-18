//! The discovery lane's settings: what `GOAT2_PEN_DIRECT_ADDRS` adds to the signed addrs record, the address
//! op `direct.set` opens when `GOAT2_PEN_DIRECT` named none, the intervals of its loops, and the seams tests replace
//! (the interface list, the default route, the self-probe, the Tailscale CLI, the mDNS transport, the Windows rules).
//!
//! Owner: lane P2-F (discovery). Ports the direct and mDNS fields of `pen/internal/daemon/daemon.go` `Options`
//! (`DirectLAN`, `DirectAddrs`, `TailnetEvery`, `DirectSettle`, `LANCheckEvery`, `LANAdviceWindow`, `HostKeysEvery`,
//! `MDNSBrowseEvery`, `MDNSBrowseWindow`, `MDNSDisabled`, `MDNSTransport`, `InterfaceAddrs`, `DefaultRouteAddr`,
//! `DirectProbe`, `TailscaleCLI`) and `pen/internal/cli/common.go` (`daemonOptions`: `DirectLAN`, `DirectAddrs`).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_discovery::mdns::MemoryBus;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::dirs::env_name;

use super::rules::IfaceAddr;
use crate::runtime::direct::default_port;

/// Lists this machine's interface addresses.
pub type IfacesFn = Arc<dyn Fn() -> Vec<IfaceAddr> + Send + Sync>;
/// The address of the default route.
pub type RouteFn = Arc<dyn Fn() -> Option<IpAddr> + Send + Sync>;
/// The self-probe of one LAN address: `Ok` when this node's own listener answered on it.
pub type ProbeFn = Arc<dyn Fn(SocketAddr) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
/// One Tailscale CLI call: its arguments, then what it printed or why it failed.
pub type TailscaleFn =
    Arc<dyn Fn(Vec<String>) -> BoxFuture<'static, Result<Vec<u8>, String>> + Send + Sync>;
/// Forgets that a relay won the last race to a member (P2-D's winner cache), by node id.
pub type ForgetWinnerFn = Arc<dyn Fn(&str) + Send + Sync>;
/// Opens a backend listener on a listen address and names the address it serves on (Go's `Options.ListenTCP`;
/// tests bind loopback and report the wildcard, so the LAN rules run without listening on the LAN).
pub type ListenFn =
    Arc<dyn Fn(&str) -> std::io::Result<(std::net::TcpListener, SocketAddr)> + Send + Sync>;

/// Where mDNS runs.
#[derive(Clone, Default)]
pub enum MdnsMode {
    /// The IPv4 multicast socket on 224.0.0.251:5353 (the default; never on Windows).
    #[default]
    Multicast,
    /// An in-memory bus (tests).
    Memory(Arc<MemoryBus>),
    /// No LAN discovery (`MDNSDisabled`).
    Off,
}

/// The lane's settings.
#[derive(Clone)]
pub struct DiscoveryOptions {
    /// What `direct.set` opens when `GOAT2_PEN_DIRECT` names no address (`DirectLAN`, private peers only), and the
    /// port tailnet listeners take: `:47021` (release) or `:47022` (Dev).
    pub direct_lan: String,
    /// Stable IP addresses `GOAT2_PEN_DIRECT_ADDRS` adds to the addrs record when a listener serves them.
    pub direct_addrs: Vec<String>,
    /// How often the tailnet watcher reads the interfaces (5 s).
    pub tailnet_every: Duration,
    /// How long a changed set of Tailscale addresses must stay before the listeners follow it (15 s).
    pub settle: Duration,
    /// How often lan mode diagnoses its LAN addresses (30 s).
    pub lan_check_every: Duration,
    /// How often the addrs record is checked (`HostKeysEvery`, 1 h).
    pub addrs_every: Duration,
    /// How long a run waits for a relay uplink before it advises lan (3 min).
    pub lan_advice_window: Duration,
    /// Passive mDNS time between browses (30 s) and the length of one browse (2 s).
    pub mdns_browse_every: Duration,
    pub mdns_browse_window: Duration,
    pub mdns: MdnsMode,
    /// The Windows rules (relay only beyond loopback, tailnet behind tailscale serve, no mDNS); `cfg!(windows)`.
    pub windows: bool,
    /// Direct candidates on loopback may be dialed (tests only).
    pub dial_loopback: bool,
    pub interfaces: Option<IfacesFn>,
    pub default_route: Option<RouteFn>,
    pub probe: Option<ProbeFn>,
    pub tailscale: Option<TailscaleFn>,
    pub forget_relay_winner: Option<ForgetWinnerFn>,
    pub listen: Option<ListenFn>,
}

impl std::fmt::Debug for DiscoveryOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscoveryOptions")
            .field("direct_lan", &self.direct_lan)
            .field("direct_addrs", &self.direct_addrs)
            .field("windows", &self.windows)
            .finish_non_exhaustive()
    }
}

impl DiscoveryOptions {
    /// The defaults for a node of channel `ch`.
    pub fn new(ch: ChannelTag) -> Self {
        DiscoveryOptions {
            direct_lan: format!(":{}", default_port(ch)),
            direct_addrs: Vec::new(),
            tailnet_every: Duration::from_secs(5),
            settle: Duration::from_secs(15),
            lan_check_every: Duration::from_secs(30),
            addrs_every: Duration::from_secs(3600),
            lan_advice_window: Duration::from_secs(180),
            mdns_browse_every: Duration::from_secs(30),
            mdns_browse_window: Duration::from_secs(2),
            mdns: MdnsMode::Multicast,
            windows: cfg!(windows),
            dial_loopback: false,
            interfaces: None,
            default_route: None,
            probe: None,
            tailscale: None,
            forget_relay_winner: None,
            listen: None,
        }
    }

    /// The defaults plus `GOAT2_PEN_DIRECT_ADDRS` (comma separated; `GOAT2_DEV_PEN_DIRECT_ADDRS` for Dev).
    pub fn from_env(ch: ChannelTag) -> Self {
        let mut o = Self::new(ch);
        o.direct_addrs =
            parse_direct_addrs(&std::env::var(env_name(ch, "DIRECT_ADDRS")).unwrap_or_default());
        o
    }
}

/// The non-blank comma-separated entries, trimmed (as `daemonOptions` reads them).
pub fn parse_direct_addrs(v: &str) -> Vec<String> {
    v.split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_the_channel() {
        assert_eq!(
            DiscoveryOptions::new(ChannelTag::Release).direct_lan,
            ":47021"
        );
        assert_eq!(DiscoveryOptions::new(ChannelTag::Dev).direct_lan, ":47022");
        assert_eq!(
            parse_direct_addrs(" 10.0.0.2, ,fd7a::1 ,"),
            ["10.0.0.2", "fd7a::1"]
        );
    }
}
