//! mDNS DNS-SD: packet codec, advertiser, browser and the mesh-filtered candidate cache.
//!
//! Owner: lane P1-E (discovery). Ports: `pen/internal/mdns/wire.go`, `discovery.go`, and the browse schedule and
//! candidate rules of `pen/internal/daemon/mdns.go` (the daemon wiring itself is P2-F).
//!
//! Peers advertise `_pen._tcp.local.` on 224.0.0.251:5353 with TTL 120 s and re-announce at TTL/2. A browser sends a
//! PTR query and collects answers for 2 s, listens passively for 30 s, and asks again; a goodbye (TTL 0) holds the
//! entry for 1 s and triggers a requery at most every 250 ms. The cache admits only the node's mesh, clamps TTLs to
//! 240 s and bounds peers, addresses, capabilities and TXT. Every packet this module writes is byte-equal to Go's, and
//! it decodes Go's corpus (`tests/vectors/discovery-mdns.json`) to equal values; live multicast runs both ways against
//! a Go child in `tests/discovery_live.rs`.

mod advertiser;
mod browser;
mod cache;
mod record;
mod runtime;
mod source;
mod transport;
mod wire;

pub use advertiser::{
    Advertiser, AdvertiserOptions, NowFn, RATE_LIMIT_BURST, RATE_LIMIT_MAX_SOURCES,
    RATE_LIMIT_REFILL_PER_SEC,
};
pub use browser::{
    BROWSE_EVERY, BROWSE_WINDOW, Browser, BrowserOptions, MAX_DIRECT_CANDIDATE_URLS,
    REQUERY_MIN_GAP, direct_candidate_urls, exclude_self,
};
pub use cache::{Cache, GOODBYE_HOLD};
pub use record::{
    MAX_ADDRS_PER_PEER, MAX_CACHED_PEERS, MAX_CAPS_PER_PEER, MAX_TTL, Record, is_valid_peer_addr,
    parse_response,
};
pub use runtime::{Discovery, DiscoveryOptions};
pub use source::{PacketSource, Prefix, is_valid_on_link_source, local_interface_prefixes};
pub use transport::{MemoryBus, MemoryTransport, MulticastOptions, MulticastTransport, Transport};
pub use wire::*;

/// Why an advertiser or browser call failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An advertiser record without an instance name.
    #[error("mdns: advertiser requires non-empty Record.Instance")]
    EmptyInstance,
    /// `start` on a running advertiser.
    #[error("mdns: advertiser already started")]
    AlreadyStarted,
    /// A packet that could not be built.
    #[error(transparent)]
    Wire(#[from] WireError),
    /// The transport failed.
    #[error("mdns: {0}")]
    Io(#[from] std::io::Error),
}
