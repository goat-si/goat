//! Which address of an iPhone may be used for Wi-Fi control: one on the local network, or one that
//! the tailnet of this machine gives to an iPhone or iPad that is online right now.
//!
//! An address in 100.64.0.0/10 alone proves nothing. Carriers and clouds use the same range, so it
//! counts only with the tailnet's own word for it, and only when the person allowed it.
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use super::{PhysicalIosError, validate_lan_wifi_host};

/// How old the tailnet's word may be when an address that was verified before is used again.
pub(crate) const TAILNET_RECHECK_AFTER: Duration = Duration::from_secs(30);

/// None when the tailnet did not answer.
type ReadPeers = dyn Fn() -> Option<Vec<Ipv4Addr>> + Send + Sync;

/// What the tailnet said, and when.
struct Seen {
    at: Instant,
    peers: Vec<Ipv4Addr>,
}

/// The addresses of the iPhones and iPads the tailnet of this machine sees online.
#[derive(Clone)]
pub struct TailnetGate {
    read: Arc<ReadPeers>,
    seen: Arc<Mutex<Option<Seen>>>,
}

impl Default for TailnetGate {
    fn default() -> Self {
        Self::reading(|| {
            let status = goat2_fleet::naming::read_tailscale();
            if status.status_reason == goat2_fleet::naming::TailscaleStatusReason::Timeout {
                return None;
            }
            let peers = status.peers.into_iter();
            let addresses = peers
                .filter(|peer| peer.online && is_ios(&peer.os))
                .flat_map(|peer| peer.ips)
                .filter_map(|ip| match ip {
                    std::net::IpAddr::V4(ip) => Some(ip),
                    std::net::IpAddr::V6(_) => None,
                })
                .collect();
            Some(addresses)
        })
    }
}

fn is_ios(os: &str) -> bool {
    ["ios", "ipados"]
        .iter()
        .any(|name| os.eq_ignore_ascii_case(name))
}

impl TailnetGate {
    pub(crate) fn reading(
        read: impl Fn() -> Option<Vec<Ipv4Addr>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            read: Arc::new(read),
            seen: Arc::default(),
        }
    }

    /// Whether the tailnet, asked at most `max_age` ago, has an online iPhone or iPad at `host`.
    pub(crate) async fn admits(&self, host: Ipv4Addr, max_age: Duration) -> bool {
        let mut seen = self.seen.lock().await;
        if let Some(last) = seen.as_ref()
            && last.at.elapsed() < max_age
        {
            return last.peers.contains(&host);
        }
        let read = Arc::clone(&self.read);
        let answer = tokio::task::spawn_blocking(move || read()).await;
        let Some(peers) = answer.ok().flatten() else {
            // No answer admits nothing, and the next request asks again.
            return false;
        };
        let admitted = peers.contains(&host);
        *seen = Some(Seen {
            at: Instant::now(),
            peers,
        });
        admitted
    }
}

/// An address a device of the tailnet can have. The tailnet's own services are none.
fn tailnet_device_address(host: &str) -> Option<Ipv4Addr> {
    let ip: Ipv4Addr = host.parse().ok()?;
    let services = ip == Ipv4Addr::new(100, 100, 100, 100)
        || (ip.octets()[..2] == [100, 115] && matches!(ip.octets()[2], 92 | 93));
    (goat2_fleet::naming::is_tailscale_cgnat_ipv4(ip) && !services).then_some(ip)
}

/// A Wi-Fi address that passed the check for its kind. There is no other way to make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedWifiHost {
    host: String,
    tailnet: bool,
}

impl VerifiedWifiHost {
    pub fn lan(host: &str) -> Result<Self, PhysicalIosError> {
        Ok(Self {
            host: validate_lan_wifi_host(host)?,
            tailnet: false,
        })
    }

    pub async fn tailnet(host: &str, gate: &TailnetGate) -> Result<Self, PhysicalIosError> {
        let ip = tailnet_device_address(host).ok_or(PhysicalIosError::RemoteVpnBlocked)?;
        if !gate.admits(ip, Duration::ZERO).await {
            return Err(PhysicalIosError::RemoteVpnBlocked);
        }
        Ok(Self {
            host: ip.to_string(),
            tailnet: true,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn is_tailnet(&self) -> bool {
        self.tailnet
    }
}

/// What a person asks for when pairing over Wi-Fi.
#[derive(Debug, Clone, Default)]
pub struct PairWifiRequest {
    pub wifi_host: Option<String>,
    /// The address may be one of the tailnet.
    pub allow_tailnet: bool,
    /// Replace a trust this machine has a record of but the phone did not confirm.
    pub renew_trust: bool,
}

impl PairWifiRequest {
    pub(crate) async fn verify(
        &self,
        gate: &TailnetGate,
    ) -> Result<Option<VerifiedWifiHost>, PhysicalIosError> {
        let Some(host) = self.wifi_host.as_deref() else {
            return Ok(None);
        };
        match VerifiedWifiHost::lan(host) {
            Err(_) if self.allow_tailnet => VerifiedWifiHost::tailnet(host, gate).await.map(Some),
            lan => lan.map(Some),
        }
    }
}
