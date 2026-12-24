//! Pen 2 node, seen from a program on the same machine (pen/protocol/CONTRACT.md "Services",
//! "Traffic counters").

mod control;
mod dial;
mod home;
mod impl_select;
mod invite;
mod key;
mod listener;
mod proof;
mod service;
mod snapshot;
mod ssh_dir;
mod webhook;
pub use webhook::{MemberKeys, attach_webhooks, member_keys};

pub use control::{
    ControlError, ControlStream, DirectSetAnswer, IMPL_CHECK_DEADLINE, InviteWas, NodeStatus,
    OpError, Registration, RegistrationEvent, ReportError, ServiceClientEntry, TrafficReport,
    check_impl, connect, connect_with, register, register_on, register_on_as, relay_bytes_24h,
    report_traffic, set_code_join_relay, set_direct, taken_list_answer,
};
pub use dial::{
    DirectClass, OpenError, PATH_LINE_CAP, PathWatch, PenPath, READY_DEADLINE, ServiceStream,
    ServiceTarget, open_service, parse_path_line,
};
pub use home::{NodeError, PenChannel, PenNode, parse_founder_node_id_from_mesh_json};
pub use impl_select::{
    IMPL_CHECK_LINE, IMPL_MISMATCH_GO, IMPL_UNVERIFIED_CODE, IMPL_YIELD_LINE, ImplFallback,
    ImplSelection, PEN_IMPL_ENV, PenImpl, ResolvedImpl, fall_back_to_go, impl_fallback,
    impl_resolution, impl_selection, impl_status, init_impl_selection, marked_rust,
    refused_unverified, report_pen_running, report_rust_binary_missing, report_rust_daemon,
    rust_binary_missing, rust_daemon_reported, watch_impl_status,
};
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
