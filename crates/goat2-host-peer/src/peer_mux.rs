//! The peer router's persistent multiplexed request/response stream ([crate::peer::PEER_MUX_PATH]) wire types,
//! and the host status hash a polling peer sends so an unchanged status is not sent again.
//!
//! A peer polls a linked machine's [PeerHostStatus] every 15 s. Most of the status (capabilities,
//! providers with their usage, provider routes, update state) changes rarely, while its samples
//! change on every poll. [peer_status_hash] covers only the slow-changing part. A request with
//! `ifStatusHash` equal to the current hash gets `statusUnchanged: true` and the status without
//! that part ([PeerHostStatus::without_stable_part]); the asker fills it back from the copy it
//! holds ([PeerHostStatus::with_stable_part_of]). A host that predates the field ignores it and
//! answers in full, and an asker that never sends it always gets the full status.

use sha2::{Digest as _, Sha256};

use crate::peer::PeerHostStatus;

/// One multiplexed request sent over a persistent [crate::peer::PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMuxRequest {
    pub req_id: String,
    pub op: PeerMuxOp,
    /// [PeerMuxOp::HostStatus]: the [peer_status_hash] of the status the asker holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_status_hash: Option<String>,
    /// [PeerMuxOp::LiveHeads]: the live heads version the asker holds. A host that kept every
    /// delta since then answers with them ([PeerMuxResponse::live_head_deltas]) instead of the
    /// whole digest; otherwise (or a host that predates the field) the digest comes as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_heads_since: Option<LiveHeadsSince>,
    /// Returning client incarnation epoch paired with `stopped_away_since`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_away_epoch: Option<u64>,
    /// Returning client cursor for remote sessions/terminals that stopped while away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_away_since: Option<u64>,
}

impl PeerMuxRequest {
    /// A plain request (no status hash, no live heads version).
    pub fn new(req_id: impl Into<String>, op: PeerMuxOp) -> Self {
        Self {
            req_id: req_id.into(),
            op,
            ..Self::default()
        }
    }
}

/// A live heads version: `(storeEpoch, digestSeq)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHeadsSince {
    pub store_epoch: u64,
    pub digest_seq: u64,
}

/// Operation requested over a persistent [crate::peer::PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerMuxOp {
    #[default]
    HostStatus,
    Ping,
    /// This host's whole live heads digest ([crate::peer::MESH_CAP_LIVE_HEADS] peers only; an
    /// older peer answers an unreadable request with `ok: false`).
    LiveHeads,
}

/// Multiplexed response returned over a persistent [crate::peer::PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMuxResponse {
    pub req_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<PeerHostStatus>,
    /// [peer_status_hash] of the full status (sent with every status by hosts that know it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_hash: Option<String>,
    /// The status still hashes to the request's `ifStatusHash`: `status` is sent without its
    /// slow-changing part.
    #[serde(default, skip_serializing_if = "is_false")]
    pub status_unchanged: bool,
    /// The answer to [PeerMuxOp::LiveHeads].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_heads: Option<goat2_mesh::live_heads::LiveHeadDigest>,
    /// The answer to [PeerMuxOp::LiveHeads] with `liveHeadsSince`: every delta after that
    /// version, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_head_deltas: Vec<goat2_mesh::live_heads::LiveHeadDelta>,
    /// Delta of remote sessions and terminals that stopped while the client was away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_away_delta: Option<crate::pairing_migration::StoppedAwayDelta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Domain prefix of [peer_status_hash].
const STATUS_HASH_DOMAIN: &[u8] = b"goat2-peer-status-stable/1\n";

/// The slow-changing part of a [PeerHostStatus], as hashed.
#[derive(serde::Serialize)]
struct StablePart<'a> {
    capabilities: &'a [String],
    providers: &'a [crate::peer::PeerProviderSummary],
    provider_routes: &'a [goat2_contracts::ProviderRouteHealth],
    auto_update: &'a Option<goat2_contracts::FleetAutoUpdateState>,
}

/// Hex SHA-256 over the status's slow-changing part (capabilities, providers, provider routes and
/// update state). Two statuses with equal hashes have equal such parts. None if that part could
/// not be serialized: such a status is always sent and taken in full.
pub fn peer_status_hash(status: &PeerHostStatus) -> Option<String> {
    let part = StablePart {
        capabilities: &status.capabilities,
        providers: &status.providers,
        provider_routes: &status.provider_routes,
        auto_update: &status.auto_update,
    };
    let mut h = Sha256::new();
    h.update(STATUS_HASH_DOMAIN);
    h.update(serde_json::to_vec(&part).ok()?);
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

impl PeerHostStatus {
    /// This status without its slow-changing part (sent with `statusUnchanged`).
    pub fn without_stable_part(mut self) -> Self {
        self.capabilities = Vec::new();
        self.providers = Vec::new();
        self.provider_routes = Vec::new();
        self.auto_update = None;
        self
    }

    /// A `statusUnchanged` status completed from `held`, the full status whose hash was sent.
    pub fn with_stable_part_of(mut self, held: &PeerHostStatus) -> Self {
        self.capabilities = held.capabilities.clone();
        self.providers = held.providers.clone();
        self.provider_routes = held.provider_routes.clone();
        self.auto_update = held.auto_update.clone();
        self
    }
}

#[cfg(test)]
#[path = "peer_mux_tests.rs"]
mod tests;
