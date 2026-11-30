//! This host's Pen 2 service `goat2` (R-D S14; owner-approved design, 2026-11-30): the server side of real remote
//! links. The host finds its channel's node from its own data folder (`<data dir>/pen`: `~/.goat2/pen` for release,
//! `~/.goat2-dev/pen` for Dev, so a Dev host never touches the release node and a test host with a scratch data
//! folder finds none), watches the node's snapshot, registers `goat2` with a loopback delivery listener (proof
//! before any byte, 16 handshakes, 32 per node, 128 in total) and hands each proved delivery that
//! [PeerAccess::peer_may] allows to the peer router. Members come from the snapshot: one that leaves loses its
//! streams at once; a new mesh or node id starts the service over. No node, or a node in no mesh: nothing is
//! registered, and the host tries again later.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_mesh::pen::{
    DeliveryListener, PenChannel, PenNode, Registration, RegistrationEvent, ServiceKey,
    listen_deliveries, register, watch_snapshots,
};
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::ws::WsOptions;
use crate::ws::peer::{PeerAccess, accept_delivery, peer_router, serve_peers};

/// The service name other hosts dial.
pub const SERVICE: &str = "goat2";

/// After a node was not found or a watch ended, try again this much later.
const RETRY: Duration = Duration::from_secs(30);

/// The Pen channel of a host: the Dev app's data folder `.goat2-dev` (exactly that name) is Dev, any other release
/// (lane E P3 on 680b773895: a scratch folder named "x-dev" must not pick Dev).
pub fn pen_channel(data_dir: &Path) -> PenChannel {
    let dev = data_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == ".goat2-dev");
    if dev {
        PenChannel::Dev
    } else {
        PenChannel::Release
    }
}

/// This host's node: `<data dir>/pen` of its channel (never `$GOAT2_PEN_HOME` from the environment).
pub fn pen_node(data_dir: &Path) -> PenNode {
    let dir = data_dir.join("pen");
    let dir = dir.to_string_lossy();
    PenNode::locate(
        Some(&dir),
        Path::new("/"),
        Path::new("/"),
        pen_channel(data_dir),
    )
}

/// What a run needs to link the other members' cards (R-D S16).
#[derive(Clone)]
pub struct MeshParts {
    pub links: Arc<crate::remote_links::RemoteLinks>,
    pub bindings: Arc<crate::pen_links::Bindings>,
    pub alerts: Arc<crate::pen_links::IdentityAlerts>,
    /// Where the current run's member links live (forget_machine reads it).
    pub current: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
    /// This machine's phones: every registration gets their list (service.clients), R-D phones slice 3b.
    pub phones: Arc<crate::phones::Phones>,
}

/// Runs the service until the returned task is aborted (host shutdown).
pub fn spawn(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let node = pen_node(&data_dir);
        loop {
            if node.check_channel().is_ok() && !node.left_mesh() {
                match session(&host, &node, options, &mesh).await {
                    Ok(()) => tracing::info!("pen service goat2 ended; starting it again later"),
                    Err(reason) => tracing::debug!(%reason, "pen service goat2 not running"),
                }
            }
            tokio::time::sleep(RETRY).await;
        }
    })
}

