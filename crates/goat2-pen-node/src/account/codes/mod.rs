//! Bound invites and code join with its rendezvous.
//!
//! - Bound invites (contract "Bound invites"): `invite` with a `subject`, `mintId` and `expiresAt`, `invite.cancel`,
//!   `invite.status` and `invite.ack` ([`bound`], [`status`]), as pure transitions of the invite book ([`book`]) run
//!   through P2-B's book ([`port`]).
//! - Code join (contract "Code join"): `join.code` on the joining machine ([`joiner`], [`open`]); `join.code.watch`
//!   and `join.code.answer` with the requests ([`joins`]) and the `join-code` desk ([`serve`]) on the member;
//!   `join.code.relay` and the joiner's search of the rendezvous on the relays ([`rendezvous`]).
//!
//! Ports: `pen/internal/daemon/boundinvite.go`, `codejoin.go`, `codejoin_relay.go`, `pen/internal/mesh/{bound,invitestatus}.go`
//! and the bound half of `invites.go`.
//!
//! What it serves (D9: only what works): `join.code.watch` and `join.code.answer` always; with the membership port
//! ([`seams::membership_port`]) and the membership lane, the bound lines and `join.code` (features `invite.subject/1`,
//! `invite.cancel/1`, `invite.mint/1`, `invite.status/1`, `join.code.magicdns/1`); with the sessions lane too, the
//! `join-code` desk and `join.code.relay` (`join.code.relay/1`).
//!
//! Methods other parts call (on [`Account`]): `has_active_code_joins`, `cancel_all_live`.
//!
//! Owner: lane P2-G (account), part `codes`.

mod book;
mod bound;
#[cfg(all(test, unix))]
#[path = "tests/deletion_host.rs"]
mod deletion_host_tests;
#[cfg(all(test, unix))]
mod go_tests;
#[cfg(test)]
#[path = "tests/harness.rs"]
mod harness;
mod joiner;
mod joins;
mod lines;
#[cfg(all(test, unix))]
mod magicdns_tests;
#[cfg(test)]
mod node_tests;
mod open;
mod port;
#[cfg(all(test, unix))]
mod relay_tests;
mod rendezvous;
mod seams;
pub(crate) use seams::replace_mesh;
mod serve;
mod status;
#[cfg(test)]
#[path = "tests/testport.rs"]
mod testport;
mod validate;

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_discovery::magicdns::Dialer;
use goat2_pen_net::socket::NetEnv;
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::identity::PenIdentity;

use super::Account;
use crate::control::{OpCall, OpFuture, OpHandler};
use crate::runtime::{Core, Install};
use crate::sessions::DeskPath;

/// `CodeJoinTTL`'s default: a pending code join lives ten minutes.
pub(crate) const DEFAULT_CODE_JOIN_TTL: Duration = Duration::from_secs(600);
/// `defaultCodeJoinHelloTimeout`.
pub(crate) const DEFAULT_CODE_JOIN_HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// `defaultRendezvousTTL`.
pub(crate) const DEFAULT_RENDEZVOUS_TTL: Duration = Duration::from_secs(600);

/// The features this part serves, in Go's order (`boundinvite.go:20`).
pub const BOUND_FEATURES: &[&str] = &[
    "invite.subject/1",
    "invite.cancel/1",
    "invite.mint/1",
    "invite.status/1",
];
/// `CodeJoinRelayFeature`.
pub const CODE_JOIN_RELAY_FEATURE: &str = "join.code.relay/1";
/// `CodeJoinMagicDNSFeature`.
pub const CODE_JOIN_MAGICDNS_FEATURE: &str = "join.code.magicdns/1";

