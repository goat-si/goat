//! This Hub's live connection to the relays that serve its public webhooks, through the machine's Pen daemon (op
//! webhook.attach). It stores what relays deliver, keeps their route tables in step with gateway.sqlite, and carries a
//! transfer's relay operations.

use std::collections::{BTreeMap, HashMap, HashSet};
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
use goat2_host_core::gateway::edge::{handle_kept_delivery, handle_relay_delivery};
use goat2_host_core::gateway::store::{GatewayStore, PublicRouteTask, PublicWebhookRoute};
use goat2_host_core::gateway::webhooks::WebhookIngressGateway;
use goat2_host_peer::pen::pen_node;
use goat2_host_secrets::approval_values::ApprovalValues;
use goat2_pen_proto::identity::{self, PenIdentity};
use goat2_pen_proto::webhook::{
    AckReason, Answer, BindUpdate, Delivery, EdgeAck, HostCommand, HostEvent, LeaseRevoked,
    MAX_ROTATION_GRACE_SECS, PROTOCOL_OFFLINE, Refusal, Registration, Request, ToNode, ToRelay,
    attach_len, encode_attach,
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::{Notify, Semaphore, mpsc};

use super::offline_ttl::OfflineTtls;
use super::status::{
    RelayStatus, RelayTold, Revoked, Rotated, RouteState, RouteStatus, Uplink, Welcome,
};
use super::{
    NodeSigner, PeerKeys, RelayBinding, TransferError, WebhookRelayControl, log_recovery, recovery,
};

/// How long one relay request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const MIN_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(60);
/// Deliveries verified and stored at the same time.
const MAX_STORING: usize = 16;
/// Deliveries held in memory, with those being stored. The relay hears 503 for the ones past it.
const MAX_QUEUED: usize = 64;

pub(in crate::bot::auto_hub) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

/// How a relay took one change of a route.
enum Told {
    Done,
    /// The same request may succeed later.
    Later,
    Refused,
}

/// One pass over the routes with every connected relay.
#[derive(Default)]
struct Pass {
    done: HashSet<String>,
    /// Refused, or not answered.
    open: HashSet<String>,
    retry: bool,
}

#[derive(Default)]
struct State {
    /// Set while the daemon has this host attached.
    commands: Option<mpsc::UnboundedSender<HostCommand>>,
    /// The links to relays that serve webhooks.
    uplinks: BTreeMap<u64, Uplink>,
    last_request: u32,
    waiting: HashMap<(u64, u32), blocking::Sender<Answer>>,
}

impl State {
    /// The links whose relay welcomed this Hub.
    fn welcomed(&self) -> impl Iterator<Item = (u64, &Welcome)> {
        self.uplinks
            .iter()
            .filter_map(|(link, uplink)| Some((*link, uplink.welcome.as_ref()?)))
    }
}

struct Inner {
    data_dir: PathBuf,
    gateway: Arc<GatewayStore>,
    identity: Arc<ProductionNodeIdentity>,
    state: Mutex<State>,
    offline_ttls: OfflineTtls,
    /// Webhooks whose old token keeps working this long once the relay learns the new one.
    graces: Mutex<HashMap<String, u32>>,
    /// Held while routes are told to the relays, and while one gets a new address.
    routes: Mutex<()>,
    /// A relay welcomed this Hub: recover deferred transfers and register its routes.
    welcomed: Notify,
    /// A relay did not take a change of a route: ask it again after a while.
    unsettled: Notify,
    /// For every connection together: what one left behind still takes its place.
    storing: Arc<Semaphore>,
    queued: Arc<Semaphore>,
}

/// The live relay side of public webhooks. Every operation answers RelayUnavailable while no relay is connected.
#[derive(Clone)]
pub struct LivePenWebhookRelayControl(Arc<Inner>);

impl LivePenWebhookRelayControl {
    pub fn new(data_dir: &Path, gateway: Arc<GatewayStore>) -> Self {
        LivePenWebhookRelayControl(Arc::new(Inner {
            data_dir: data_dir.to_owned(),
            gateway,
            identity: Arc::new(ProductionNodeIdentity {
                data_dir: data_dir.to_owned(),
            }),
            state: Mutex::default(),
            offline_ttls: OfflineTtls::open(data_dir),
            graces: Mutex::default(),
            routes: Mutex::default(),
            welcomed: Notify::new(),
            unsettled: Notify::new(),
            storing: Arc::new(Semaphore::new(MAX_STORING)),
            queued: Arc::new(Semaphore::new(MAX_QUEUED)),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn graces(&self) -> MutexGuard<'_, HashMap<String, u32>> {
        self.0.graces.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Reconcile every transfer journal with what the relays know now.
    pub(super) fn recover(&self) {
        let me = &self.0;
        log_recovery(recovery::recover_with(
            &me.data_dir,
            &me.gateway,
            self,
            &*me.identity,
            &*me.identity,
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
        let _ = commands.send(HostCommand::hello(PROTOCOL_OFFLINE));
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
        let read = async {
            loop {
                let mut header = [0; 4];
                reader.read_exact(&mut header).await?;
                let len = attach_len(header).ok_or(std::io::ErrorKind::InvalidData)?;
                let mut body = vec![0; len];
                reader.read_exact(&mut body).await?;
                match serde_json::from_slice(&body)? {
                    HostEvent::Up { link, relay } => {
                        self.state().uplinks.entry(link).or_default().relay = relay;
                    }
                    HostEvent::Down { link } => self.link_down(link),
                    HostEvent::Message { link, id, message } => match message {
                        ToNode::Welcome {
                            account_id,
                            public_host,
                            max_body_bytes,
                            offline,
                        } => {
                            let welcome = Welcome {
                                account_id,
                                public_host,
                                max_body_bytes,
                                offline,
                            };
                            {
                                let mut state = self.state();
                                let uplink = state.uplinks.entry(link).or_default();
                                uplink.welcome = Some(welcome);
                                uplink.not_entitled = false;
                            }
                            self.publish_offers();
                            self.0.welcomed.notify_one();
                        }
                        ToNode::NotEntitled => {
                            self.not_entitled(link);
                        }
                        ToNode::Answer { answer } => {
                            let waiting = self.state().waiting.remove(&(link, id));
                            if let Some(waiting) = waiting {
                                let _ = waiting.send(answer);
                            }
                        }
                        ToNode::Deliver {
                            delivery,
                            relay_delivery_id,
                        } => {
                            let (ingress, store) =
                                (Arc::clone(ingress), Arc::clone(&self.0.gateway));
                            let (commands, storing) =
                                (commands.clone(), Arc::clone(&self.0.storing));
                            let Ok(place) = Arc::clone(&self.0.queued).try_acquire_owned() else {
                                let message = ToRelay::Ack {
                                    ack: EdgeAck::Rejected(503),
                                    reason: None,
                                };
                                let _ = commands.send(HostCommand { link, id, message });
                                continue;
                            };
                            tokio::spawn(async move {
                                let _place = place;
                                let _turn = storing.acquire_owned().await;
                                let (ack, reason) = tokio::task::spawn_blocking(move || {
                                    let delivery = contract(delivery);
                                    match relay_delivery_id {
                                        None => handle_relay_delivery(&ingress, &store, &delivery),
                                        Some(id) => handle_kept_delivery(
                                            &ingress,
                                            &store,
                                            &delivery,
                                            &id,
                                            now_ms(),
                                        ),
                                    }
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
        self.state().welcomed().count()
    }

    fn link_down(&self, link: u64) {
        {
            let mut state = self.state();
            state.uplinks.remove(&link);
            state.waiting.retain(|(of, _), _| *of != link);
        }
        self.publish_offers();
    }

    fn publish_offers(&self) {
        let hosts = self
            .state()
            .uplinks
            .values()
            .filter(|uplink| !uplink.not_entitled)
            .filter_map(|uplink| uplink.welcome.as_ref())
            .map(|w| (w.public_host.clone(), w.max_body_bytes))
            .collect();
        self.0.gateway.relay_offers().set(hosts);
    }

    /// The relay does not serve this account's webhooks. Said once per link, not with every refused request.
    fn not_entitled(&self, link: u64) {
        let relay = {
            let mut state = self.state();
            let uplink = state.uplinks.entry(link).or_default();
            if std::mem::replace(&mut uplink.not_entitled, true) {
                return;
            }
            uplink.relay.clone()
        };
        tracing::warn!(%relay, "this relay serves public webhooks, but not for this account's plan");
        self.publish_offers();
    }

    fn entitled(&self, link: u64) {
        let was_not = {
            let mut state = self.state();
            let uplink = state.uplinks.get_mut(&link);
            uplink.is_some_and(|u| std::mem::take(&mut u.not_entitled))
        };
        if was_not {
            self.publish_offers();
        }
    }

    /// The connected relays that serve webhooks, and what each offers this account.
    pub fn relays(&self) -> Vec<RelayStatus> {
        self.state().uplinks.values().map(Uplink::status).collect()
    }

    /// Why a webhook's public address works, waits or does not. None without an address. Asks the relay: blocking.
    pub fn route_status(&self, webhook_id: &str) -> Result<Option<RouteStatus>, TransferError> {
        let route = self.0.gateway.public_route(webhook_id);
        let Some(route) = route.map_err(|_| TransferError::Gateway)? else {
            return Ok(None);
        };
        let (link, speaks_offline, any_not_entitled) = {
            let state = self.state();
            let found = state.welcomed().find(|(_, w)| w.public_host == route.host);
            (
                found.map(|(link, _)| link),
                found.is_some_and(|(_, w)| w.offline.is_some()),
                match found {
                    Some((link, _)) => state.uplinks[&link].not_entitled,
                    None => state.uplinks.values().any(|u| u.not_entitled),
                },
            )
        };
        let state = match link {
            _ if any_not_entitled => RouteState::NotEntitled,
            None => RouteState::Disconnected,
            Some(link) => self.route_state(link, &route, speaks_offline)?,
        };
        Ok(Some(RouteStatus {
            webhook_id: route.webhook_id,
            public_host: route.host,
            state,
            offline_ttl_secs: self.0.offline_ttls.get(webhook_id),
        }))
    }

    fn route_state(
        &self,
        link: u64,
        route: &PublicWebhookRoute,
        speaks_offline: bool,
    ) -> Result<RouteState, TransferError> {
        let webhook_id = route.webhook_id.clone();
        let (hub, migrating) = match self.request(link, Request::Binding { webhook_id })? {
            Answer::Binding {
                hub_node_id,
                migrating,
                ..
            } => (hub_node_id, migrating),
            Answer::Refused {
                reason: Refusal::NotEntitled,
            } => return Ok(RouteState::NotEntitled),
            _ => return Ok(RouteState::Unregistered),
        };
        if migrating {
            return Ok(RouteState::Moving);
        }
        if hub != self.0.identity.node_id()? {
            return Ok(RouteState::Elsewhere);
        }
        if speaks_offline {
            let webhook_id = route.webhook_id.clone();
            if let Answer::Offline {
                items: items @ 1..,
                bytes,
                oldest_received_at_ms,
                ..
            } = self.request(link, Request::Offline { webhook_id })?
            {
                return Ok(RouteState::Buffered {
                    items,
                    bytes,
                    oldest_received_at_ms,
                });
            }
        }
        Ok(RouteState::Active)
    }

    /// Let relays keep this webhook's deliveries for that long while this Hub is offline, up to 72 hours. 0 for not at
    /// all.
    pub fn set_offline_ttl(&self, webhook_id: &str, ttl_secs: u32) -> Result<(), TransferError> {
        self.0.offline_ttls.set(webhook_id, ttl_secs)?;
        self.0.welcomed.notify_one();
        Ok(())
    }

    pub(super) fn identity(&self) -> Arc<ProductionNodeIdentity> {
        Arc::clone(&self.0.identity)
    }

    pub(super) fn offline_ttl(&self, webhook_id: &str) -> u32 {
        self.0.offline_ttls.get(webhook_id)
    }

    /// Stop a webhook's public address now. This Hub refuses its deliveries from here on. Once the relay confirmed, it
    /// has forgotten the address and what it kept for it. Otherwise it is asked until it does, also after a restart.
    /// Blocking.
    pub fn revoke_public_route(&self, webhook_id: &str) -> Result<Revoked, TransferError> {
        let was_open = self.0.gateway.close_public_route(webhook_id);
        let was_open = was_open.map_err(|_| TransferError::Gateway)?;
        let pass = self.register_routes();
        self.retry_later(&pass);
        let pending = self.0.gateway.public_route_removal_pending(webhook_id);
        Ok(Revoked {
            was_open,
            relay: told(pending.is_ok_and(|pending| !pending)),
        })
    }

    fn retry_later(&self, pass: &Pass) {
        if pass.retry {
            self.0.unsettled.notify_one();
        }
    }

    /// Give a webhook a new public address. The old one stops as with [Self::revoke_public_route], or keeps working for
    /// grace_secs. When no relay is connected the old address stays revoked and there is no new one yet. Blocking.
    pub fn rotate_public_route(
        &self,
        webhook_id: &str,
        grace_secs: u32,
    ) -> Result<Rotated, TransferError> {
        if grace_secs > MAX_ROTATION_GRACE_SECS {
            return Err(TransferError::InvalidState);
        }
        let gateway = &self.0.gateway;
        let route = {
            // The relays hear of the closed route and the new one together.
            let _routes = self.0.routes.lock().unwrap_or_else(|p| p.into_inner());
            let old = gateway.public_route(webhook_id);
            let old = old.map_err(|_| TransferError::Gateway)?;
            let old = old.ok_or(TransferError::TaskNotFound)?;
            gateway
                .close_public_route(webhook_id)
                .map_err(|_| TransferError::Gateway)?;
            if grace_secs > 0 {
                self.graces().insert(webhook_id.to_owned(), grace_secs);
            }
            gateway.open_public_route(webhook_id, old.portable, old.forward_bearer)
        };
        let pass = self.register_routes();
        self.retry_later(&pass);
        // The old address and the new one may be on two relays.
        let pending = gateway.public_route_removal_pending(webhook_id);
        let confirmed = pass.done.contains(webhook_id)
            && !pass.open.contains(webhook_id)
            && pending.is_ok_and(|pending| !pending);
        Ok(Rotated {
            route: route.map_err(|_| TransferError::RelayUnavailable)?,
            relay: told(confirmed),
        })
    }

    /// Tell the relays about this Hub's routes whenever one connects or a route changes.
    pub(super) async fn keep_in_step(&self) {
        let mut changed = self.0.gateway.relay_offers().routes_changed();
        let mut pause = MIN_RETRY;
        let mut retry_at = None;
        loop {
            let retry = async {
                match retry_at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let connected = tokio::select! {
                () = self.0.welcomed.notified() => true,
                _ = changed.changed() => false,
                () = retry => false,
                () = self.0.unsettled.notified() => {
                    retry_at.get_or_insert_with(|| tokio::time::Instant::now() + pause);
                    continue;
                }
            };
            let me = self.clone();
            let pass = tokio::task::spawn_blocking(move || {
                // Transfers first: they decide which routes are this Hub's.
                if connected {
                    me.recover();
                }
                me.register_routes()
            })
            .await;
            if pass.is_ok_and(|pass| !pass.retry) {
                (pause, retry_at) = (MIN_RETRY, None);
            } else {
                retry_at = Some(tokio::time::Instant::now() + pause);
                pause = (pause * 2).min(MAX_RETRY);
            }
        }
    }

    fn register_routes(&self) -> Pass {
        let mut pass = Pass::default();
        let _routes = self.0.routes.lock().unwrap_or_else(|p| p.into_inner());
        let links: Vec<(u64, Welcome)> = {
            let state = self.state();
            state
                .welcomed()
                .map(|(link, w)| (link, w.clone()))
                .collect()
        };
        for (link, welcome) in links {
            let tasks = match self.0.gateway.public_route_tasks(&welcome.public_host) {
                Ok(tasks) => tasks,
                Err(error) => {
                    tracing::warn!(%error, "public webhook routes could not be read");
                    return pass;
                }
            };
            let mut silent = false;
            for task in tasks {
                let (PublicRouteTask::Register(route) | PublicRouteTask::Revoke(route)) = &task;
                let webhook_id = route.webhook_id.clone();
                // A relay that did not answer once is not asked about every other route too.
                let told = if silent {
                    Told::Later
                } else {
                    let told = self.register_route(link, &welcome, task);
                    silent = told.is_err();
                    told.unwrap_or(Told::Later)
                };
                pass.retry |= matches!(told, Told::Later);
                match told {
                    Told::Done => pass.done.insert(webhook_id),
                    Told::Later | Told::Refused => pass.open.insert(webhook_id),
                };
            }
        }
        pass
    }

    fn register_route(
        &self,
        link: u64,
        welcome: &Welcome,
        task: PublicRouteTask,
    ) -> Result<Told, TransferError> {
        match &task {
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
                    // Only a relay that said so knows the field.
                    offline_ttl_secs: welcome
                        .offline
                        .map_or(0, |_| self.0.offline_ttls.get(&route.webhook_id)),
                };
                let grace_secs = self.graces().get(&route.webhook_id).copied();
                let request = match grace_secs.filter(|_| welcome.offline.is_some()) {
                    Some(grace_secs) => Request::Rotate {
                        registration: registration.clone(),
                        grace_secs,
                    },
                    None => Request::Register {
                        registration: registration.clone(),
                    },
                };
                let request = match self.request(link, request)? {
                    // The relay lost the old address, so there is nothing to rotate.
                    Answer::Refused {
                        reason: Refusal::WrongNode,
                    } if grace_secs.is_some() => Request::Register { registration },
                    answer => return Ok(self.registered(route, &answer)),
                };
                let answer = self.request(link, request)?;
                Ok(self.registered(route, &answer))
            }
            PublicRouteTask::Revoke(route) => {
                match self.request(link, revoke(route))? {
                    // A relay that holds no such route of this Hub has nothing left to drop.
                    Answer::Done
                    | Answer::Refused {
                        reason: Refusal::WrongNode | Refusal::StaleEpoch,
                    } => {
                        if let Err(error) = self.0.gateway.forget_removed_route(route) {
                            tracing::warn!(webhook_id = %route.webhook_id, %error, "a revoked webhook route was not forgotten");
                        }
                    }
                    answer => return Ok(self.registered(route, &answer)),
                }
                Ok(Told::Done)
            }
        }
    }

    /// Takes note of a relay's answer about a route.
    fn registered(&self, route: &PublicWebhookRoute, answer: &Answer) -> Told {
        match answer {
            Answer::Done => {
                self.graces().remove(&route.webhook_id);
                Told::Done
            }
            // Said once by [Self::request].
            Answer::Refused {
                reason: Refusal::NotEntitled,
            } => Told::Later,
            answer => {
                tracing::warn!(webhook_id = %route.webhook_id, ?answer, "a relay refused a webhook route");
                match answer {
                    Answer::Refused {
                        reason: Refusal::Storage | Refusal::Migrating,
                    } => Told::Later,
                    _ => Told::Refused,
                }
            }
        }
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
        let answer = answer.recv_timeout(REQUEST_TIMEOUT).map_err(|_| {
            self.state().waiting.remove(&(link, id));
            GONE
        })?;
        // A plan can end and come back while the link stays up.
        let refused = Answer::Refused {
            reason: Refusal::NotEntitled,
        };
        if answer == refused {
            self.not_entitled(link);
        } else {
            self.entitled(link);
        }
        Ok(answer)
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
            .welcomed()
            .filter(|(_, w)| host.as_ref().is_none_or(|host| *host == w.public_host))
            .map(|(link, _)| link)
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

fn told(confirmed: bool) -> RelayTold {
    if confirmed {
        RelayTold::Confirmed
    } else {
        RelayTold::Pending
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
pub(super) struct ProductionNodeIdentity {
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
