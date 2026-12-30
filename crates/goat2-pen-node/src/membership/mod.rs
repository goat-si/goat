//! The single writer of the mesh store and its view, for everything a member does: invites (plain `invite` only; a
//! request carrying `subject`, `mintId` or `expiresAt`, even null, is the account lane's bound invite, as
//! `boundinvite.go:76-93` and `control.go:282-289` detect it, and never becomes a plain invite), hello and versions,
//! push and sync, join by token and the joining-out guard, revoke, leave, adopt, name, owner, `reconnect` and `lock`
//! (`lock on` only on a daemon that honours account state, D7a), with the D7a transition check on every commit
//! (through [`Core::commit_mesh`] and [`Core::replace_mesh`]).
//!
//! How it attaches. The integrator builds a [`MembershipLane`] with its [`MembershipOptions`] and calls
//! `daemon.install(&lane)`; the lane registers its control ops, replaces P2-A's saved-invite reach policy with its
//! live invite book, and runs the minute prune of expired invites. Two ports connect it to the lanes built beside it:
//!
//! - [`MemberDialer`] (P2-D): opens the confirmed `mesh` session a push needs and the kind 0x03 session a token join
//!   needs. Without one, pushes answer [`NO_DIALER`] per member and a token join fails with it.
//! - [`RelayHooks`] (P2-C): the relays an invite carries (configured, then learned), forgetting learned relays and
//!   whether an uplink was replaced, for `join` and `reconnect`. Without one, the configured relays alone.
//!
//! The account lane (P2-G) attaches after both are installed: [`Membership::set_admission_drain`] (the wait for
//! account admissions every outgoing join owes) and [`Membership::set_account_hooks`] ([`AccountHooks`], the account
//! steps of a mesh replacement, a leave and a revoke, and whether an account deletion runs: while one does, plain
//! invites, served joins, joins and adopts are refused, [`ACCOUNT_DELETING`]). Its bound invites run on the live book
//! through the account lane's port (`account/codes/port.rs`).
//!
//! The other direction: after the lane is installed, [`MembershipLane::node`] gives the [`Membership`] the sessions
//! lane calls for an admitted stream: [`Membership::serve_mesh`] (stream `mesh`), [`Membership::join_psk`] (the
//! responder's PSK for a kind 0x03 `join` admission) and [`Membership::serve_join`] (that stream once confirmed).
//!
//! Ports: `pen/internal/daemon/ops.go`, `push.go`, `presence.go`, `versions.go`, `outgoing.go`, the invite and
//! membership parts of `control.go` and `accept.go`, `pen/internal/mesh/{sync,join,invites}.go` over the proto and
//! store crates, and the `shared.go` symbols P2-A delegates: the install and login commands and
//! `CompromisedNextSteps`.
//!
//! [`Core::commit_mesh`]: crate::runtime::Core::commit_mesh
//! [`Core::replace_mesh`]: crate::runtime::Core::replace_mesh
//!
//! Owner: lane P2-B (membership). Devlog: `docs/design/devlog/2026-12-18-pen-host-rust-migration-p2-b-membership.md`.

mod account;
mod book;
pub mod commands;
mod invite;
mod join;
mod leave;
mod lines;
mod node;
mod ops;
mod push;
mod sync;

use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

pub use account::{ACCOUNT_DELETING, AccountHooks, TakenJoin};
pub(crate) use book::Held;
pub use book::{EndHook, Ended, ExpiryState, InviteBook, Signals};
pub use invite::{DEFAULT_TTL_MS, NO_RELAYS};
pub(crate) use join::join_session;
pub use join::{JoinError, NOT_MEMBER_REASON, already_in_mesh, join_error};
pub use leave::{
    ADDRS_FILE, ERR_NOT_LEAVING, finish_leave, finish_leave_or_empty, remove_node_files,
};
pub use lines::{MeshLink, SessionError};
pub(crate) use node::OutgoingJoin;
pub use node::{ERR_CONTEXT_CANCELED, JoinOutcome, MESH_SESSION_TIMEOUT, Membership};
pub use ops::{LOCK_ON_REFUSED, OPS};
pub use push::{MemberDialer, NO_DIALER, STALE_PUSH};
pub use sync::serve_mesh_owned;

use crate::runtime::bus::StopSignal;
use crate::runtime::ports::ReachPolicy;
use crate::runtime::{Core, Install, Lane};