/// This part's settings (Go's `Options` fields and test hooks of these files).
#[derive(Clone)]
pub struct Options {
    /// `CodeJoinTTL`: how long a pending code join may wait (zero: ten minutes).
    pub code_join_ttl: Duration,
    /// `CodeJoinHelloTimeout`: how long a code joiner may stay silent before its hello (zero: five seconds).
    pub code_join_hello_timeout: Duration,
    /// `RendezvousTTL`: how long one `join.code.relay` keeps the rendezvous open (zero: ten minutes).
    pub rendezvous_ttl: Duration,
    /// `ReplacedBackoff` and `ReplacedMaxBackoff` of the rendezvous uplinks (10 s and 60 s).
    pub replaced_backoff: Duration,
    pub replaced_max_backoff: Duration,
    /// The clock, TLS and jitter of the rendezvous uplinks and the joiner's sockets.
    pub net: NetEnv,
    /// `d.magicDNS`: resolves and dials a `join.code` MagicDNS address (none: Quad100 and the system TCP).
    pub magicdns: Option<Dialer>,
    /// `allowLoopbackCodeJoin`: loopback `join.code` targets (tests only; never set in production).
    pub allow_loopback_code_join: bool,
    /// The membership port before the integrator connects it to `Membership` (tests).
    pub(crate) port: Option<Arc<dyn port::MembershipPort>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            code_join_ttl: DEFAULT_CODE_JOIN_TTL,
            code_join_hello_timeout: DEFAULT_CODE_JOIN_HELLO_TIMEOUT,
            rendezvous_ttl: DEFAULT_RENDEZVOUS_TTL,
            replaced_backoff: crate::links::REPLACED_BACKOFF,
            replaced_max_backoff: crate::links::REPLACED_MAX_BACKOFF,
            net: NetEnv::system(),
            magicdns: None,
            allow_loopback_code_join: false,
            port: None,
        }
    }
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("code_join_ttl", &self.code_join_ttl)
            .field("code_join_hello_timeout", &self.code_join_hello_timeout)
            .field("rendezvous_ttl", &self.rendezvous_ttl)
            .field("allow_loopback_code_join", &self.allow_loopback_code_join)
            .field("port", &self.port.is_some())
            .finish_non_exhaustive()
    }
}

/// This part's state.
#[derive(Debug)]
pub(crate) struct Part {
    /// This node's identity, for the joiner's handshake.
    identity: Arc<PenIdentity>,
    joins: joins::CodeJoins,
    rendezvous: rendezvous::Rendezvous,
}

impl Part {
    pub(crate) fn new(
        _core: &Arc<Core>,
        _opts: &Options,
        id: &PenIdentity,
    ) -> Result<Self, String> {
        let identity = PenIdentity::from_seeds(*id.sign_seed(), *id.noise_priv())
            .map_err(|e| e.to_string())?;
        Ok(Part {
            identity: Arc::new(identity),
            joins: joins::CodeJoins::default(),
            rendezvous: rendezvous::Rendezvous::default(),
        })
    }
}

/// An op handler over the account.
fn handler<F, Fut>(acct: &Arc<Account>, f: F) -> Arc<dyn OpHandler>
where
    F: Fn(Arc<Account>, OpCall) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let a = Arc::clone(acct);
    Arc::new(move |call: OpCall| -> OpFuture { Box::pin(f(Arc::clone(&a), call)) })
}

/// `join.code.relay` (`control.go:351-352`).
async fn serve_relay(acct: Arc<Account>, call: OpCall) {
    let OpCall {
        request, mut conn, ..
    } = call;
    let out = match rendezvous::set_rendezvous(&acct, &request.label).await {
        Ok(r) => encoder_line(&r),
        Err(e) => error_line(&e),
    };
    let _ = conn.write(&out).await;
}

/// Registers this part's ops, desks and features.
pub(crate) fn install(acct: &Arc<Account>, at: &mut Install<'_>) -> Result<(), String> {
    at.op("join.code.watch", handler(acct, joins::serve_watch))?;
    at.op("join.code.answer", handler(acct, joins::serve_answer))?;
    let membership = acct.hooks().membership().is_some();
    if seams::membership_port(acct).is_none() || !membership {
        return Ok(());
    }
    at.bound(handler(acct, bound::serve))?;
    at.op("join.code", handler(acct, joiner::serve))?;
    for f in BOUND_FEATURES {
        at.advertise(f);
    }
    if let Some(sx) = acct.hooks().sessions() {
        sx.set_desk(
            DeskPath::CodeJoin,
            Arc::new(serve::CodeJoinDesk(Arc::downgrade(acct))),
        );
        at.op("join.code.relay", handler(acct, serve_relay))?;
        at.advertise(CODE_JOIN_RELAY_FEATURE);
    }
    at.advertise(CODE_JOIN_MAGICDNS_FEATURE);
    Ok(())
}
