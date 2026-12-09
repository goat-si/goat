//! Wire contract for finding this tailnet's machines that are not in this fleet yet (`tailnet_peers_list`, PRD part10
//! done condition 2: "find the first Mac in the tailnet's device list"; used by Add a machine and first run J2). GOAT 1
//! had no tailnet peer list (`packages/tailscale/src/tailscale.ts:210-235` @ 916b5ccc1b2 reads only this machine), so
//! the shape is the PRD's, kept minimal: a name, a tailnet address and whether GOAT answers there. Local UI only.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::TailscaleState;

/// At most this many peers in one answer.
pub const MAX_TAILNET_PEERS: usize = 64;

/// A tailnet device's operating system, as Tailscale reports it ("OS"); phones and anything else are `other`.
/// Code join reads it (docs/design/pen-lan-off.md rule 4): a computer that does not answer yet may answer once its
/// person opens Add a machine, except on Windows, which never takes a code join.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TailnetOs {
    Macos,
    Linux,
    Windows,
    Other,
}

impl TailnetOs {
    /// Tailscale's "OS" value ("macOS", "linux", "windows", "iOS", ...).
    pub fn from_tailscale(os: &str) -> Self {
        match os.trim().to_ascii_lowercase().as_str() {
            "macos" | "darwin" => Self::Macos,
            "linux" => Self::Linux,
            "windows" => Self::Windows,
            _ => Self::Other,
        }
    }
}

/// One online tailnet device that is not a member of this fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TailnetPeer {
    /// Its Tailscale host name.
    #[serde(
        deserialize_with = "crate::machine::read_text",
        serialize_with = "crate::machine::write_text"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]+$")
    )]
    pub name: String,
    /// Its tailnet address, IPv4 when it has one, in canonical form: what `ssh_connect.target` takes for it. Serde takes
    /// only an IP literal in Rust's canonical form; the schema checks only its length and characters (an IP grammar in a
    /// regex would be unreadable), so a non-IP like ":::" passes the schema and is refused on read.
    #[serde(deserialize_with = "tailnet_address")]
    #[schemars(length(min = 2, max = 45), regex(pattern = r"^[0-9A-Fa-f:.]+$"))]
    pub address: String,
    /// GOAT 2 answers there: its Pen node's direct listener on this channel's port says it is one.
    pub goat: bool,
    /// Its operating system when Tailscale reports one (absent from hosts before pen-lan-off slice 2b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub os: Option<TailnetOs>,
    /// Its Tailscale MagicDNS name (lowercased, without trailing dot), when Tailscale reports one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_dns_name"
    )]
    #[ts(optional)]
    #[schemars(
        length(min = 1, max = 253),
        regex(pattern = r"^[^\x00-\x20\x7f-\x9f\u2028\u2029]+$")
    )]
    pub dns_name: Option<String>,
    /// Authoritative device id of the already-connected fleet member this peer corresponds to, when
    /// matched 1:1 on the host (absent for unlinked peers or older hosts).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_node_id"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub fleet_node_id: Option<String>,
}

/// Result of `tailnet_peers_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TailnetPeerList {
    /// Tailscale on this machine; `peers` is empty unless it is running.
    pub tailscale: TailscaleState,
    /// Online peers that are not members of this fleet: GOAT machines first, then by name, then by address.
    #[serde(deserialize_with = "tailnet_peers")]
    #[schemars(length(max = 64))]
    pub peers: Vec<TailnetPeer>,
}

fn tailnet_address<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    match s.parse::<std::net::IpAddr>() {
        Ok(ip) if ip.to_string() == s => Ok(s),
        _ => Err(serde::de::Error::custom("invalid tailnet address")),
    }
}

fn tailnet_peers<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<TailnetPeer>, D::Error> {
    let peers = Vec::<TailnetPeer>::deserialize(d)?;
    if peers.len() > MAX_TAILNET_PEERS {
        return Err(serde::de::Error::custom("too many tailnet peers"));
    }
    Ok(peers)
}

fn optional_dns_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let Some(raw) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    let s = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if !s.is_empty()
        && s.len() <= 253
        && !s.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        Ok(Some(s))
    } else {
        Err(serde::de::Error::custom("invalid tailnet dnsName"))
    }
}

fn optional_node_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let Some(raw) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    if !raw.is_empty() && raw.len() <= 256 && !raw.chars().any(|c| c.is_control()) {
        Ok(Some(raw))
    } else {
        Err(serde::de::Error::custom("invalid fleetNodeId"))
    }
}
