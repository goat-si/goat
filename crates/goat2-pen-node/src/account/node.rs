//! The account lane's node: the parts, the state they share, the late-bound handles of the lanes beside it, and the
//! [`Lane`] the integrator installs.
//!
//! Wiring (the P2-2b integrator, in `goat2-pen-cli`'s `up`): build the [`AccountLane`] first, pass
//! [`AccountLane::entitlement`] to P2-C's `LinkOptions::entitlement`, install the other lanes, hand their handles to
//! [`AccountLane::hooks`] (`set_membership`, `set_sessions`, `set_links`, `set_services`, `set_clients`), then
//! `daemon.install(&account)`. Install registers the account ops, the bound-invite handler, the account and code join
//! desks on the sessions lane (when set) and the account loops.
//!
//! Owner: lane P2-G (account).

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_pen_proto::identity::PenIdentity;

use super::ports::ClientHooks;
use super::{admission, codes, joiner, local};
use crate::links::{Entitlement, Links};
use crate::membership::Membership;
use crate::runtime::{Core, Install, Lane};
use crate::services::Services;
use crate::sessions::Sessions;

/// The lane's settings, one block per part (tests shorten the delays).
#[derive(Debug, Clone, Default)]
pub struct AccountOptions {
    pub local: local::Options,
    pub admission: admission::Options,
    pub joiner: joiner::Options,
    pub codes: codes::Options,
}

/// The handles of the lanes beside this one, set once each by the integrator (or a test) before install.
#[derive(Default)]
pub struct Hooks {
    membership: OnceLock<Arc<Membership>>,
    sessions: OnceLock<Arc<Sessions>>,
    links: OnceLock<Arc<Links>>,
    services: OnceLock<Arc<Services>>,
    clients: OnceLock<Arc<dyn ClientHooks>>,
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hooks")
            .field("membership", &self.membership.get().is_some())
            .field("sessions", &self.sessions.get().is_some())
            .field("links", &self.links.get().is_some())
            .field("services", &self.services.get().is_some())
            .field("clients", &self.clients.get().is_some())
            .finish()
    }
}

fn set_once<T>(slot: &OnceLock<T>, v: T, what: &str) -> Result<(), String> {
    slot.set(v)
        .map_err(|_| format!("account: the {what} handle is already set"))
}

impl Hooks {
    pub fn set_membership(&self, m: Arc<Membership>) -> Result<(), String> {
        set_once(&self.membership, m, "membership")
    }
    pub fn set_sessions(&self, s: Arc<Sessions>) -> Result<(), String> {
        set_once(&self.sessions, s, "sessions")
    }
    pub fn set_links(&self, l: Arc<Links>) -> Result<(), String> {
        set_once(&self.links, l, "links")
    }
    pub fn set_services(&self, s: Arc<Services>) -> Result<(), String> {
        set_once(&self.services, s, "services")
    }
    pub fn set_clients(&self, c: Arc<dyn ClientHooks>) -> Result<(), String> {
        set_once(&self.clients, c, "clients")
    }

    /// P2-B's membership (account records, pushes, `requireV11`, the admission lock and the joining-out guard).
    pub fn membership(&self) -> Option<&Arc<Membership>> {
        self.membership.get()
    }
    /// P2-D's sessions (desks and outgoing sessions).
    pub fn sessions(&self) -> Option<&Arc<Sessions>> {
        self.sessions.get()
    }
    /// P2-C's links (`renew_uplinks`, wakes).
    pub fn links(&self) -> Option<&Arc<Links>> {
        self.links.get()
    }
    /// P2-E's services (service invites and clients an account deletion clears).
    pub fn services(&self) -> Option<&Arc<Services>> {
        self.services.get()
    }
    /// P2-H's clients.
    pub fn clients(&self) -> Option<&Arc<dyn ClientHooks>> {
        self.clients.get()
    }
}

