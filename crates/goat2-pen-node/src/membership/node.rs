//! The membership state of one node: its signing identity, the invite book, the versions members announced, the
//! joining-out flag and the admission lock, the waiters of `invite --wait`, and the account lane's two handles (the
//! drain of account admissions an outgoing join waits for, and the account steps of membership operations). Every
//! change of the mesh goes through the core's single writer ([`Core::commit_mesh`] for a merge or an append,
//! [`Core::replace_mesh`] for a join or an adopt), so the D7a transition check runs on every commit (unless the daemon
//! honours account state) and a refused one fails the node closed.
//!
//! Lock order: the admission lock (an async mutex, held across a join's session as Go holds `admitMu`), then the
//! core's mesh writer, then the invite book, then the state folder's lock. The book never calls into the core.
//!
//! Owner: lane P2-B (membership). Ports the membership fields of `pen/internal/daemon/daemon.go` (`helloFrom`,
//! `announce` at `:1364-1396`), `versions.go`, `account.go:300-315` (`requireV11`), `ops.go:376-392` (`saveConfig`),
//! `shared.go:196-212` (`downloadRelay`) and `presence.go`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record::{Record, RecordFields};
use goat2_pen_proto::mesh::sync::{VERSION, VERSION_SHARED};
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_store::config::Config;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::book::InviteBook;
use super::commands::download_relay_of;
use super::{ACCOUNT_DELETING, AccountHooks, MemberDialer, MembershipOptions, RelayHooks};
use crate::account::AdmissionDrain;
use crate::runtime::Core;

/// The error of an outgoing join whose wait for account admissions was cancelled (Go's `ctx.Err()`).
pub const ERR_CONTEXT_CANCELED: &str = "context canceled";

/// What a join told the `invite --wait` of its invite (Go's `joinOutcome`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinOutcome {
    /// The admitted member, when this node's view admitted one.
    pub member: Option<Member>,
    /// The joiner received the set.
    pub delivered: bool,
}

#[derive(Default)]
struct Presence {
    running: bool,
    at: Option<Instant>,
}

/// One node's membership (shared as `Arc<Membership>`; the lanes that serve sessions call it, see the module docs of
/// [`super`]).
pub struct Membership {
    pub(crate) core: Arc<Core>,
    pub(crate) id: PenIdentity,
    book: Mutex<Arc<InviteBook>>,
    versions: Mutex<BTreeMap<String, String>>,
    versions_save: Mutex<()>,
    /// One config save at a time from its snapshot to its write (Go's `cfgSave`).
    cfg_save: Mutex<()>,
    joining_out: AtomicBool,
    /// Go's `admitMu`: serializes a served join with a token join's or an adopt's replacement.
    pub(crate) admit: tokio::sync::Mutex<()>,
    pub(crate) leaving: AtomicBool,
    waiters: Mutex<HashMap<String, oneshot::Sender<JoinOutcome>>>,
    presence: Mutex<Presence>,
    pub(crate) opts: MembershipOptions,
    /// The account lane's wait for account admissions under way (Go's `accountAdmissions` loop in
    /// `beginOutgoingJoin`); none without the account lane.
    admission_drain: OnceLock<AdmissionDrain>,
    /// The account lane's steps inside membership operations; none without the account lane.
    account: OnceLock<Arc<dyn AccountHooks>>,
}

