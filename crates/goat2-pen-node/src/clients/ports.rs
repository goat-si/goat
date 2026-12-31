//! The seams lane P2-H reads other lanes' state through, so this lane works in its own files: the goat2 registration
//! of lane P2-E ([`Registrations`]), the account state of lane P2-G ([`AccountPort`]), the paths to a member for the
//! room key exchange ([`PeerPaths`], lanes P2-C and P2-F), the member sessions of lane P2-D a node revocation closes
//! ([`MemberSessions`]) and the answer to a phone's direct-address ask ([`DirectAddrs`], lane P2-F). Each has a
//! default that answers as Go answers with that state empty; the P2-2b integration implements them over the lanes' own
//! state (`Services::client_registrations`, `account::AccountClients`, [`MemberSessions`] for P2-D's `Sessions`,
//! [`super::addrs::DirectAnswer`], and `wiring`'s peer paths).
//!
//! Atomicity. Go checks a registration, reserves a phone slot and tracks the handshake under one lock
//! (`serviceBook.mu`). Here the registration lives behind [`Registrations`] and the slots and handshakes in this lane,
//! so every step records here first and then checks the registration again: a registration that ends or a list that
//! drops a key after the record finds it through [`super::Clients::registration_ended`] and
//! [`super::Clients::clients_changed`], which the integrator calls after P2-E made the change visible, and one that
//! changed before the check is seen by the check.
//!
//! Owner: lane P2-H (phones and browsers).

use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_pen_proto::control::holder::HolderClient;
use goat2_pen_proto::login::{LoginBinding, LoginKey};
use goat2_pen_proto::mesh::view::{Member, View};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

use crate::runtime::Core;
use crate::services::DeliveryError;
use crate::sessions::Paths;

/// A live registration of the `goat2` service, as admission sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goat2Reg {
    /// The registration's id (stable for its lifetime, never reused).
    pub id: String,
    /// The last client list applied (0: none yet) and the one the program vouched for.
    pub generation: i64,
    pub vouched: i64,
    /// The client the registration lists under the asked Noise key, read in the same step as the generations (Go
    /// reads the list and the vouch under one lock, `clients.go:168-180`).
    pub listed: Option<HolderClient>,
}

/// Who holds a service name now (`byName[name]`, not ended).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    /// No live registration holds it.
    None,
    /// Another service's registration.
    Other,
    /// The goat2 registration.
    Goat2(Goat2Reg),
    /// The browser registration (`BROWSER_SERVICE`), by id, and whether it lists the asked Noise key. It has no
    /// invites, vouch or account credentials, so nothing else of it is admission's to read.
    Browser { id: String, listed: bool },
}

/// Builds the identity line J once the program proved its key and the delivery was committed (Go `commitClient`,
/// run under the session's gate); an error ends the delivery with its cause.
pub type CommitFn = Box<dyn FnOnce() -> Result<String, DeliveryError> + Send>;

/// A client stream delivered to the program: the local connection after line 3, and what keeps it committed to its
/// registration (dropping it uncommits).
pub struct Delivered {
    pub conn: TcpStream,
    pub commit: Box<dyn Send>,
}

impl std::fmt::Debug for Delivered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Delivered").finish_non_exhaustive()
    }
}