/// The state the parts share (Go's daemon fields of the same names).
#[derive(Debug, Default)]
pub struct Shared {
    /// `accountDeleting`: set while an account deletion runs; refuses concurrent deletes, joins, approvals and
    /// bound invites.
    pub deleting: AtomicBool,
    /// How many account deletions began on this node, raised with [`Shared::deleting`] under [`Shared::acct_save`]
    /// (`Account::begin_account_deletion`). A mesh replacement reads it when it starts and is refused under
    /// `acct_save` when it moved (`Account::replace_mesh_fenced`), so no replacement that began before a deletion
    /// commits after the deletion sampled the view, even once that deletion ended. Go has no such count: its
    /// `replaceMesh` reads no deletion state (`ops.go:279-352`, `codejoin.go:689-706`).
    pub deletions: AtomicU64,
    /// `acctGen` / `acctGenAtomic`: counts sign-ins, sign-outs and binding changes; bumped under [`Shared::acct_save`].
    pub acct_gen: AtomicU64,
    /// `acctSave`: serializes account_state.json / entitlement.token from snapshot to file.
    pub acct_save: Mutex<()>,
    /// `logoutMu`: one sign-out at a time; taken before `acct_save`.
    pub logout: tokio::sync::Mutex<()>,
    /// `accountAdmissions`: account sessions and approvals under way (an outgoing join waits them out).
    pub admissions: AtomicI32,
}

/// One node's account lane (shared as `Arc<Account>`).
pub struct Account {
    pub(crate) core: Arc<Core>,
    pub(crate) id: PenIdentity,
    pub(crate) opts: AccountOptions,
    pub(crate) hooks: Arc<Hooks>,
    pub(crate) shared: Shared,
    pub(crate) local: local::Part,
    pub(crate) admission: admission::Part,
    pub(crate) joiner: joiner::Part,
    pub(crate) codes: codes::Part,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("node_id", &self.id.node_id())
            .field("opts", &self.opts)
            .field("hooks", &self.hooks)
            .field("local", &self.local)
            .field("admission", &self.admission)
            .field("joiner", &self.joiner)
            .field("codes", &self.codes)
            .finish_non_exhaustive()
    }
}