impl std::fmt::Debug for Membership {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Membership")
            .field("node_id", &self.core.keys().node_id)
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends the joining-out state when dropped (Go's `end` of `beginOutgoingJoin`).
pub(crate) struct OutgoingJoin<'a>(&'a AtomicBool);

impl Drop for OutgoingJoin<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Membership {
    /// Loads what the lane keeps beside the core: the signing identity (it must be the core's), the invite book and
    /// versions.json.
    pub(crate) fn new(core: Arc<Core>, opts: MembershipOptions) -> Result<Arc<Membership>, String> {
        let home = core.home().clone();
        let id = home
            .load_identity()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| crate::runtime::ERR_NO_IDENTITY.to_owned())?;
        if id.sign_pub_b64() != core.keys().sign_pub {
            return Err("identity.json changed since the daemon loaded it".into());
        }
        let book = InviteBook::load(&home)?;
        let versions = home
            .load_versions()
            .map_err(|e| e.to_string())?
            .into_iter()
            .collect();
        Ok(Arc::new(Membership {
            core,
            id,
            book: Mutex::new(Arc::new(book)),
            versions: Mutex::new(versions),
            versions_save: Mutex::new(()),
            cfg_save: Mutex::new(()),
            joining_out: AtomicBool::new(false),
            admit: tokio::sync::Mutex::new(()),
            leaving: AtomicBool::new(false),
            waiters: Mutex::new(HashMap::new()),
            presence: Mutex::new(Presence::default()),
            opts,
            admission_drain: OnceLock::new(),
            account: OnceLock::new(),
        }))
    }

    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }

    /// Sets the account lane's drain of account admissions (`Account::admission_drain`), which every outgoing join
    /// waits for in [`Membership::begin_outgoing_join`] (P2-G hand-off 9). Set once.
    pub fn set_admission_drain(&self, d: AdmissionDrain) -> Result<(), String> {
        self.admission_drain
            .set(d)
            .map_err(|_| "membership: the admission drain is already set".to_owned())
    }

    /// Whether [`Membership::begin_outgoing_join`] waits for account admissions (the drain is set).
    pub fn drains_account_admissions(&self) -> bool {
        self.admission_drain.get().is_some()
    }

    /// Sets the account steps of membership operations (`Account::membership_hooks`). Set once.
    pub fn set_account_hooks(&self, h: Arc<dyn AccountHooks>) -> Result<(), String> {
        self.account
            .set(h)
            .map_err(|_| "membership: the account hooks are already set".to_owned())
    }

    /// The account steps (none without the account lane).
    pub(crate) fn account_hooks(&self) -> Option<&Arc<dyn AccountHooks>> {
        self.account.get()
    }

    /// `isAccountDeleting` (`account.go:100-102`) through the account hooks; false without the account lane.
    pub fn account_deleting(&self) -> bool {
        self.account_hooks().is_some_and(|h| h.deleting())
    }

    /// How many account deletions began on this node ([`AccountHooks::deletion_epoch`]); 0 without the account lane.
    /// A replacement reads it first and hands it to [`Membership::replace`].
    pub(crate) fn deletion_epoch(&self) -> u64 {
        self.account_hooks().map_or(0, |h| h.deletion_epoch())
    }

    /// [`ACCOUNT_DELETING`] while an account deletion runs (`control.go:733-735`, `ops.go:191-193`, `:239-241`).
    pub(crate) fn not_deleting(&self) -> Result<(), String> {
        if self.account_deleting() {
            return Err(ACCOUNT_DELETING.into());
        }
        Ok(())
    }

    /// An account deletion runs, or one began since the caller read the deletion count `since` (a replacement
    /// started before it would be refused at the account fence).
    pub(crate) fn deleting_since(&self, since: u64) -> bool {
        self.account_deleting() || self.deletion_epoch() != since
    }

    /// The live invite book (replaced with the mesh).
    pub fn book(&self) -> Arc<InviteBook> {
        Arc::clone(&lock(&self.book))
    }

    pub(crate) fn swap_book(&self, b: InviteBook) -> Arc<InviteBook> {
        std::mem::replace(&mut *lock(&self.book), Arc::new(b))
    }

    pub(crate) fn set_book(&self, b: Arc<InviteBook>) {
        *lock(&self.book) = b;
    }

    /// An error when the node failed closed (D7a).
    pub(crate) fn not_failed_closed(&self) -> Result<(), String> {
        match self.core.fail_closed() {
            Some(r) => Err(format!("this node failed closed: {r}")),
            None => Ok(()),
        }
    }

    /// This node's signPub (its key in the view).
    pub fn self_key(&self) -> &str {
        &self.core.keys().sign_pub
    }

    pub(crate) fn dialer(&self) -> Option<Arc<dyn MemberDialer>> {
        self.opts.dialer.clone()
    }

    pub(crate) fn relay_hooks(&self) -> Arc<dyn RelayHooks> {
        self.opts
            .relays
            .clone()
            .unwrap_or_else(|| Arc::new(super::ConfiguredRelays))
    }

    /// `announce`: what this node puts in its sync hellos (`1.1`; `-` announces none, as v1.0 does).
    pub fn announce(&self) -> String {
        match self.opts.announce.as_deref() {
            None | Some("") => VERSION.into(),
            Some("-") => String::new(),
            Some(a) => a.into(),
        }
    }

    /// `helloFrom`: records the version the member with Noise key `noise` (base64url) announced; a change is saved to
    /// versions.json, one save at a time from snapshot to file.
    pub(crate) fn hello_from(&self, noise: &str, pen: &str) {
        let _save = lock(&self.versions_save);
        let snapshot = {
            let mut v = lock(&self.versions);
            if v.get(noise).map(String::as_str) == Some(pen) {
                return;
            }
            v.insert(noise.to_owned(), pen.to_owned());
            v.iter()
                .map(|(k, s)| (k.clone(), s.clone()))
                .collect::<Vec<_>>()
        };
        if let Err(e) = self.core.home().save_versions(&snapshot) {
            self.core.log(&format!("versions.json: {e}"));
        }
    }

    /// The version member `noise` last announced.
    pub fn version_of(&self, noise: &str) -> Option<String> {
        lock(&self.versions).get(noise).cloned()
    }

    /// `requireV11`: pushes to every member, then refuses unless every other member announced 1.1 or the shared epoch.
    pub(crate) async fn require_v11(self: &Arc<Self>, what: &str) -> Result<(), String> {
        self.push_all().await;
        let v = self.core.view();
        let missing: Vec<String> = v
            .sorted_members()
            .into_iter()
            .filter(|m| m.node_id != self.core.keys().node_id)
            .filter(|m| {
                let have = self.version_of(&m.noise_pub);
                have.as_deref() != Some(VERSION) && have.as_deref() != Some(VERSION_SHARED)
            })
            .map(|m| m.name)
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        Err(format!(
            "every member must run pen 1.1 before {what}; these have not announced 1.1 (older, or never online since joining): {}",
            missing.join(", ")
        ))
    }

    /// Signs this node's next record of `typ` and commits it through the single writer; a failed save is the op's
    /// error (Go's `Append` returns it) though the record stays in memory and is retried.
    pub(crate) fn append(&self, typ: &str, f: &RecordFields) -> Result<Record, String> {
        let at = self.core.now_ms();
        let c = self
            .core
            .commit_mesh(|m| m.set.append(&self.id, typ, at, f).map_err(|e| e.0))
            .map_err(|e| e.to_string())?;
        match c.save_error {
            Some(e) => Err(e),
            None => Ok(c.value),
        }
    }

    /// `saveConfig`: writes the held config, keeping a download relay `relay download` set on disk since.
    pub(crate) fn save_config(&self) -> Result<(), String> {
        let _one = lock(&self.cfg_save);
        let cfg = self.core.config();
        self.core
            .home()
            .update_config(|disk| {
                let dl = std::mem::take(&mut disk.download_relay);
                *disk = cfg;
                if !dl.is_empty() {
                    disk.download_relay = dl;
                }
            })
            .map_err(|e| e.to_string())
    }

    /// `downloadRelay`: from config.json as it is now (`relay download` may have changed it).
    pub(crate) fn download_relay(&self) -> String {
        let cfg: Config = self
            .core
            .home()
            .load_config()
            .unwrap_or_else(|_| self.core.config());
        download_relay_of(self.core.channel(), &cfg)
    }

    /// `beginOutgoingJoin` (`outgoing.go:16-33`): marks this node as joining another mesh; admissions already under
    /// way finish first. Invite and code admissions commit under the admission lock, taken and released once here;
    /// account admissions and approvals are waited for through the account lane's drain (when set), bounded by
    /// `cancel` (none: until the daemon stops), with the joining-out flag held. A cancelled wait ends the flag and fails
    /// with [`ERR_CONTEXT_CANCELED`]. No lock is held afterwards.
    pub(crate) async fn begin_outgoing_join(
        &self,
        cancel: Option<&Cancel>,
    ) -> Result<OutgoingJoin<'_>, String> {
        if self
            .joining_out
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("another join is running on this node".into());
        }
        let end = OutgoingJoin(&self.joining_out);
        drop(self.admit.lock().await);
        if let Some(drain) = self.admission_drain.get()
            && drain(cancel.cloned()).await.is_err()
        {
            drop(end);
            return Err(ERR_CONTEXT_CANCELED.into());
        }
        Ok(end)
    }

    /// Whether this node is joining another mesh (nobody joins this one meanwhile).
    pub fn joining_out(&self) -> bool {
        self.joining_out.load(Ordering::SeqCst)
    }

    pub(crate) fn add_waiter(&self, invite: &str) -> oneshot::Receiver<JoinOutcome> {
        let (tx, rx) = oneshot::channel();
        lock(&self.waiters).insert(invite.to_owned(), tx);
        rx
    }

    pub(crate) fn drop_waiter(&self, invite: &str) {
        lock(&self.waiters).remove(invite);
    }

    /// `tellWaiter`.
    pub(crate) fn tell_waiter(&self, invite: &str, o: JoinOutcome) {
        if let Some(tx) = lock(&self.waiters).remove(invite) {
            let _ = tx.send(o);
        }
    }

    /// `refreshPresence`: a sync with every member in the background, at most once per `presence_every` and never two
    /// at once (the dashboard calls it while someone looks at it).
    pub fn refresh_presence(self: &Arc<Self>) {
        {
            let mut p = lock(&self.presence);
            let now = Instant::now();
            let recent =
                p.at.is_some_and(|at| now.duration_since(at) < self.opts.presence_every);
            if p.running || recent {
                return;
            }
            p.running = true;
            p.at = Some(now);
        }
        let m = Arc::clone(self);
        tokio::spawn(async move {
            let members = m.core.view().sorted_members();
            m.push_within(members, m.opts.presence_timeout).await;
            lock(&m.presence).running = false;
        });
    }
}

/// How long one mesh or join session may run (Go's `meshSessionTimeout`).
pub const MESH_SESSION_TIMEOUT: Duration = Duration::from_secs(120);
