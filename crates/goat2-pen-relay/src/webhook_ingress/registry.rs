//! The relay's public webhook routes: which Hub node serves which token, fenced by a monotonic hub epoch.
//!
//! - Every change is made as a [Caller]: the node and account of an authenticated, entitled uplink. A route belongs to
//!   its account, so another account can neither see nor change it, and only the bound Hub registers, holds, releases or
//!   revokes it.
//! - A registration replaces the route's record only at a higher epoch, and never during a move. Sending the same record
//!   again is accepted, since Hubs register again after every reconnect.
//! - A move goes Active -> Migrating (the bound Hub's own signed lease-revoked proof, naming the target) -> Active at
//!   epoch + 1 on that target (its signed bind update). The bound Hub can release the hold instead; both happen under
//!   one lock, so exactly one of them wins.
//! - The table is saved before a change takes effect, so epochs and moves survive a restart. A token is kept only as its
//!   SHA-256: the file can not be used to call a webhook.
//! - A token that is replaced or revoked stops at once, and what was kept for it ([OfflineBuffer]) is deleted before the
//!   change is confirmed. Only a rotation with a grace lets the old token live on for that long.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use goat2_pen_proto::webhook::{
    BindUpdate, LeaseRevoked, MAX_ROTATION_GRACE_SECS, MAX_UPLINK_BODY_BYTES, Refusal,
    Registration, valid_id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::durable;
use super::offline::{OfflineBuffer, OfflineConfig, Waiting};

/// Routes one account may hold on a relay.
pub const MAX_ROUTES_PER_ACCOUNT: usize = 256;
/// Routes a relay holds in all.
pub const MAX_ROUTES: usize = 65_536;
const STATE_VERSION: u32 = 1;

/// Who asks for a change: what the relay verified about the uplink, never what a message claims.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub node_id: String,
    pub account_id: String,
    /// The Ed25519 key that answered the uplink's challenge. The node id is derived from it.
    pub sign_pub: [u8; 32],
}

/// Where a route stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "s", rename_all = "snake_case", deny_unknown_fields)]
pub enum RouteState {
    Active,
    /// Held for a move to this node; senders get a retryable 503.
    Migrating {
        to: String,
    },
}

/// One route as the relay keeps it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Route {
    pub account_id: String,
    pub webhook_id: String,
    pub hub_node_id: String,
    pub hub_epoch: u64,
    /// The Host a request must carry.
    pub host: String,
    pub token_sha256: String,
    pub max_body_bytes: u32,
    pub portable: bool,
    pub bearer_opt_in: bool,
    pub state: RouteState,
    /// How long the Hub lets the relay keep a delivery while it is offline. 0 keeps none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offline_ttl_secs: u32,
    /// The token before the last rotation, while its grace lasts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<PreviousToken>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // -- serde passes a reference
fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// A rotated token that still works for a while.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviousToken {
    pub token_sha256: String,
    pub until_ms: u64,
}

impl Route {
    fn tokens(&self) -> impl Iterator<Item = &String> {
        let previous = self.previous.as_ref().map(|p| &p.token_sha256);
        std::iter::once(&self.token_sha256).chain(previous)
    }
}

impl std::fmt::Debug for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Route")
            .field("account_id", &self.account_id)
            .field("webhook_id", &self.webhook_id)
            .field("hub_node_id", &self.hub_node_id)
            .field("hub_epoch", &self.hub_epoch)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// What a Hub of the route's account may learn about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingView {
    pub hub_epoch: u64,
    pub hub_node_id: String,
    pub migrating: bool,
}

type Key = (String, String);

#[derive(Clone, Default)]
struct Table {
    routes: HashMap<Key, Arc<Route>>,
    /// Every token that works or has deliveries waiting, a rotated one included.
    by_token: HashMap<String, Key>,
}

impl Table {
    fn put(&mut self, key: Key, route: Route) {
        self.remove(&key);
        for token in route.tokens() {
            self.by_token.insert(token.clone(), key.clone());
        }
        self.routes.insert(key, Arc::new(route));
    }