/// Lane P2-E's registrations, as client admission needs them (`serviceBook`, `clientops.go`, `services.go`).
pub trait Registrations: Send + Sync {
    /// Who holds `name`, with the goat2 registration's listing of `noise_pub` read atomically with its generations.
    fn holder(&self, name: &str, noise_pub: &str) -> Holder;
    /// Whether registration `reg` is still the live one of its name.
    fn current(&self, reg: &str) -> bool;
    /// The service registration `reg` holds, for the identity line of its clients (None when not current).
    fn service(&self, reg: &str) -> Option<String>;
    /// The client registration `reg` lists under Noise key `noise_pub` (None when not listed or not current).
    fn listed(&self, reg: &str, noise_pub: &str) -> Option<HolderClient>;
    /// `listedAnywhere`: some registration lists `noise_pub`.
    fn listed_anywhere(&self, noise_pub: &str) -> bool;
    /// `lookupClientByID` on the live goat2 registration.
    fn client_by_id(&self, id: &str) -> Option<HolderClient>;
    /// `admitPairing`'s first check: `invite` is `reg`'s live invite, not burned, not expired at `now_ms` and with
    /// budget left (checked before a phone slot is taken, so a dead invite is 4401 even when every slot is held).
    fn pairing_open(&self, reg: &str, invite: &str, now: &dyn Fn() -> i64) -> bool;
    /// `admitPairing`'s spend, atomic on the registration: when `invite` is `reg`'s live invite, not burned, not
    /// expired at `now()` (read under the registration's lock) and with budget left, spend one answer (telling the
    /// program `invite-exhausted` at zero) and return its PSK and the invite instance's handle (never reused, also
    /// when a later invite takes the same id).
    fn spend_pairing(
        &self,
        reg: &str,
        invite: &str,
        now: &dyn Fn() -> i64,
    ) -> Option<(Zeroizing<[u8; 32]>, u64)>;
    /// `registerClient`'s burn, atomic on the registration: when the invite instance `instance` is still `reg`'s
    /// live invite, not burned and not expired at `now()` (read under the lock), burn it (telling the program
    /// `invite-burned`). Go compares the instance, not its id (`clients.go:323`).
    fn burn_pairing(&self, reg: &str, instance: u64, now: &dyn Fn() -> i64) -> bool;
    /// `deliverTo` for a client: PENSVC/1 to the program of `reg`, commit to `reg`, then `commit` for line 3.
    fn deliver(
        &self,
        core: Arc<Core>,
        reg: String,
        remote: [u8; 32],
        commit: CommitFn,
    ) -> BoxFuture<'static, Result<Delivered, DeliveryError>>;
    /// Takes one delivery slot (`svc.acquire`); None when every slot is held. Dropping the guard frees it.
    fn acquire(&self) -> Option<Box<dyn Send>>;
}

/// No registration at all: every client gets Go's answer for a node whose GOAT runs no Pen service.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoRegistrations;

impl Registrations for NoRegistrations {
    fn holder(&self, _name: &str, _noise_pub: &str) -> Holder {
        Holder::None
    }
    fn current(&self, _reg: &str) -> bool {
        false
    }
    fn service(&self, _reg: &str) -> Option<String> {
        None
    }
    fn listed(&self, _reg: &str, _noise_pub: &str) -> Option<HolderClient> {
        None
    }
    fn listed_anywhere(&self, _noise_pub: &str) -> bool {
        false
    }
    fn client_by_id(&self, _id: &str) -> Option<HolderClient> {
        None
    }
    fn pairing_open(&self, _: &str, _: &str, _: &dyn Fn() -> i64) -> bool {
        false
    }
    fn spend_pairing(
        &self,
        _: &str,
        _: &str,
        _: &dyn Fn() -> i64,
    ) -> Option<(Zeroizing<[u8; 32]>, u64)> {
        None
    }
    fn burn_pairing(&self, _: &str, _: u64, _: &dyn Fn() -> i64) -> bool {
        false
    }
    fn deliver(
        &self,
        _core: Arc<Core>,
        _reg: String,
        _remote: [u8; 32],
        _commit: CommitFn,
    ) -> BoxFuture<'static, Result<Delivered, DeliveryError>> {
        Box::pin(async {
            Err(DeliveryError {
                cause: crate::services::deliver::cause::REPLACED,
                error: "no registration".into(),
            })
        })
    }
    fn acquire(&self) -> Option<Box<dyn Send>> {
        None
    }
}

/// The account binding a decision runs under (Go `binding(v)` with `boundAccountIDFromView`).
#[derive(Debug, Clone)]
pub struct Bound {
    pub mesh_id: String,
    /// `accountId`, else `sub` (`boundAccountIDFromView`).
    pub account_id: String,
    /// `v.Account.AccountID` as bound, possibly empty (the room key falls back to the signed-in account).
    pub bound_account_id: String,
    pub binding: LoginBinding,
}

/// The binding `view` carries, as Go reads it.
pub fn bound_of(view: &View) -> Option<Bound> {
    let a = view.account.as_ref()?;
    let account_id = if a.account_id.is_empty() {
        a.sub.clone()
    } else {
        a.account_id.clone()
    };
    Some(Bound {
        mesh_id: view.mesh_id.clone(),
        account_id,
        bound_account_id: a.account_id.clone(),
        binding: LoginBinding {
            login_url: a.login_url.clone(),
            key: LoginKey {
                kid: a.login_key.kid.clone(),
                pub_b64: a.login_key.pub_key.clone(),
            },
            sub: a.sub.clone(),
            account_id: Some(a.account_id.clone()),
            provider: Some(a.provider.clone()),
        },
    })
}