/// One run: from the first snapshot until the watch, the registration or the node's identity changes.
async fn session(
    host: &Arc<dyn WsHost>,
    node: &PenNode,
    options: WsOptions,
    mesh: &MeshParts,
) -> Result<(), String> {
    let mut snapshots = watch_snapshots(node).await.map_err(|e| e.to_string())?;
    let first = snapshots
        .snapshots
        .recv()
        .await
        .ok_or("the snapshot watch closed")?;
    if first.mesh.is_empty() || first.self_id.is_empty() {
        return Err("this node is in no mesh".into());
    }
    let key = ServiceKey::random();
    let (_pin_tx, pin) = watch::channel(goat2_mesh::pen::DeliveryPin {
        channel: node.channel,
        key: key.clone(),
        name: SERVICE.into(),
        mesh: first.mesh.clone(),
        self_id: first.self_id.clone(),
    });
    let access = PeerAccess::new(first.self_id.clone());
    access.set_members(member_ids(&first));
    // axum runs each accepted stream in its own task, so aborting the server does not end them: when this run ends
    // (returned or aborted on shutdown), every stream it admitted closes through its access (review of 680b7738955,
    // P1)
    let _close = CloseOnDrop(access.clone());
    let mut listener: DeliveryListener = listen_deliveries(pin).await.map_err(|e| e.to_string())?;
    let mut registration: Registration = register(node, SERVICE, listener.port, &key)
        .await
        .map_err(|e| e.to_string())?;
    // the events stay with this run; the registration is shared with the phone list, which sends its ops on it
    let mut events = std::mem::replace(&mut registration.events, mpsc::channel(1).1);
    let registration = Arc::new(registration);
    mesh.phones.set_node(node_info(node, &first));
    mesh.phones.attach(registration.clone()).await;
    let _phones = DetachOnDrop(mesh.phones.clone());
    tracing::info!(mesh = %first.mesh, node = %first.self_id, "pen service goat2 registered");
    let (peers, peer_rx) = mpsc::channel(128);
    let server = tokio::spawn(serve_peers(
        peer_rx,
        peer_router(host.clone(), access.clone(), options),
    ));
    let _server = AbortOnDrop(server);
    // a phone's pairing streams (service-pair on this machine's invite): the pairing handler, never the peer router
    let (pairings, pairing_rx) = mpsc::channel(16);
    let machine_host = host.clone();
    let pairing_server = tokio::spawn(crate::phone_pairing::serve_pairings(
        pairing_rx,
        crate::phone_pairing::pairing_router(
            Arc::new(move || crate::phone_pairing::phone_machine(machine_host.as_ref())),
            mesh.phones.clone(),
        ),
    ));
    let _pairing_server = AbortOnDrop(pairing_server);
    // the other members' cards: one link per member through Pen (no Pen binary: this run serves but does not dial)
    let pen_links = crate::pen_links::pen_binary(node.channel).map(|binary| {
        crate::pen_links::PenLinks::new(
            node.clone(),
            binary,
            first.self_id.clone(),
            mesh.links.clone(),
            mesh.bindings.clone(),
            mesh.alerts.clone(),
        )
    });
    if let Some(links) = &pen_links {
        links.sync(&first.members);
    }
    *mesh.current.lock().unwrap_or_else(|p| p.into_inner()) = pen_links.clone();
    let _current = ClearOnDrop(mesh.current.clone());
    loop {
        tokio::select! {
            delivery = listener.deliveries.recv() => {
                let Some(delivery) = delivery else { return Ok(()) };
                if let goat2_mesh::pen::ServiceFrom::Pairing(pairing) = &delivery.identity.from {
                    let pairing = pairing.clone();
                    tracing::info!("phone pairing stream accepted");
                    // a full queue closes the stream (the phone sees the stream break and tries again)
                    let _ = pairings.try_send((crate::ws::peer::peer_io(delivery.rest, delivery.stream), pairing));
                    continue;
                }
                if let Some(peer) = accept_delivery(&access, delivery) {
                    // the router's queue is as deep as the listener's live places: a full one closes the stream
                    let _ = peers.try_send(peer);
                }
            }
            snapshot = snapshots.snapshots.recv() => {
                let Some(snapshot) = snapshot else { return Ok(()) };
                if snapshot.mesh != first.mesh || snapshot.self_id != first.self_id {
                    // another mesh or node identity: every stream of this run ends and the service starts over
                    return Ok(());
                }
                access.set_members(member_ids(&snapshot));
                mesh.phones.set_node(node_info(node, &snapshot));
                if let Some(links) = &pen_links {
                    links.sync(&snapshot.members);
                }
            }
            event = events.recv() => match event {
                // an invite that is used up or burned ends at the node; its waiting pairings end at expiry or answer
                Some(RegistrationEvent::Line(_))
                | Some(RegistrationEvent::InviteExhausted { .. })
                | Some(RegistrationEvent::InviteBurned { .. }) => {}
                Some(RegistrationEvent::Replaced { .. }) | Some(RegistrationEvent::Closed) | None => return Ok(()),
            },
            // the node did not take the phone list: a broken registration stays broken, so register again
            () = mesh.phones.rejoin_wanted() => return Ok(()),
        }
    }
}

/// What the phone invites need from a snapshot: this node's id and Noise key and its relays.
fn node_info(
    node: &PenNode,
    snapshot: &goat2_mesh::pen::Snapshot,
) -> Option<crate::phones::NodeInfo> {
    let me = snapshot
        .members
        .iter()
        .find(|m| m.node_id == snapshot.self_id)?;
    Some(crate::phones::NodeInfo {
        channel: node.channel,
        node_id: snapshot.self_id.clone(),
        noise_pub: goat2_mesh::pen::decode_key32(&me.noise_pub)?,
        relays: snapshot.relays.iter().map(|r| r.url.clone()).collect(),
    })
}

fn member_ids(snapshot: &goat2_mesh::pen::Snapshot) -> BTreeSet<String> {
    snapshot.members.iter().map(|m| m.node_id.clone()).collect()
}

struct ClearOnDrop(Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>);

impl Drop for ClearOnDrop {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).take();
    }
}

struct DetachOnDrop(Arc<crate::phones::Phones>);

impl Drop for DetachOnDrop {
    fn drop(&mut self) {
        self.0.detach();
    }
}

struct CloseOnDrop(Arc<PeerAccess>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close_all();
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_channel_and_node_come_from_the_data_folder() {
        assert_eq!(
            pen_channel(Path::new("/Users/u/.goat2-dev")),
            PenChannel::Dev
        );
        assert_eq!(
            pen_channel(Path::new("/Users/u/.goat2")),
            PenChannel::Release
        );
        assert_eq!(pen_channel(Path::new("/tmp/scratch")), PenChannel::Release);
        assert_eq!(pen_channel(Path::new("/tmp/x-dev")), PenChannel::Release);
        let dev = pen_node(Path::new("/Users/u/.goat2-dev"));
        assert_eq!(
            (dev.dir, dev.channel),
            (PathBuf::from("/Users/u/.goat2-dev/pen"), PenChannel::Dev)
        );
        // a scratch data folder (every test host) finds no node: nothing is registered anywhere
        let scratch = tempfile::tempdir().unwrap();
        assert!(pen_node(scratch.path()).check_channel().is_err());
    }
}