    fn remove(&mut self, key: &Key) {
        if let Some(old) = self.routes.remove(key) {
            for token in old.tokens() {
                self.by_token.remove(token);
            }
        }
    }
}

/// A new token for a route that has one.
struct Rotation {
    grace_secs: u32,
    now_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StateFile {
    version: u32,
    routes: Vec<Route>,
}

struct Inner {
    /// Readers take the whole table and never wait for a save.
    current: RwLock<Arc<Table>>,
    /// Held across one change and its save.
    writer: Mutex<()>,
    file: Option<PathBuf>,
    offline: Arc<OfflineBuffer>,
}

/// The route table. Cheap to clone; every clone sees the same routes.
#[derive(Clone)]
pub struct RouteTable(Arc<Inner>);

pub(super) fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn verify(caller: &Caller, message: &[u8], sig: &str) -> Result<(), Refusal> {
    let bad = Refusal::BadSignature;
    let key = VerifyingKey::from_bytes(&caller.sign_pub).map_err(|_| bad)?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(sig)
        .map_err(|_| bad)?;
    let sig = Signature::from_slice(&raw).map_err(|_| bad)?;
    key.verify_strict(message, &sig).map_err(|_| bad)
}

impl RouteTable {
    /// Routes in memory only (tests).
    pub fn in_memory() -> Self {
        Self::with(Table::default(), None, OfflineBuffer::none())
    }

    /// The routes saved in file, which need not exist yet, and the deliveries kept beside it. A file that can not be
    /// read stops the relay: starting without it would forget the epochs that fence old Hubs.
    pub fn open(file: &Path, offline: &OfflineConfig) -> io::Result<Self> {
        let table = Self::read(file)?;
        let kept = OfflineBuffer::open(file, offline, |token| table.by_token.contains_key(token))?;
        Ok(Self::with(table, Some(file.to_owned()), kept))
    }

