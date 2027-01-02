//! Pen 2 node, seen from a program on the same machine (pen/protocol/CONTRACT.md "Services",
//! "Traffic counters").

mod candidate;
mod control;
mod dial;
mod home;
mod invite;
mod key;
mod listener;
mod program;
mod proof;
mod service;
mod snapshot;
mod ssh_dir;
mod webhook;
pub use webhook::{MemberKeys, attach_webhooks, member_keys};

pub use candidate::{
    CandidateTier, DEFAULT_DIRECT_HEAD_START, DEFAULT_MAX_PARALLEL_DIRECT, DialCandidate,
    DirectFailureDiagnostics, DirectFailureReason, DirectFallbackRaceOutcome, ProbeRacePlan,
    ProbeRacePolicy, ScheduledProbe, classify_direct_ip, execute_probe_race,
    is_dialable_direct_addr, is_tailscale_ipv4, is_tailscale_ipv6, plan_probe_race,
    race_direct_and_fallback, rank_dial_candidates,
};
pub use control::{
    ControlError, ControlStream, DirectSetAnswer, InviteWas, NodeStatus, OpError, Registration,
    RegistrationEvent, ReportError, ServiceClientEntry, TrafficReport, connect, register,
    register_on, relay_bytes_24h, report_traffic, set_code_join_relay, set_direct,
    taken_list_answer,
};
pub use dial::{
    DirectClass, OpenError, PATH_LINE_CAP, PathWatch, PenPath, READY_DEADLINE, ServiceStream,
    ServiceTarget, open_service, parse_path_line,
};
pub use home::{NodeError, PenChannel, PenNode, parse_founder_node_id_from_mesh_json};
pub use invite::{
    InviteSecret, PAIR_QR_MAX_DIRECT, PAIR_QR_VERSION, PAIR_QR_VERSION_DIRECT, PairQrError,
    invite_id, invite_psk, pair_code, pair_code_from_sas, pair_link, pair_qr, pair_qr_direct,
    qr_direct_addrs,
};
pub use key::{ServiceKey, decode_key32, encode_key32, valid_service_name};
pub use listener::{Delivery, DeliveryListener, LiveStream, listen_deliveries};
pub use program::{LEGACY_GO_DAEMON, STATUS_PROBE_LINE, YIELD_LINE, binary_name, marked_rust};
pub use proof::{DELIVERY_DEADLINE, DeliveryPin, ProofError, ProvenDelivery, prove_delivery};
pub use service::{
    SERVICE_LINE1_CAP, SERVICE_LINE3_CAP, ServiceCaller, ServiceClient, ServiceFrom,
    ServiceIdentity, ServiceLineError, ServicePairing, ServicePin, ServiceTempWeb,
    parse_service_hello, service_answer, verify_service_identity,
};
pub use snapshot::{
    SNAPSHOT_LINE_CAP, Snapshot, SnapshotMember, SnapshotRelay, SnapshotRevoked, SnapshotWatch,
    WatchStale, parse_snapshot, watch_snapshots,
};
pub use ssh_dir::{MANAGED_PEN_ENV, isolated_ssh_dir, managed_pen_off};

/// The service name GOAT 2 hosts register with their Pen 2 node (PRD part4/plan.md: `service goat2`).
pub const GOAT2_SERVICE: &str = "goat2";
