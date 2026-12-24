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

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use goat2_pen_proto::webhook::{
    BindUpdate, LeaseRevoked, MAX_UPLINK_BODY_BYTES, Refusal, Registration, valid_id,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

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
    by_token: HashMap<String, Key>,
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
}

/// The route table. Cheap to clone; every clone sees the same routes.
#[derive(Clone)]
pub struct RouteTable(Arc<Inner>);

fn token_hash(token: &str) -> String {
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
        Self::with(Table::default(), None)
    }

    /// The routes saved in file, which need not exist yet. A file that can not be read stops the relay: starting
    /// without it would forget the epochs that fence old Hubs.
    pub fn open(file: &Path) -> io::Result<Self> {
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let table = Self::with(Table::default(), Some(file.to_owned()));
                // Shows a folder that can not be written now, and not at the first registration.
                save(file, &Table::default())?;
                return Ok(table);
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
            if table
                .by_token
                .insert(route.token_sha256.clone(), key.clone())
                .is_some()
                || table.routes.insert(key, Arc::new(route)).is_some()
            {
                return Err(invalid());
            }
        }
        Ok(Self::with(table, Some(file.to_owned())))
    }

    fn with(table: Table, file: Option<PathBuf>) -> Self {
        RouteTable(Arc::new(Inner {
            current: RwLock::new(Arc::new(table)),
            writer: Mutex::new(()),
            file,
        }))
    }

    fn table(&self) -> Arc<Table> {
        Arc::clone(&self.0.current.read().unwrap_or_else(|p| p.into_inner()))
    }

    /// Make one change. It takes effect only once it is saved. Blocking: call it off the async workers.
    fn change(&self, f: impl FnOnce(&mut Table) -> Result<bool, Refusal>) -> Result<(), Refusal> {
        let _writer = self.0.writer.lock().unwrap_or_else(|p| p.into_inner());
        let mut next = (*self.table()).clone();
        if !f(&mut next)? {
            return Ok(());
        }
        if let Some(file) = &self.0.file {
            save(file, &next).map_err(|_| Refusal::Storage)?;
        }
        *self.0.current.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(next);
        Ok(())
    }

    /// Add or renew the caller's route. public_host is the host of routes without a custom domain.
    pub fn register(
        &self,
        caller: &Caller,
        registration: &Registration,
        public_host: &str,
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
        let route = Route {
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
                    if **held == route {
                        return Ok(false);
                    }
                    if route.hub_epoch <= held.hub_epoch {
                        return Err(Refusal::StaleEpoch);
                    }
                    let old = held.token_sha256.clone();
                    table.by_token.remove(&old);
                }
                None => {
                    let held = table.routes.keys().filter(|(a, _)| *a == key.0).count();
                    if held >= MAX_ROUTES_PER_ACCOUNT || table.routes.len() >= MAX_ROUTES {
                        return Err(Refusal::TooManyRoutes);
                    }
                }
            }
            table
                .by_token
                .insert(route.token_sha256.clone(), key.clone());
            table.routes.insert(key, Arc::new(route));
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
                Some(next) => {
                    table.routes.insert(key, Arc::new(next));
                }
                None => {
                    let token = held.token_sha256.clone();
                    table.by_token.remove(&token);
                    table.routes.remove(&key);
                }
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
            table.routes.insert(key, Arc::new(next));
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

    /// The route a sender's token names.
    pub fn lookup(&self, token: &str) -> Option<Arc<Route>> {
        let table = self.table();
        table
            .routes
            .get(table.by_token.get(&token_hash(token))?)
            .cloned()
    }
}

/// Replace the state file as a whole, readable by this user alone.
fn save(file: &Path, table: &Table) -> io::Result<()> {
    use std::io::Write as _;
    let mut routes: Vec<Route> = table.routes.values().map(|r| (**r).clone()).collect();
    routes.sort_by(|a, b| (&a.account_id, &a.webhook_id).cmp(&(&b.account_id, &b.webhook_id)));
    let bytes = serde_json::to_vec(&StateFile {
        version: STATE_VERSION,
        routes,
    })?;
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(".new");
    let next = file.with_file_name(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut out = options.open(&next)?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    drop(out);
    std::fs::rename(&next, file)
}
