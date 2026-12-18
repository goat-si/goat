//! Host status wire types and lenient/custom serde adapters for `/mesh/host_status`
//! ([super::PEER_HOST_STATUS_PATH]), split from `peer.rs` to stay under the line ratchet.

use goat2_fleet::RelayTrafficCounters;
use goat2_fleet::admission::DrainState;

/// Active thread counts reported by a host over Pen 2 peer status RPC.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerThreadCounts {
    pub running: u32,
    pub waiting: u32,
    pub queued: u32,
    pub subagents_running: u32,
}

/// Configured provider summary reported over Pen 2 peer status RPC.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerProviderSummary {
    pub instance_id: String,
    pub driver: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub enabled: bool,
    pub status: goat2_contracts::ServerProviderState,
    pub installed: bool,
    /// What a switched-on provider needs from the person before it can run (#4258): reported
    /// apart from `status`, which a driver sets to `error` for both. Absent when it needs
    /// nothing (or from an older host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<PeerProviderNeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<goat2_contracts::ProviderWireUsage>,
}

/// [PeerProviderSummary::needs]: a setup step, not a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerProviderNeed {
    /// The provider is not installed on this machine.
    Install,
    /// Installed, signed out.
    SignIn,
}

impl PeerProviderNeed {
    /// The need of a provider list row: only a switched-on provider needs anything.
    pub fn of(enabled: bool, probe: &goat2_contracts::ProviderProbeResult) -> Option<Self> {
        use goat2_contracts::{ServerProviderAuthStatus, ServerProviderCli};
        if !enabled {
            None
        } else if !probe.installed || probe.cli == Some(ServerProviderCli::Missing) {
            Some(Self::Install)
        } else if probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
            Some(Self::SignIn)
        } else {
            None
        }
    }
}

/// Serde adapter for `Option<DrainState>` (snake_case string on the wire).
pub(crate) mod option_drain_state_serde {
    use goat2_fleet::admission::DrainState;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &Option<DrainState>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(state) => serializer.serialize_str(state.as_str()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<DrainState>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = Option::<String>::deserialize(deserializer)?;
        match raw {
            None => Ok(None),
            Some(s) => DrainState::parse(&s)
                .map(Some)
                .ok_or_else(|| serde::de::Error::custom(format!("unknown drain state: {s}"))),
        }
    }
}

/// Serde adapter for `Option<Box<RelayTrafficCounters>>` (camelCase JSON object on the wire).
pub(crate) mod option_relay_telemetry_serde {
    use goat2_fleet::RelayTrafficCounters;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireRelayTrafficCounters {
        bytes_in: u64,
        bytes_out: u64,
        relayed_connections: u32,
        direct_connections: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_relay_url: Option<String>,
    }

    pub fn serialize<S>(
        value: &Option<Box<RelayTrafficCounters>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(counters) => WireRelayTrafficCounters {
                bytes_in: counters.bytes_in,
                bytes_out: counters.bytes_out,
                relayed_connections: counters.relayed_connections,
                direct_connections: counters.direct_connections,
                active_relay_url: counters.active_relay_url.clone(),
            }
            .serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<Option<Box<RelayTrafficCounters>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = Option::<WireRelayTrafficCounters>::deserialize(deserializer)?;
        Ok(wire.map(|counters| {
            Box::new(RelayTrafficCounters {
                bytes_in: counters.bytes_in,
                bytes_out: counters.bytes_out,
                relayed_connections: counters.relayed_connections,
                direct_connections: counters.direct_connections,
                active_relay_url: counters.active_relay_url,
            })
        }))
    }
}

/// [PeerHostStatus::provider_routes] from a peer: entries that do not read as
/// [goat2_contracts::ProviderRouteHealth] (a newer or broken peer) are dropped, at most
/// [goat2_contracts::MAX_PROVIDER_ROUTES] kept, so one bad route never hides the peer's status.
fn lenient_provider_routes<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<goat2_contracts::ProviderRouteHealth>, D::Error> {
    let raw =
        <Option<Vec<serde_json::Value>> as serde::Deserialize>::deserialize(d)?.unwrap_or_default();
    Ok(raw
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .take(goat2_contracts::MAX_PROVIDER_ROUTES)
        .collect())
}

/// Live host status payload returned by a peer on [super::PEER_HOST_STATUS_PATH] right after `mesh_hello`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerHostStatus {
    pub machine: goat2_contracts::MachineRef,
    pub server_version: String,
    pub platform: String,
    pub arch: String,
    pub collected_at: String,
    pub protocol_version: u32,
    pub min_protocol_version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure: Option<goat2_contracts::HostPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<goat2_contracts::HostDiskPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<goat2_contracts::HostAdmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<goat2_contracts::HostSample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<goat2_contracts::FleetMachineWork>,
    #[serde(default)]
    pub threads: PeerThreadCounts,
    #[serde(default)]
    pub providers: Vec<PeerProviderSummary>,
    /// Route health of the peer's provider instances (host_status.providerRoutes; P1 backlog
    /// 2026-12-03). Read leniently: an entry this host cannot read is dropped, never the status.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_provider_routes"
    )]
    pub provider_routes: Vec<goat2_contracts::ProviderRouteHealth>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "option_relay_telemetry_serde"
    )]
    pub relay_telemetry: Option<Box<RelayTrafficCounters>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "option_drain_state_serde"
    )]
    pub drain_state: Option<DrainState>,
    /// The machine's automatic updates (S2/S3): an OpenCodex Child follows its Home's switches, and
    /// the Update dialog shows each machine's last result. Absent from hosts before them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_update: Option<goat2_contracts::FleetAutoUpdateState>,
    /// The peer's live heads announcement (Plane ①; [super::MESH_CAP_LIVE_HEADS]). Read leniently: an announcement this
    /// host cannot read is dropped, never the status.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_live_heads_poke"
    )]
    pub live_heads: Option<goat2_mesh::live_heads::LiveHeadPoke>,
    /// This machine's Tailscale IPv4 (`100.x.y.z`), when Tailscale is running locally. Used by peers
    /// to recognize already-connected fleet members in `tailnet_peers_list` even in `DirectMode::Off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale_ipv4: Option<String>,
    /// This machine's Tailscale MagicDNS name (lowercased, no trailing dot), when running locally.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale_dns_name: Option<String>,
}

fn lenient_live_heads_poke<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<goat2_mesh::live_heads::LiveHeadPoke>, D::Error> {
    let raw = <Option<serde_json::Value> as serde::Deserialize>::deserialize(d)?;
    Ok(raw.and_then(|v| serde_json::from_value(v).ok()))
}