impl Account {
    /// The core.
    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }

    /// The handles of the lanes beside this one.
    pub fn hooks(&self) -> &Hooks {
        &self.hooks
    }

    /// The state the parts share.
    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// `d.pending.all(d.now())` as the dashboard lists it (`dashboard.go:607-609`): the queued account requests,
    /// pruned, in the book's order.
    pub fn dashboard_pending(&self) -> Vec<crate::dashboard::DashPending> {
        self.admission
            .pending
            .all(self.core.now_ms())
            .into_iter()
            .map(|p| crate::dashboard::DashPending {
                id: p.id.clone(),
                name: p.name.clone(),
                node_id: p.node_id.clone(),
                email: p.email.clone(),
                at: p.at,
            })
            .collect()
    }

    /// `isAccountDeleting`.
    pub fn is_account_deleting(&self) -> bool {
        self.shared
            .deleting
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// [`Shared::deletions`] now: read it when a mesh replacement starts, before its deletion check, and hand it to
    /// the replacement's fence.
    pub fn deletion_epoch(&self) -> u64 {
        self.shared
            .deletions
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The account half of Go's `beginOutgoingJoin` (outgoing.go:25-32), owed by every outgoing join: the code join,
    /// the account join (account_join.go:806) and P2-B's invite join (ops.go:208, through [`Account::admission_drain`];
    /// see the lane devlog's hand-off). Call it right after P2-B's `Membership::begin_outgoing_join` set the
    /// joining-out flag and took the admission lock once, while the guard it returned is held.
    ///
    /// It waits until no account admission is under way: the served `account` sessions (`serve_account`), `approve`
    /// and the QR approval each count themselves in `Shared::admissions` (Go's `accountAdmissions`) and then read the
    /// joining-out flag again, so one that counted itself before the flag is waited for and one that counts itself
    /// after it refuses. Polls every 20 ms (`ADMISSIONS_POLL`). Returns `Err(DrainCanceled)` (Go's `ctx.Err()`,
    /// reported as `context canceled`) when `cancel` ends or the daemon stops first; the caller then drops its
    /// joining-out guard (Go's `end()`) and fails the join. Holds no lock while it waits.
    pub(crate) async fn drain_account_admissions(
        &self,
        cancel: Option<&goat2_pen_net::clock::Cancel>,
    ) -> Result<(), DrainCanceled> {
        let mut stop = self.core.stop_signal();
        let cancelled = async {
            match cancel {
                Some(c) => c.cancelled().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(cancelled);
        while self
            .shared
            .admissions
            .load(std::sync::atomic::Ordering::SeqCst)
            != 0
        {
            tokio::select! {
                () = tokio::time::sleep(ADMISSIONS_POLL) => {}
                () = &mut cancelled => return Err(DrainCanceled),
                _ = stop.stopped() => return Err(DrainCanceled),
            }
        }
        Ok(())
    }

    /// [`Account::drain_account_admissions`] as a handle another lane can keep without the account lane's types (P2-B's
    /// invite join). It holds the account weakly: once the account is gone, nothing can be under way and it returns
    /// `Ok` at once.
    pub fn admission_drain(self: &Arc<Self>) -> AdmissionDrain {
        let weak = Arc::downgrade(self);
        Arc::new(move |cancel| {
            let weak = weak.clone();
            Box::pin(async move {
                match weak.upgrade() {
                    Some(a) => a.drain_account_admissions(cancel.as_ref()).await,
                    None => Ok(()),
                }
            })
        })
    }
}

/// [`Account::admission_drain`]'s handle: called with the join's cancellation (none: until the daemon stops).
pub type AdmissionDrain = Arc<
    dyn Fn(
            Option<goat2_pen_net::clock::Cancel>,
        ) -> futures_util::future::BoxFuture<'static, Result<(), DrainCanceled>>
        + Send
        + Sync,
>;

/// `beginOutgoingJoin`'s poll of account admissions under way (`outgoing.go:25-32`).
pub(crate) const ADMISSIONS_POLL: std::time::Duration = std::time::Duration::from_millis(20);

/// The drain of [`Account::drain_account_admissions`] ended by its context (Go's `ctx.Err()`, `context canceled`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrainCanceled;

/// The account lane (see the module docs).
pub struct AccountLane {
    opts: AccountOptions,
    hooks: Arc<Hooks>,
    entitlement: Arc<local::EntitlementCell>,
    node: OnceLock<Arc<Account>>,
}

impl std::fmt::Debug for AccountLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountLane")
            .field("hooks", &self.hooks)
            .field("installed", &self.node.get().is_some())
            .finish_non_exhaustive()
    }
}

impl AccountLane {
    pub fn new(opts: AccountOptions) -> Self {
        AccountLane {
            opts,
            hooks: Arc::new(Hooks::default()),
            entitlement: Arc::new(local::EntitlementCell::default()),
            node: OnceLock::new(),
        }
    }

    /// The entitlement the uplinks present (P2-C's `LinkOptions::entitlement`); usable before install.
    pub fn entitlement(&self) -> Arc<dyn Entitlement> {
        Arc::clone(&self.entitlement) as Arc<dyn Entitlement>
    }

    /// Where the integrator hands over the other lanes' handles.
    pub fn hooks(&self) -> &Hooks {
        &self.hooks
    }

    /// The installed node (none before [`Lane::install`]).
    pub fn node(&self) -> Option<Arc<Account>> {
        self.node.get().cloned()
    }
}

impl Lane for AccountLane {
    fn name(&self) -> &'static str {
        "account"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let core = Arc::clone(at.core());
        let id = core
            .home()
            .load_identity()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "account: no identity in this home".to_owned())?;
        if id.node_id() != core.keys().node_id {
            return Err("account: the identity is not the core's".into());
        }
        let acct = Arc::new(Account {
            local: local::Part::new(&core, &self.opts.local, Arc::clone(&self.entitlement))?,
            admission: admission::Part::new(&core, &self.opts.admission)?,
            joiner: joiner::Part::new(&core, &self.opts.joiner, &id)?,
            codes: codes::Part::new(&core, &self.opts.codes, &id)?,
            core,
            id,
            opts: self.opts.clone(),
            hooks: Arc::clone(&self.hooks),
            shared: Shared::default(),
        });
        if self.node.set(Arc::clone(&acct)).is_err() {
            return Err("account: the lane is already installed".into());
        }
        local::install(&acct, at)?;
        admission::install(&acct, at)?;
        joiner::install(&acct, at)?;
        codes::install(&acct, at)?;
        super::runtime_port::install(&acct, at)?;
        Ok(())
    }
}
