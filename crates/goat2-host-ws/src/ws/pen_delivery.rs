//! Routes the host Pen service's proved deliveries to the phone, pairing and peer routers, and sets up the temporary
//! web session store those deliveries are checked against. The Pen service loop itself stays in goat2-host.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_host_mesh::temp_web_sessions::TemporaryWebSessions;
use tokio::sync::mpsc;

use super::peer::{Peer, PeerAccess, PeerIo, accept_delivery, peer_io};
use super::phone::{PhoneDeliveryClient, accept_phone_delivery, accept_temp_web_delivery};
use crate::phones::Phones;

/// The temporary web sessions the Pen service admits: the store the account HTTP routes share for `data_dir` (in
/// memory without one), and the task that keeps replaying revocations to Pen until they land.
pub fn temp_web_sessions_for_pen_service(
    data_dir: Option<&Path>,
) -> (
    Arc<TemporaryWebSessions>,
    Option<tokio::task::JoinHandle<()>>,
) {
    let sessions = data_dir
        .map(crate::account_http::shared_temp_web_sessions_for_data_dir)
        .unwrap_or_else(TemporaryWebSessions::in_memory);
    let replay = data_dir.map(|dir| {
        let client: Arc<dyn crate::account_http::PenAccountClient> = Arc::new(
            crate::account_http::SocketPenAccountClient::new(dir.to_path_buf()),
        );
        crate::account_http::spawn_temp_web_revocation_replay_loop(
            client,
            sessions.clone(),
            Duration::from_secs(2),
        )
    });
    (sessions, replay)
}

/// Routes one proved Pen delivery strictly by its `ServiceFrom` variant:
/// - `Pairing` -> pairing router only,
/// - `Client` -> listed-phone check -> dedicated phone router only (never `peer_router`),
/// - `TemporaryWeb` -> revocation/TTL check -> dedicated phone router as read-only `TemporaryWeb`,
/// - `Member` -> member check (`accept_delivery`) -> peer router only.
///
/// `links` learns which members open streams to this host.
#[allow(clippy::too_many_arguments)] // reason: one destination per kind of caller, and what admits it
pub fn dispatch_delivery(
    delivery: goat2_mesh::pen::Delivery,
    access: &PeerAccess,
    links: Option<&goat2_host_mesh::pen_links::PenLinks>,
    phones: &Phones,
    temp_web: &TemporaryWebSessions,
    pairings: &mpsc::Sender<(PeerIo, goat2_mesh::pen::ServicePairing)>,
    phone_streams: &mpsc::Sender<(PeerIo, PhoneDeliveryClient)>,
    peers: &mpsc::Sender<(PeerIo, Peer)>,
) {
    match &delivery.identity.from {
        goat2_mesh::pen::ServiceFrom::Pairing(pairing) => {
            let pairing = pairing.clone();
            tracing::info!(target: "goat2_host::pen_service", "phone pairing stream accepted");
            // a full queue closes the stream (the phone sees the stream break and tries again)
            let _ = pairings.try_send((peer_io(delivery.rest, delivery.stream), pairing));
        }
        goat2_mesh::pen::ServiceFrom::Client(client) => {
            let client = client.clone();
            if let Some((io, client)) =
                accept_phone_delivery(phones, client, delivery.rest, delivery.stream)
            {
                let _ = phone_streams.try_send((io, PhoneDeliveryClient::Client(client)));
            }
        }
        goat2_mesh::pen::ServiceFrom::TemporaryWeb(client) => {
            let client = client.clone();
            if let Some(temp) =
                accept_temp_web_delivery(temp_web, client, delivery.rest, delivery.stream)
            {
                let _ = phone_streams.try_send(temp);
            }
        }
        goat2_mesh::pen::ServiceFrom::Member(_) => {
            if let Some(peer) = accept_delivery(access, delivery) {
                if let Some(links) = links {
                    links.note_inbound_stream(&peer.1.node_id);
                }
                // the router's queue is as deep as the listener's live places: a full one closes the stream
                let _ = peers.try_send(peer);
            }
        }
    }
}
