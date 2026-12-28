//! This Hub's live connection to the relays that serve its public webhooks, through the machine's Pen daemon (op
//! webhook.attach). It stores what relays deliver, keeps their route tables in step with gateway.sqlite, and carries a
//! transfer's relay operations.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc as blocking;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::public_webhook::{
    OldHubWebhookLeaseRevoked, PublicWebhookBindingState, PublicWebhookDelivery, WebhookBindUpdate,
    WebhookEdgeAck,
};
use goat2_host_core::gateway::edge::handle_relay_delivery;
use goat2_host_core::gateway::store::{GatewayStore, PublicRouteTask, PublicWebhookRoute};
use goat2_host_core::gateway::webhooks::WebhookIngressGateway;
use goat2_host_peer::pen::pen_node;
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_pen_proto::identity::{self, PenIdentity};
use goat2_pen_proto::webhook::{
    AckReason, Answer, BindUpdate, Delivery, EdgeAck, HostCommand, HostEvent, LeaseRevoked,
    Refusal, Registration, Request, ToNode, ToRelay, attach_len, encode_attach,
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::{Notify, Semaphore, mpsc};

use super::{
    NodeSigner, PeerKeys, RelayBinding, TransferError, WebhookRelayControl, log_recovery, recovery,
};

/// How long one relay request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const MIN_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(60);
/// Deliveries verified and stored at the same time.
const MAX_STORING: usize = 16;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

/// A relay's welcome on one uplink.
#[derive(Clone)]
struct Welcome {
    account_id: String,
    public_host: String,
    max_body_bytes: u32,
}

#[derive(Default)]
struct State {
    /// Set while the daemon has this host attached.
    commands: Option<mpsc::UnboundedSender<HostCommand>>,
    /// The links whose relay welcomed this Hub.
    welcomed: BTreeMap<u64, Welcome>,
    last_request: u32,
    waiting: HashMap<(u64, u32), blocking::Sender<Answer>>,
}

struct Inner {
    data_dir: PathBuf,
    gateway: Arc<GatewayStore>,
    identity: ProductionNodeIdentity,
    state: Mutex<State>,
    /// A relay welcomed this Hub: recover deferred transfers and register its routes.
    welcomed: Notify,
}

/// The live relay side of public webhooks. Every operation answers RelayUnavailable while no relay is connected.
#[derive(Clone)]
pub struct LivePenWebhookRelayControl(Arc<Inner>);

impl LivePenWebhookRelayControl {
    pub fn new(data_dir: &Path, gateway: Arc<GatewayStore>) -> Self {
        LivePenWebhookRelayControl(Arc::new(Inner {
            data_dir: data_dir.to_owned(),
            gateway,
            identity: ProductionNodeIdentity {
                data_dir: data_dir.to_owned(),
            },
            state: Mutex::default(),
            welcomed: Notify::new(),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Reconcile every transfer journal with what the relays know now.
    pub(super) fn recover(&self) {
        let me = &self.0;
        log_recovery(recovery::recover_with(
            &me.data_dir,
            &me.gateway,
            self,
            &me.identity,
            &me.identity,
            now_ms(),
        ));
    }

    /// Keep this host attached to its Pen daemon for as long as the task runs.
    pub(super) fn start(
        &self,
        approval: Arc<ApprovalValues>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let ingress = self.ingress(approval)?;
        let me = self.clone();
        Some(tokio::spawn(async move {
            let node = pen_node(&me.0.data_dir);
            let connected = async {
                let mut retry = MIN_RETRY;
                loop {
                    match goat2_mesh::pen::attach_webhooks(&node).await {
                        Ok(stream) => {
                            tracing::info!("attached to the Pen daemon for public webhooks");
                            retry = MIN_RETRY;
                            let ended = me.serve(stream, &ingress).await;
                            tracing::info!(?ended, "detached from the Pen daemon");
                        }
                        Err(error) => {
                            tracing::debug!(%error, "no Pen daemon takes webhooks");
                        }
                    }
                    tokio::time::sleep(retry).await;
                    retry = (retry * 2).min(MAX_RETRY);
                }
            };
            tokio::select! {
                () = connected => {}
                () = me.keep_in_step() => {}
            }
        }))
    }

    /// Its own view over the shared store, as the isolated listener has.
    pub(super) fn ingress(
        &self,
        approval: Arc<ApprovalValues>,
    ) -> Option<Arc<WebhookIngressGateway>> {
        match WebhookIngressGateway::with_store(Arc::new(now_ms), Arc::clone(&self.0.gateway)) {
            Ok(gateway) => Some(Arc::new(gateway.with_approval_values(approval))),
            Err(_) => {
                tracing::warn!("public webhook gateway init failed");
                None
            }
        }
    }

    /// Serve one attached connection until it ends.
    pub(super) async fn serve(
        &self,
        stream: impl AsyncRead + AsyncWrite + Send,
        ingress: &Arc<WebhookIngressGateway>,
    ) -> std::io::Result<()> {
        struct Detached<'a>(&'a LivePenWebhookRelayControl);
        impl Drop for Detached<'_> {
            fn drop(&mut self) {
                // Dropping the waiting senders ends every request under way.
                *self.0.state() = State::default();
                self.0.publish_offers();
            }
        }
        let (commands, mut outgoing) = mpsc::unbounded_channel::<HostCommand>();
        self.state().commands = Some(commands.clone());
        let _detached = Detached(self);
        let (mut reader, mut writer) = tokio::io::split(stream);
        let write = async {
            while let Some(command) = outgoing.recv().await {
                if let Some(bytes) = encode_attach(&command) {
                    writer.write_all(&bytes).await?;
                    writer.flush().await?;
                }
            }
            Ok(())
        };
        let storing = Arc::new(Semaphore::new(MAX_STORING));
        let read = async {
            loop {
                let mut header = [0; 4];
                reader.read_exact(&mut header).await?;
                let len = attach_len(header).ok_or(std::io::ErrorKind::InvalidData)?;
                let mut body = vec![0; len];
                reader.read_exact(&mut body).await?;
                match serde_json::from_slice(&body)? {
                    HostEvent::Up { .. } => {}
                    HostEvent::Down { link } => self.link_down(link),
                    HostEvent::Message { link, id, message } => match message {
                        ToNode::Welcome {
                            account_id,
                            public_host,
                            max_body_bytes,
                            ..
                        } => {
                            let welcome = Welcome {
                                account_id,
                                public_host,
                                max_body_bytes,
                            };
                            self.state().welcomed.insert(link, welcome);
                            self.publish_offers();
                            self.0.welcomed.notify_one();
                        }
                        ToNode::NotEntitled => {
                            tracing::info!(
                                "a relay offers public webhooks, but not to this account"
                            );
                        }
                        ToNode::Answer { answer } => {
                            let waiting = self.state().waiting.remove(&(link, id));
                            if let Some(waiting) = waiting {
                                let _ = waiting.send(answer);
                            }
                        }
                        ToNode::Deliver { delivery, .. } => {
                            let (ingress, store) =
                                (Arc::clone(ingress), Arc::clone(&self.0.gateway));
                            let (commands, storing) = (commands.clone(), Arc::clone(&storing));
                            tokio::spawn(async move {
                                let _turn = storing.acquire_owned().await;
                                let (ack, reason) = tokio::task::spawn_blocking(move || {
                                    handle_relay_delivery(&ingress, &store, &contract(delivery))
                                })
                                .await
                                .unwrap_or((WebhookEdgeAck::Rejected(503), None));
                                let message = ToRelay::Ack {
                                    ack: wire_ack(ack),
                                    reason: reason.and_then(AckReason::from_name),
                                };
                                let _ = commands.send(HostCommand { link, id, message });
                            });
                        }
                    },
                }
            }
        };
        tokio::select! {
            r = write => r,
            r = read => r,
        }
    }

    #[cfg(test)]
    pub(super) fn welcomed_relays(&self) -> usize {
        self.state().welcomed.len()
    }

    fn link_down(&self, link: u64) {
        {
            let mut state = self.state();
            state.welcomed.remove(&link);
            state.waiting.retain(|(of, _), _| *of != link);
        }
        self.publish_offers();
    }

    fn publish_offers(&self) {
        let hosts = self
            .state()
            .welcomed
            .values()
            .map(|w| (w.public_host.clone(), w.max_body_bytes))
            .collect();
        self.0.gateway.relay_offers().set(hosts);
    }

    /// Tell the relays about this Hub's routes whenever one connects or a route changes.
    pub(super) async fn keep_in_step(&self) {
        let mut changed = self.0.gateway.relay_offers().routes_changed();
        loop {
            let connected = tokio::select! {
                () = self.0.welcomed.notified() => true,
                _ = changed.changed() => false,
            };
            let me = self.clone();
            let _ = tokio::task::spawn_blocking(move || {
                // Transfers first: they decide which routes are this Hub's.
                if connected {
                    me.recover();
                }
                me.register_routes();
            })
            .await;
        }
    }

    fn register_routes(&self) {
        let links = self.state().welcomed.clone();
        for (link, welcome) in links {
            let tasks = match self.0.gateway.public_route_tasks(&welcome.public_host) {
                Ok(tasks) => tasks,
                Err(error) => {
                    tracing::warn!(%error, "public webhook routes could not be read");
                    return;
                }
            };
            for task in tasks {
                if self.register_route(link, &welcome, task).is_err() {
                    // The link is gone. Its next welcome starts over.
                    break;
                }
            }
        }
    }

    fn register_route(
        &self,
        link: u64,
        welcome: &Welcome,
        task: PublicRouteTask,
    ) -> Result<(), TransferError> {
        let (route, request) = match &task {
            PublicRouteTask::Register(route) => {
                let registration = Registration {
                    account_id: welcome.account_id.clone(),
                    verified_custom_domain_host: None,
                    normalized_host: route.host.clone(),
                    opaque_token: route.token.clone(),
                    webhook_id: route.webhook_id.clone(),
                    hub_node_id: self.0.identity.node_id()?,
                    hub_epoch: route.hub_epoch,
                    max_body_bytes: route.max_body_bytes,
                    portable: route.portable,
                    hosted_relay_bearer_opt_in: route.forward_bearer,
                    offline_ttl_secs: 0,
                };
                (route, Request::Register { registration })
            }
            PublicRouteTask::Revoke(route) => (route, revoke(route)),
        };
        match (self.request(link, request)?, &task) {
            (Answer::Done, PublicRouteTask::Register(_)) => {}
            // A relay that holds no such route of this Hub has nothing left to drop.
            (
                Answer::Done
                | Answer::Refused {
                    reason: Refusal::WrongNode | Refusal::StaleEpoch,
                },
                PublicRouteTask::Revoke(_),
            ) => {
                if let Err(error) = self.0.gateway.forget_removed_route(route) {
                    tracing::warn!(webhook_id = %route.webhook_id, %error, "a revoked webhook route was not forgotten");
                }
            }
            (answer, _) => {
                tracing::warn!(webhook_id = %route.webhook_id, ?answer, "a relay refused a webhook route");
            }
        }
        Ok(())
    }

    /// Ask one relay and wait for its answer. Blocking: never call it on an async worker.
    fn request(&self, link: u64, request: Request) -> Result<Answer, TransferError> {
        const GONE: TransferError = TransferError::RelayUnavailable;
        let (id, answer) = {
            let mut state = self.state();
            state.last_request = state.last_request.wrapping_add(1);
            let id = state.last_request;
            let (tx, rx) = blocking::channel();
            let message = ToRelay::Request { request };
            let commands = state.commands.as_ref().ok_or(GONE)?;
            commands
                .send(HostCommand { link, id, message })
                .map_err(|_| GONE)?;
            state.waiting.insert((link, id), tx);
            (id, rx)
        };
        answer.recv_timeout(REQUEST_TIMEOUT).map_err(|_| {
            self.state().waiting.remove(&(link, id));
            GONE
        })
    }

    /// Ask the relays that may know a webhook, until one does: the relay of its route here, else every connected one.
    fn ask(&self, webhook_id: &str, request: Request) -> Result<Answer, TransferError> {
        let host = self
            .0
            .gateway
            .public_route(webhook_id)
            .map_err(|_| TransferError::Gateway)?
            .map(|route| route.host);
        let links: Vec<u64> = self
            .state()
            .welcomed
            .iter()
            .filter(|(_, w)| host.as_ref().is_none_or(|host| *host == w.public_host))
            .map(|(link, _)| *link)
            .collect();
        for link in links {
            match self.request(link, request.clone())? {
                Answer::Unknown => {}
                answer => return Ok(answer),
            }
        }
        Err(TransferError::RelayUnavailable)
    }

    fn change(&self, webhook_id: &str, request: Request) -> Result<(), TransferError> {
        match self.ask(webhook_id, request)? {
            Answer::Done => Ok(()),
            // Nothing was decided: the same request may succeed later.
            Answer::Refused {
                reason: Refusal::Storage | Refusal::NotEntitled,
            } => Err(TransferError::RelayUnavailable),
            _ => Err(TransferError::RelayState),
        }
    }
}

fn revoke(route: &PublicWebhookRoute) -> Request {
    Request::Revoke {
        webhook_id: route.webhook_id.clone(),
        hub_epoch: route.hub_epoch,
    }
}

fn contract(d: Delivery) -> PublicWebhookDelivery {
    PublicWebhookDelivery {
        webhook_id: d.webhook_id,
        hub_epoch: d.hub_epoch,
        url_secret: d.url_secret,
        headers: d.headers,
        path: d.path,
        query: d.query,
        body_b64: d.body_b64,
        peer_ip: d.peer_ip,
        received_at_ms: d.received_at_ms,
    }
}

fn wire_ack(ack: WebhookEdgeAck) -> EdgeAck {
    match ack {
        WebhookEdgeAck::Stored => EdgeAck::Stored,
        WebhookEdgeAck::Duplicate => EdgeAck::Duplicate,
        WebhookEdgeAck::Rejected(status) => EdgeAck::Rejected(status),
        WebhookEdgeAck::HubOffline => EdgeAck::HubOffline,
        WebhookEdgeAck::HubStoreTimeout => EdgeAck::HubStoreTimeout,
    }
}

impl WebhookRelayControl for LivePenWebhookRelayControl {
    fn hold(
        &self,
        webhook_id: &str,
        target_node_id: &str,
        proof: &OldHubWebhookLeaseRevoked,
    ) -> Result<(), TransferError> {
        let request = Request::Hold {
            webhook_id: webhook_id.to_owned(),
            target_node_id: target_node_id.to_owned(),
            proof: LeaseRevoked {
                hub_epoch: proof.hub_epoch,
                node_id: proof.node_id.clone(),
                revoked_at_ms: proof.revoked_at_ms,
                sig: proof.sig.clone(),
            },
        };
        self.change(webhook_id, request)
    }

    fn release(&self, webhook_id: &str, hub_epoch: u64) -> Result<(), TransferError> {
        let request = Request::Release {
            webhook_id: webhook_id.to_owned(),
            hub_epoch,
        };
        self.change(webhook_id, request)
    }

    fn binding(&self, webhook_id: &str) -> Result<RelayBinding, TransferError> {
        let request = Request::Binding {
            webhook_id: webhook_id.to_owned(),
        };
        match self.ask(webhook_id, request)? {
            Answer::Binding {
                hub_epoch,
                hub_node_id,
                migrating,
            } => Ok(RelayBinding {
                hub_epoch,
                active_hub_node_id: Some(hub_node_id),
                state: if migrating {
                    PublicWebhookBindingState::Migrating
                } else {
                    PublicWebhookBindingState::Active
                },
                expired: false,
            }),
            _ => Err(TransferError::RelayUnavailable),
        }
    }

    fn publish_bind_update(&self, update: &WebhookBindUpdate) -> Result<(), TransferError> {
        let request = Request::PublishBindUpdate {
            update: BindUpdate {
                webhook_id: update.webhook_id.clone(),
                hub_epoch: update.hub_epoch,
                hub_node_id: update.hub_node_id.clone(),
                issued_at_ms: update.issued_at_ms,
                sig: update.sig.clone(),
            },
        };
        self.change(&update.webhook_id, request)
    }
}

/// This machine's Pen identity and, for the other machines, the keys its daemon lists for the mesh right now.
struct ProductionNodeIdentity {
    data_dir: PathBuf,
}

impl ProductionNodeIdentity {
    fn load(&self) -> Result<PenIdentity, TransferError> {
        let path = self
            .data_dir
            .join("pen")
            .join(goat2_pen_proto::node_identity::FILE);
        let bytes = std::fs::read(path).map_err(|_| TransferError::IdentityUnavailable)?;
        goat2_pen_proto::node_identity::decode(&bytes)
            .map_err(|_| TransferError::IdentityUnavailable)
    }

    /// The signing and key-agreement keys of a current member. A key that does not derive the node id is refused, so
    /// a secret is never sealed to a key somebody else put beside that id.
    fn member(&self, node_id: &str) -> Result<([u8; 32], [u8; 32]), TransferError> {
        const UNKNOWN: TransferError = TransferError::PeerKeyUnavailable;
        let node = pen_node(&self.data_dir);
        // A thread of its own: the caller may or may not be inside a runtime.
        let members = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            runtime.block_on(async {
                let keys = goat2_mesh::pen::member_keys(&node);
                tokio::time::timeout(REQUEST_TIMEOUT, keys).await.ok()?.ok()
            })
        })
        .join()
        .ok()
        .flatten()
        .ok_or(UNKNOWN)?;
        let member = members
            .into_iter()
            .find(|m| m.node_id == node_id)
            .ok_or(UNKNOWN)?;
        member_key_pair(&member.node_id, &member.sign_pub, &member.noise_pub).ok_or(UNKNOWN)
    }
}

pub(super) fn member_key_pair(
    node_id: &str,
    sign: &str,
    noise: &str,
) -> Option<([u8; 32], [u8; 32])> {
    let key = |raw: &str| -> Option<[u8; 32]> { URL_SAFE_NO_PAD.decode(raw).ok()?.try_into().ok() };
    let sign = key(sign)?;
    (identity::node_id(&sign) == node_id).then_some((sign, key(noise)?))
}

impl NodeSigner for ProductionNodeIdentity {
    fn node_id(&self) -> Result<String, TransferError> {
        Ok(self.load()?.node_id())
    }
    fn sign(&self, message: &[u8]) -> Result<String, TransferError> {
        let signature = self
            .load()?
            .sign_ed25519(message)
            .map_err(|_| TransferError::IdentityUnavailable)?;
        Ok(URL_SAFE_NO_PAD.encode(signature))
    }
}

impl PeerKeys for ProductionNodeIdentity {
    fn x25519_public(&self, node_id: &str) -> Result<[u8; 32], TransferError> {
        Ok(self.member(node_id)?.1)
    }
    fn ed25519_public(&self, node_id: &str) -> Result<[u8; 32], TransferError> {
        Ok(self.member(node_id)?.0)
    }
    fn own_x25519_secret(&self) -> Result<[u8; 32], TransferError> {
        Ok(*self.load()?.noise_priv())
    }
}