    fn read(file: &Path) -> io::Result<Table> {
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Shows a folder that can not be written now, and not at the first registration.
                save(file, &Table::default())?;
                return Ok(Table::default());
            }
            Err(e) => return Err(e),
        };
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "not a webhook state file");
        let state: StateFile = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if state.version != STATE_VERSION {
            return Err(invalid());
        }
        let mut table = Table::default();
        for route in state.routes {
            let key = (route.account_id.clone(), route.webhook_id.clone());
            if table.routes.contains_key(&key)
                || route.tokens().any(|t| table.by_token.contains_key(t))
                || route
                    .previous
                    .as_ref()
                    .is_some_and(|p| p.token_sha256 == route.token_sha256)
            {
                return Err(invalid());
            }
            table.put(key, route);
        }
        Ok(table)
    }

    fn with(table: Table, file: Option<PathBuf>, offline: OfflineBuffer) -> Self {
        RouteTable(Arc::new(Inner {
            current: RwLock::new(Arc::new(table)),
            writer: Mutex::new(()),
            file,
            offline: Arc::new(offline),
        }))
    }

    pub(crate) fn offline(&self) -> &Arc<OfflineBuffer> {
        &self.0.offline
    }

    fn table(&self) -> Arc<Table> {
        Arc::clone(&self.0.current.read().unwrap_or_else(|p| p.into_inner()))
    }

    /// Make one change. It takes effect only once it is saved. Blocking: call it off the async workers.
    fn change(&self, f: impl FnOnce(&mut Table) -> Result<bool, Refusal>) -> Result<(), Refusal> {
        let _writer = self.0.writer.lock().unwrap_or_else(|p| p.into_inner());
        let before = self.table();
        let mut next = (*before).clone();
        if !f(&mut next)? {
            return Ok(());
        }
        if let Some(file) = &self.0.file {
            save(file, &next).map_err(|_| Refusal::Storage)?;
        }
        let next = Arc::new(next);
        *self.0.current.write().unwrap_or_else(|p| p.into_inner()) = Arc::clone(&next);
        // From here on nobody can use or refill a token that went away. A crash before its deletions is made up for at
        // the next start.
        for token in before.by_token.keys() {
            if !next.by_token.contains_key(token) {
                self.0.offline.purge(token);
            }
        }
        Ok(())
    }

    /// Add or renew the caller's route. public_host is the host of routes without a custom domain.
    pub fn register(
        &self,
        caller: &Caller,
        registration: &Registration,
        public_host: &str,
    ) -> Result<(), Refusal> {
        self.put(caller, registration, public_host, None)
    }

    /// Give the caller's route the registration's new token. The old one stops at once, or after the grace.
    pub fn rotate(
        &self,
        caller: &Caller,
        registration: &Registration,
        public_host: &str,
        grace_secs: u32,
        now_ms: u64,
    ) -> Result<(), Refusal> {
        if grace_secs > MAX_ROTATION_GRACE_SECS {
            return Err(Refusal::Invalid);
        }
        let rotation = Rotation { grace_secs, now_ms };
        self.put(caller, registration, public_host, Some(rotation))
    }

    fn put(
        &self,
        caller: &Caller,
        registration: &Registration,
        public_host: &str,
        rotation: Option<Rotation>,
    ) -> Result<(), Refusal> {
        registration.validate().map_err(|_| Refusal::Invalid)?;
        if registration.account_id != caller.account_id {
            return Err(Refusal::WrongAccount);
        }
        if registration.hub_node_id != caller.node_id {
            return Err(Refusal::WrongNode);
        }
        if registration.verified_custom_domain_host.is_none()
            && registration.normalized_host != public_host
        {
            return Err(Refusal::Invalid);
        }
        if registration.max_body_bytes > MAX_UPLINK_BODY_BYTES {
            return Err(Refusal::BodyCap);
        }
        let mut route = Route {
            account_id: caller.account_id.clone(),
            webhook_id: registration.webhook_id.clone(),
            hub_node_id: caller.node_id.clone(),
            hub_epoch: registration.hub_epoch,
            host: registration.normalized_host.clone(),
            token_sha256: token_hash(&registration.opaque_token),
            max_body_bytes: registration.max_body_bytes,
            portable: registration.portable,
            bearer_opt_in: registration.hosted_relay_bearer_opt_in,
            state: RouteState::Active,
            offline_ttl_secs: registration.offline_ttl_secs,
            previous: None,
        };
        let key = (route.account_id.clone(), route.webhook_id.clone());
        self.change(|table| {
            if table
                .by_token
                .get(&route.token_sha256)
                .is_some_and(|holder| *holder != key)
            {
                return Err(Refusal::TokenInUse);
            }
            match table.routes.get(&key) {
                Some(held) => {
                    if held.hub_node_id != route.hub_node_id {
                        return Err(Refusal::WrongNode);
                    }
                    if held.state != RouteState::Active {
                        return Err(Refusal::Migrating);
                    }
                    if route.token_sha256 == held.token_sha256 {
                        route.previous.clone_from(&held.previous);
                    }
                    let offline_ttl_secs = route.offline_ttl_secs;
                    let same = Route {
                        offline_ttl_secs: held.offline_ttl_secs,
                        ..route.clone()
                    } == **held;
                    if same {
                        // How long to keep deliveries is no part of what an epoch fences.
                        if offline_ttl_secs == held.offline_ttl_secs {
                            return Ok(false);
                        }
                    } else if route.hub_epoch <= held.hub_epoch {
                        return Err(Refusal::StaleEpoch);
                    } else if let Some(rotation) = &rotation {
                        if held.tokens().any(|t| *t == route.token_sha256) {
                            return Err(Refusal::TokenInUse);
                        }
                        let grace_ms = u64::from(rotation.grace_secs) * 1000;
                        route.previous = (grace_ms > 0).then(|| PreviousToken {
                            token_sha256: held.token_sha256.clone(),
                            until_ms: rotation.now_ms.saturating_add(grace_ms),
                        });
                    }
                }
                None if rotation.is_some() => return Err(Refusal::WrongNode),
                None => {
                    let held = table.routes.keys().filter(|(a, _)| *a == key.0).count();
                    if held >= MAX_ROUTES_PER_ACCOUNT || table.routes.len() >= MAX_ROUTES {
                        return Err(Refusal::TooManyRoutes);
                    }
                }
            }
            table.put(key, route);
            Ok(true)
        })
    }

    /// Change the state of a route the caller's node serves at epoch.
    fn change_own(
        &self,
        caller: &Caller,
        webhook_id: &str,
        epoch: u64,
        f: impl FnOnce(&Route) -> Result<Option<Route>, Refusal>,
    ) -> Result<(), Refusal> {
        let key = (caller.account_id.clone(), webhook_id.to_owned());
        self.change(|table| {
            let held = table.routes.get(&key).ok_or(Refusal::WrongNode)?;
            if held.hub_node_id != caller.node_id {
                return Err(Refusal::WrongNode);
            }
            if held.hub_epoch != epoch {
                return Err(Refusal::StaleEpoch);
            }
            match f(held)? {
                Some(next) if next == **held => return Ok(false),
                Some(next) => table.put(key, next),
                None => table.remove(&key),
            }
            Ok(true)
        })
    }

    /// Step 1 of a move: the bound Hub gives up its lease for target. Repeating it for the same target is accepted.
    pub fn hold(
        &self,
        caller: &Caller,
        webhook_id: &str,
        target_node_id: &str,
        proof: &LeaseRevoked,
    ) -> Result<(), Refusal> {
        if !valid_id(target_node_id) || target_node_id == caller.node_id {
            return Err(Refusal::Invalid);
        }
        if proof.node_id != caller.node_id {
            return Err(Refusal::WrongNode);
        }
        verify(caller, &proof.signing_bytes(), &proof.sig)?;
        self.change_own(caller, webhook_id, proof.hub_epoch, |held| {
            if !held.portable {
                return Err(Refusal::WrongNode);
            }
            match &held.state {
                RouteState::Migrating { to } if to != target_node_id => Err(Refusal::Migrating),
                _ => Ok(Some(Route {
                    state: RouteState::Migrating {
                        to: target_node_id.to_owned(),
                    },
                    ..held.clone()
                })),
            }
        })
    }

    /// Give a move up: the bound Hub takes its route back at the same epoch. Accepted when nothing is held.
    pub fn release(&self, caller: &Caller, webhook_id: &str, epoch: u64) -> Result<(), Refusal> {
        self.change_own(caller, webhook_id, epoch, |held| {
            Ok(Some(Route {
                state: RouteState::Active,
                ..held.clone()
            }))
        })
    }

    /// Drop the caller's route. A route in a move is not dropped: its target may be about to bind.
    pub fn revoke(&self, caller: &Caller, webhook_id: &str, epoch: u64) -> Result<(), Refusal> {
        self.change_own(caller, webhook_id, epoch, |held| match held.state {
            RouteState::Active => Ok(None),
            RouteState::Migrating { .. } => Err(Refusal::Migrating),
        })
    }

    /// Step 2 of a move: the target named in the hold binds at exactly epoch + 1.
    pub fn publish_bind_update(&self, caller: &Caller, update: &BindUpdate) -> Result<(), Refusal> {
        if update.hub_node_id != caller.node_id {
            return Err(Refusal::WrongNode);
        }
        verify(caller, &update.signing_bytes(), &update.sig)?;
        let key = (caller.account_id.clone(), update.webhook_id.clone());
        self.change(|table| {
            let held = table.routes.get(&key).ok_or(Refusal::WrongNode)?;
            // The answer to an earlier try was lost: the move is done.
            if held.hub_node_id == caller.node_id
                && held.hub_epoch == update.hub_epoch
                && held.state == RouteState::Active
            {
                return Ok(false);
            }
            let RouteState::Migrating { to } = &held.state else {
                return Err(Refusal::NotMigrating);
            };
            if *to != caller.node_id {
                return Err(Refusal::WrongNode);
            }
            if Some(update.hub_epoch) != held.hub_epoch.checked_add(1) {
                return Err(Refusal::StaleEpoch);
            }
            let next = Route {
                hub_node_id: caller.node_id.clone(),
                hub_epoch: update.hub_epoch,
                state: RouteState::Active,
                ..(**held).clone()
            };
            table.put(key, next);
            Ok(true)
        })
    }

    /// The binding of a route of the caller's account; None for any other id.
    pub fn binding(&self, caller: &Caller, webhook_id: &str) -> Option<BindingView> {
        let key = (caller.account_id.clone(), webhook_id.to_owned());
        let table = self.table();
        let route = table.routes.get(&key)?;
        Some(BindingView {
            hub_epoch: route.hub_epoch,
            hub_node_id: route.hub_node_id.clone(),
            migrating: route.state != RouteState::Active,
        })
    }

    /// The route a sender's token names now.
    pub fn lookup(&self, token: &str, now_ms: u64) -> Option<Arc<Route>> {
        self.lookup_hash(&token_hash(token), now_ms)
    }

    pub(super) fn lookup_hash(&self, hash: &str, now_ms: u64) -> Option<Arc<Route>> {
        self.lookup_kept(hash).filter(|route| {
            let previous = route.previous.as_ref().filter(|p| p.token_sha256 == hash);
            previous.is_none_or(|p| now_ms < p.until_ms)
        })
    }

    /// The route that deliveries kept for a token go to. A rotated token's still arrive after its grace.
    pub(super) fn lookup_kept(&self, hash: &str) -> Option<Arc<Route>> {
        let table = self.table();
        table.routes.get(table.by_token.get(hash)?).cloned()
    }

    /// Deletes deliveries that are too old, and forgets rotated tokens whose grace is over and that have nothing left
    /// to deliver. Blocking.
    pub(super) fn sweep(&self, now_ms: u64) {
        self.0.offline.sweep(now_ms);
        let over = |route: &Route| {
            let previous = route.previous.as_ref();
            previous.is_some_and(|p| {
                p.until_ms <= now_ms && !self.0.offline.has_waiting(&p.token_sha256)
            })
        };
        if !self.table().routes.values().any(|route| over(route)) {
            return;
        }
        let swept = self.change(|table| {
            let done: Vec<Key> = table
                .routes
                .iter()
                .filter(|(_, route)| over(route))
                .map(|(key, _)| key.clone())
                .collect();
            for key in done {
                if let Some(route) = table.routes.get(&key) {
                    let route = Route {
                        previous: None,
                        ..(**route).clone()
                    };
                    table.put(key, route);
                }
            }
            Ok(true)
        });
        if let Err(error) = swept {
            tracing::warn!(?error, "rotated webhook tokens could not be forgotten yet");
        }
    }

    /// What is kept for a route of the caller, and for how long.
    pub(crate) fn waiting(&self, caller: &Caller, webhook_id: &str) -> Option<(u32, Waiting)> {
        let key = (caller.account_id.clone(), webhook_id.to_owned());
        let table = self.table();
        let route = table.routes.get(&key)?;
        let mut all = Waiting::default();
        for token in route.tokens() {
            let one = self.0.offline.waiting(token);
            all.items += one.items;
            all.bytes += one.bytes;
            all.oldest_received_at_ms = [all.oldest_received_at_ms, one.oldest_received_at_ms]
                .into_iter()
                .flatten()
                .min();
        }
        Some((self.0.offline.ttl(route), all))
    }
}

/// Replace the state file as a whole, readable by this user alone.
fn save(file: &Path, table: &Table) -> io::Result<()> {
    let mut routes: Vec<Route> = table.routes.values().map(|r| (**r).clone()).collect();
    routes.sort_by(|a, b| (&a.account_id, &a.webhook_id).cmp(&(&b.account_id, &b.webhook_id)));
    let bytes = serde_json::to_vec(&StateFile {
        version: STATE_VERSION,
        routes,
    })?;
    durable::replace(file, &bytes)
}