/// This node's sign-in, as the room key reads it (`d.localAcct`, `d.acctGen`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignIn {
    pub signed_in: bool,
    /// The sign-in generation (`acctGen`): it changes on every sign-out, sign-in and mesh replacement.
    pub generation: u64,
    /// The signed-in account's id (`localAcct.AccountID`), the room key's fallback when the binding has none.
    pub account_id: String,
}

/// The phone a denial refuses, and what the list of denials shows of it (Go's `phoneAdmitEntry.denySubject`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DeniedPhone<'a> {
    pub sign_pub: &'a str,
    pub fingerprint: &'a str,
    pub name: &'a str,
    pub noise_pub: &'a str,
}

/// A held account lock (Go `acctSave`): logout, deletion and mesh replacement wait for it.
pub trait AccountLock {}
impl<T> AccountLock for T {}

/// Lane P2-G's account state, as this lane needs it (`account.go`, `pending.go`).
pub trait AccountPort: Send + Sync {
    /// The binding of `view` (Go reads `v.Account`).
    fn bound(&self, view: &View) -> Option<Bound> {
        bound_of(view)
    }
    /// An account deletion is in progress (`isAccountDeleting`).
    fn deleting(&self) -> bool {
        false
    }
    /// This node's sign-in.
    fn sign_in(&self) -> SignIn {
        SignIn::default()
    }
    /// A denial holds `sign_pub` (`pending.isDenied`).
    fn denied(&self, _sign_pub: &str, _now_ms: i64) -> bool {
        false
    }
    /// Denies a phone (`pending.denyKey`).
    fn deny(&self, _who: &DeniedPhone<'_>, _now_ms: i64) -> Result<(), String> {
        Err("the account lane is not installed".into())
    }
    /// Takes the account lock (`acctSave`).
    fn lock(&self) -> Box<dyn AccountLock + '_>;
    /// `notifyPushRevokeForDevicesAsync` (`account.go:2505-2523`): the program's list dropped these client ids; the
    /// account prunes them from its push devices and tells the push gateway. Nothing without an account lane.
    fn notify_push_revoke(&self, _device_ids: &[String]) {}
}

/// No account lane: Go's answers for a node that never signed in, with a lock of its own.
#[derive(Debug, Default)]
pub struct NoAccount(std::sync::Mutex<()>);

impl AccountPort for NoAccount {
    fn lock(&self) -> Box<dyn AccountLock + '_> {
        Box::new(self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Where the room key exchange reaches member `m` (Go `directURLsForMember` and `relayPlan`).
pub trait PeerPaths: Send + Sync {
    fn paths(&self, core: &Core, m: &Member) -> Paths;
}

/// The relays in config.json, no direct candidate.
#[derive(Debug, Default, Clone, Copy)]
pub struct ConfiguredPaths;

impl PeerPaths for ConfiguredPaths {
    fn paths(&self, core: &Core, _m: &Member) -> Paths {
        Paths::configured(core)
    }
}

/// Lane P2-D's member sessions, as a node revocation closes them (`kickLiveSessionsByNodeID`).
pub trait MemberSessions: Send + Sync {
    /// Closes every live member session (mesh, service, tcp, room key; never a client, never a deferred one) of
    /// `node_id` with 4401, and returns how many it closed.
    fn kick(&self, node_id: &str) -> usize;
}

/// No member session registry: a node revocation closes none, and admission refuses the node from then on.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoMemberSessions;

impl MemberSessions for NoMemberSessions {
    fn kick(&self, _node_id: &str) -> usize {
        0
    }
}

/// Lane P2-D's live member sessions (`kickLiveSessionsByNodeID`, `revocation.go:602-629`).
impl MemberSessions for crate::sessions::Sessions {
    fn kick(&self, node_id: &str) -> usize {
        self.kick_members(node_id)
    }
}

/// What a phone's direct-address ask is answered with (`serveAddrs`): one record, `directaddrs.EncodeWithRelays` of
/// this node's direct candidates and the relays a phone may dial. Without it the ask is not served (P2-D answers 4401,
/// as a node older than 1.5).
pub trait DirectAddrs: Send + Sync {
    fn answer<'a>(&'a self, core: &'a Core) -> BoxFuture<'a, Result<Vec<u8>, String>>;
}
