//! Paired browsers over Pen: the `goat2-chrome` service (pen/protocol/CONTRACT.md "Browser clients").
//!
//! The service is registered only while a browser may use it, with exactly the listed keys, and never shares the client
//! list of the phones. Who a browser is and what it may do stays with the caller, which gets the streams.

use std::time::{Duration, Instant};

use goat2_host_peer::pen_retry::{Reopens, next_restart};
use goat2_mesh::pen::{
    Delivery, DeliveryPin, OpError, PenNode, RegistrationEvent, ServiceFrom, ServiceKey, Snapshot,
    SnapshotWatch, listen_deliveries, register, watch_snapshots,
};
use tokio::sync::{mpsc, watch};

use crate::pen_snapshot::node_info;
use crate::phones::NodeInfo;

pub const SERVICE: &str = "goat2-chrome";
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);

/// A list id and Noise key for each browser.
pub type Listed = Vec<(String, String)>;

/// Runs until dropped, which ends the registration and every session under it. `listed` reads the browsers that may
/// connect from `state`. `on_node` hears where they can dial this node, or why they cannot.
pub async fn run<T>(
    node: PenNode,
    mut state: watch::Receiver<T>,
    listed: fn(&T) -> Listed,
    on_node: impl Fn(Result<NodeInfo, String>),
    streams: mpsc::Sender<(String, Delivery)>,
) {
    let mut wait = Duration::ZERO;
    loop {
        if listed(&state.borrow()).is_empty() {
            on_node(Err("no browser is paired".into()));
        }
        if state.wait_for(|s| !listed(s).is_empty()).await.is_err() {
            return;
        }
        let started = Instant::now();
        let ended = match node.check_channel() {
            Ok(()) if node.left_mesh() => Err("this machine left its Pen mesh".into()),
            Ok(()) => session(&node, &mut state, listed, &on_node, &streams).await,
            Err(err) => Err(err.to_string()),
        };
        if let Err(why) = ended {
            tracing::debug!(%why, "pen service goat2-chrome ended");
            on_node(Err(why));
            wait = next_restart(wait, started.elapsed());
            tokio::time::sleep(wait).await;
        }
    }
}

/// Ends without an error once no browser is listed.
async fn session<T>(
    node: &PenNode,
    state: &mut watch::Receiver<T>,
    listed: fn(&T) -> Listed,
    on_node: &impl Fn(Result<NodeInfo, String>),
    streams: &mpsc::Sender<(String, Delivery)>,
) -> Result<(), String> {
    let mut snapshots = Snapshots::new(node);
    let mut snapshot = snapshots.open().await?;
    let key = ServiceKey::random();
    let (_pin, pin) = watch::channel(DeliveryPin {
        channel: node.channel,
        key: key.clone(),
        name: SERVICE.into(),
        mesh: snapshot.mesh.clone(),
        self_id: snapshot.self_id.clone(),
    });
    let mut listener = listen_deliveries(pin).await.map_err(|e| e.to_string())?;
    let mut registration = register(node, SERVICE, listener.port, &key)
        .await
        .map_err(|e| e.to_string())?;
    let (mut generation, mut sent) = (0, Listed::new());
    loop {
        let list = listed(&state.borrow_and_update());
        if list.is_empty() {
            return Ok(());
        }
        if list != sent {
            generation += 1;
            let applied = registration.set_clients(generation, &list).await;
            applied.map_err(|err| match err {
                // By a node older than v1.22, or for a key that is, or was, a machine's.
                OpError::Refused => "Pen refused the list of browsers. Update Pen.".into(),
                err => err.to_string(),
            })?;
            sent = list;
        }
        on_node(node_info(node, &snapshot).ok_or_else(|| "Pen does not list this machine".into()));
        tokio::select! {
            changed = state.changed() => changed.map_err(|e| e.to_string())?,
            delivery = listener.deliveries.recv() => {
                let delivery = delivery.ok_or("the delivery listener closed")?;
                // Any machine of the mesh can call the service too. Only a listed browser gets through.
                if let ServiceFrom::Client(client) = &delivery.identity.from
                    && !client.account_verified
                    && sent.iter().any(|(id, key)| *id == client.id && *key == client.noise_pub)
                {
                    let _ = streams.try_send((client.id.clone(), delivery));
                }
            }
            event = registration.events.recv() => {
                if matches!(event, None | Some(RegistrationEvent::Closed | RegistrationEvent::Replaced { .. })) {
                    return Err("the registration ended".into());
                }
            }
            next = snapshots.next() => {
                let next = next?;
                if (&next.mesh, &next.self_id) != (&snapshot.mesh, &snapshot.self_id) {
                    return Err("the node's mesh or identity changed".into());
                }
                snapshot = next;
            }
        }
    }
}

/// The node's snapshots. A watch that ends is opened again, while the registration and its sessions stay.
struct Snapshots<'a> {
    node: &'a PenNode,
    watch: Option<SnapshotWatch>,
    reopens: Reopens,
    reopen_at: Option<tokio::time::Instant>,
}

impl<'a> Snapshots<'a> {
    fn new(node: &'a PenNode) -> Self {
        Self {
            node,
            watch: None,
            reopens: Reopens::default(),
            reopen_at: None,
        }
    }

    async fn open(&mut self) -> Result<Snapshot, String> {
        let first = async {
            let mut watch = watch_snapshots(self.node)
                .await
                .map_err(|e| e.to_string())?;
            let first = watch.snapshots.recv().await;
            Ok::<_, String>((watch, first))
        };
        let (watch, first) = tokio::time::timeout(SNAPSHOT_TIMEOUT, first)
            .await
            .map_err(|_| "Pen did not answer")??;
        self.watch = Some(watch);
        first
            .filter(|first| !first.mesh.is_empty() && !first.self_id.is_empty())
            .ok_or_else(|| "this machine is in no Pen mesh".into())
    }

    /// Safe to drop and call again. An error means that the watch kept ending.
    async fn next(&mut self) -> Result<Snapshot, String> {
        loop {
            if let Some(watch) = &mut self.watch {
                if let Some(next) = watch.snapshots.recv().await {
                    return Ok(next);
                }
                self.watch = None;
            }
            let at = match self.reopen_at {
                Some(at) => at,
                None => {
                    let wait = self.reopens.next(Instant::now());
                    let wait = wait.ok_or("Pen's snapshot watch kept ending")?;
                    *self.reopen_at.insert(tokio::time::Instant::now() + wait)
                }
            };
            tokio::time::sleep_until(at).await;
            let opened = self.open().await;
            self.reopen_at = None;
            match opened {
                Ok(next) => return Ok(next),
                Err(_) => self.watch = None,
            }
        }
    }
}
