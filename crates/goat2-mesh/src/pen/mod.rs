//! Pen 2 node, seen from a program on the same machine (pen/protocol/CONTRACT.md "Services",
//! "Traffic counters").

mod control;
mod dial;
pub mod discovery;
mod home;
mod invite;
mod key;
mod listener;
mod proof;
mod service;
mod snapshot;

pub use control::{
    ControlError, InviteWas, OpError, Registration, RegistrationEvent, ReportError, TrafficReport,
    connect, register, register_on, relay_bytes_24h, report_traffic, taken_list_answer,
};
pub use dial::{
    DirectClass, OpenError, PATH_LINE_CAP, PathWatch, PenPath, READY_DEADLINE, ServiceStream,
    ServiceTarget, open_service, parse_path_line,
};
pub use discovery::{
    DEFAULT_TTL_SECS, DiscoveredPeer, DiscoveryCache, MDNS_MULTICAST_V4, MDNS_PORT,
    MDNS_SERVICE_TYPE, MdnsError, MdnsTransport, UdpMdnsTransport, decode_response, discover_peers,
    discover_peers_into_cache, encode_announcement, encode_ptr_query,
};
pub use home::{NodeError, PenChannel, PenNode};
pub use invite::{
    InviteSecret, PAIR_QR_MAX_DIRECT, PAIR_QR_VERSION, PAIR_QR_VERSION_DIRECT, PairQrError,
    invite_id, invite_psk, pair_code, pair_code_from_sas, pair_link, pair_qr, pair_qr_direct,
    qr_direct_addrs,
};
pub use key::{ServiceKey, decode_key32, encode_key32, valid_service_name};
pub use listener::{Delivery, DeliveryListener, LiveStream, listen_deliveries};
pub use proof::{DELIVERY_DEADLINE, DeliveryPin, ProofError, ProvenDelivery, prove_delivery};
pub use service::{
    SERVICE_LINE1_CAP, SERVICE_LINE3_CAP, ServiceCaller, ServiceClient, ServiceFrom,
    ServiceIdentity, ServiceLineError, ServicePairing, ServicePin, parse_service_hello,
    service_answer, verify_service_identity,
};
pub use snapshot::{
    SNAPSHOT_LINE_CAP, Snapshot, SnapshotMember, SnapshotRelay, SnapshotRevoked, SnapshotWatch,
    WatchStale, parse_snapshot, watch_snapshots,
};

/// The service name GOAT 2 hosts register with their Pen 2 node (PRD part4/plan.md: `service goat2`).
pub const GOAT2_SERVICE: &str = "goat2";