/// P2-C's relay knowledge, as membership needs it (Go's `relayPlan().mesh()`, `forgetLearnedRelays`, `anyReplaced`,
/// `noteMemberRelay`). Called with no core lock held.
pub trait RelayHooks: Send + Sync {
    /// The relays an invite carries: the configured ones, then those learned from members.
    fn mesh_relays(&self, core: &Core) -> Vec<String> {
        core.config().relay_list()
    }
    /// The configured relays changed: forget the learned ones.
    fn forget_learned(&self, _core: &Core) {}
    /// Whether an uplink was replaced (`reconnect` restarts them then).
    fn any_replaced(&self, _core: &Core) -> bool {
        false
    }
    /// A member answered a push over `url` (a relay URL or `direct`).
    fn note_member_relay(&self, _core: &Core, _url: &str) {}
    /// Wakes disconnected/backed-off uplinks (e.g. a relay in long 404/410 backoff) on manual
    /// `reconnect` without disturbing healthy connected uplinks.
    fn redial_disconnected(&self, _core: &Core) {}
}

/// The relay knowledge without P2-C: config.json's relays.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConfiguredRelays;

impl RelayHooks for ConfiguredRelays {}

/// How the lane runs (Go's `Options` fields of membership).
#[derive(Clone)]
pub struct MembershipOptions {
    /// P2-D's sessions (none: pushes and token joins answer [`NO_DIALER`]).
    pub dialer: Option<Arc<dyn MemberDialer>>,
    /// P2-C's relay knowledge (none: [`ConfiguredRelays`]).
    pub relays: Option<Arc<dyn RelayHooks>>,
    /// What sync hellos announce: none for `1.1`, `-` for nothing (a v1.0 node; tests).
    pub announce: Option<String>,
    /// One push's limit (Go's `PushTimeout`, 30 s).
    pub push_timeout: Duration,
    /// Pushes at once (Go's `DefaultPushConcurrency`, 8).
    pub push_concurrency: usize,
    /// Presence refreshes at most this often (Go's `PresenceEvery`, 30 s).
    pub presence_every: Duration,
    /// A presence push's limit (Go's `PresenceTimeout`, 5 s).
    pub presence_timeout: Duration,
    /// The prune of expired invites (Go's minute loop).
    pub prune_every: Duration,
}

impl Default for MembershipOptions {
    fn default() -> Self {
        MembershipOptions {
            dialer: None,
            relays: None,
            announce: None,
            push_timeout: Duration::from_secs(30),
            push_concurrency: 8,
            presence_every: Duration::from_secs(30),
            presence_timeout: Duration::from_secs(5),
            prune_every: Duration::from_secs(60),
        }
    }
}

impl std::fmt::Debug for MembershipOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MembershipOptions")
            .field("dialer", &self.dialer.is_some())
            .field("relays", &self.relays.is_some())
            .field("announce", &self.announce)
            .finish_non_exhaustive()
    }
}

/// The membership lane (see the module docs).
#[derive(Debug, Default)]
pub struct MembershipLane {
    opts: MembershipOptions,
    node: OnceLock<Arc<Membership>>,
}

impl MembershipLane {
    pub fn new(opts: MembershipOptions) -> Self {
        MembershipLane {
            opts,
            node: OnceLock::new(),
        }
    }

    /// The installed node's membership (none before [`Lane::install`]).
    pub fn node(&self) -> Option<Arc<Membership>> {
        self.node.get().cloned()
    }
}

/// The live invite book as the zero-relay gate's reason (`AnyLive`); a weak link, so the core's ports do not keep the
/// lane alive.
struct LiveInvites(Weak<Membership>);

impl ReachPolicy for LiveInvites {
    fn meant_to_be_reached(&self, core: &Core) -> bool {
        self.0
            .upgrade()
            .is_some_and(|m| m.book().any_live(core.now_ms()))
    }
}

impl Lane for MembershipLane {
    fn name(&self) -> &'static str {
        "membership"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        let m = Membership::new(Arc::clone(at.core()), self.opts.clone())?;
        if self.node.set(Arc::clone(&m)).is_err() {
            return Err("membership: the lane is already installed".into());
        }
        ops::register(&m, at)?;
        at.invites(Arc::new(LiveInvites(Arc::downgrade(&m))));
        let every = self.opts.prune_every;
        // A task's start runs under daemon.lock and before the daemon reports ready, so the start's prune
        // (daemon.go:657-678) never writes over the invites of a node already running on this home.
        at.task(Box::new(move |_core, stop| {
            prune(&m);
            Box::pin(prune_loop(m, every, stop))
        }));
        Ok(())
    }
}

/// `pruneInvites`: an unused invite does not keep its secret in offers.json past its expiry.
fn prune(m: &Membership) {
    if let Err(e) = m.book().prune(m.core.now_ms()) {
        m.core.log(&format!("offers.json: {e}"));
    }
}

/// [`prune`] every `every` while the daemon runs.
async fn prune_loop(m: Arc<Membership>, every: Duration, mut stop: StopSignal) {
    let mut t = tokio::time::interval(every);
    t.tick().await;
    loop {
        tokio::select! {
            _ = t.tick() => prune(&m),
            _ = stop.stopped() => return,
        }
    }
}
