//! Reaching an account's members before this node is one of them (`account.go:435-718`): `AccountJoin` races the
//! offered members for a kind 0x04 session, `SyncApproved` fetches the mesh once a locked mesh admitted this node,
//! `FinishJoin` syncs the joined records with every member and every listed machine before they are adopted.
//!
//! In Go these are package functions over the relays and an identity, which `goat2-pen login` calls without a daemon.
//! Here they are methods of [`JoinCtx`] (the channel, the PQ policy, the identity, the dialer): an installed
//! [`Account`] builds one for itself (its seams, race hooks and dialer), and the CLI builds one from a home's identity
//! and a [`super::NetAccountDialer`] with [`JoinCtx::new`], with no daemon or `Core`.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::direct::DIRECT_LABEL;
use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::identity::{PenIdentity, valid_node_id};
use goat2_pen_proto::login::Assertion;
use goat2_pen_proto::mesh::b64::decode_key;
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::noise::PqMode;
use goat2_pen_proto::wire::{ChannelTag, close_code};
use tokio::time::Instant;

use super::dial::{AccountDialer, DialCtx};
use super::meshsync::{check_joined, check_with, sync_initiate};
use super::verdict::{REFUSAL_NOT_MEMBER, REFUSAL_REVOKED, RefuserSet};
use crate::account::Account;
use crate::account::admission::AccountOutcome;
use crate::account::client::OfferedMember;
use crate::membership::{JoinError, MESH_SESSION_TIMEOUT, MeshLink, SessionError, join_error};
use crate::services::opener::direct_urls;

/// `ErrNoMemberOnline`.
pub const ERR_NO_MEMBER_ONLINE: &str = "no member online yet";
/// `ErrNotApproved`.
pub const ERR_NOT_APPROVED: &str = "not approved yet";
/// `pushTimeout` (push.go:22): each member's sync.
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(30);
/// The bound of an account session with no deadline of its own (a QR refresh; Go's control context has none).
pub const ACCOUNT_SESSION_TIMEOUT: Duration = MESH_SESSION_TIMEOUT;

/// How reaching the account's members failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinFail {
    /// `ErrNoMemberOnline`.
    NoMemberOnline,
    /// `ErrNotApproved`.
    NotApproved,
    /// `context.DeadlineExceeded`.
    DeadlineExceeded,
    /// `context.Canceled`.
    Canceled,
    /// `*mesh.RefusedError`.
    Refused {
        reason: String,
        not_member: bool,
        /// When a member's denial of this machine ends (Unix ms), 0 when the member did not say.
        denied_until_ms: i64,
    },
    /// `*mesh.MismatchError`: an answer that breaks the join protocol or names another mesh.
    Mismatch(String),
    /// `*joinRefusal`: this machine's own final verdict on a join. What it found cannot change by asking again.
    Own { code: &'static str, msg: String },
    /// A session's failure (its close code is Go's `relay.CodeOf`).
    Session(SessionError),
    /// Any other error, with its text.
    Other(String),
}

impl std::fmt::Display for JoinFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JoinFail::NoMemberOnline => f.write_str(ERR_NO_MEMBER_ONLINE),
            JoinFail::NotApproved => f.write_str(ERR_NOT_APPROVED),
            JoinFail::DeadlineExceeded => f.write_str("context deadline exceeded"),
            JoinFail::Canceled => f.write_str("context canceled"),
            JoinFail::Refused { reason, .. } => write!(f, "join refused: {reason}"),
            JoinFail::Mismatch(why) => write!(f, "account join: {why}"),
            JoinFail::Own { msg, .. } => f.write_str(msg),
            JoinFail::Session(e) => f.write_str(&e.msg),
            JoinFail::Other(s) => f.write_str(s),
        }
    }
}

fn session_fail(e: SessionError) -> JoinFail {
    if e.code == 0 && e.msg == "context deadline exceeded" {
        return JoinFail::DeadlineExceeded;
    }
    if e.code == 0 && e.msg == "context canceled" {
        return JoinFail::Canceled;
    }
    JoinFail::Session(e)
}

pub(crate) fn join_fail(e: JoinError) -> JoinFail {
    match e {
        JoinError::Refused {
            reason,
            not_member,
            denied_until_ms,
        } => JoinFail::Refused {
            reason,
            not_member,
            denied_until_ms,
        },
        JoinError::Mismatch(why) => JoinFail::Mismatch(why),
        JoinError::Session(s) => session_fail(s),
    }
}

/// The text of a `mesh.AccountJoin` or `mesh.RefreshAccountQR` failure.
pub(crate) fn join_err_text(e: &JoinError) -> String {
    join_fail(e.clone()).to_string()
}

/// `AccountJoinError`: the text `goat2-pen login` prints for a failed [`JoinCtx::account_join`], which returns a failed
/// dial as it is.
pub fn account_join_error(e: &JoinFail) -> String {
    match e {
        JoinFail::Session(s) => join_error(&JoinError::Session(s.clone())),
        JoinFail::Refused {
            reason,
            not_member,
            denied_until_ms,
        } => join_error(&JoinError::Refused {
            reason: reason.clone(),
            not_member: *not_member,
            denied_until_ms: *denied_until_ms,
        }),
        other => other.to_string(),
    }
}

/// `ident.DecodeKey`'s error.
fn bad_key(s: &str) -> String {
    format!("ident: bad key {}", go_quote(s.as_bytes()))
}

/// `directClose`: a close code on a direct path is plain ws and never the member's refusal.
fn direct_close(used: &str, e: SessionError) -> SessionError {
    if used == DIRECT_LABEL {
        return SessionError::other(format!("direct path: {}", e.msg));
    }
    e
}

/// Where and how the joiner reaches the account's members: the relays (`accountJoinRelays`), the entitlement the
/// dials carry (`accountJoinRelayContext`), the caller's cancel and, when it has one, its deadline (Go's `ctx` and
/// `relays` arguments of `AccountJoin`, `SyncApproved`, `SyncWith` and `FinishJoin`).
#[derive(Clone, Debug)]
pub struct Reach {
    pub relays: Vec<String>,
    pub entitlement: Option<String>,
    pub cancel: Cancel,
    pub deadline: Option<Instant>,
}

impl Reach {
    /// A reach over `relays` carrying `entitlement`, ended by `cancel` and, when set, `deadline`.
    pub fn new(
        relays: Vec<String>,
        entitlement: Option<String>,
        cancel: Cancel,
        deadline: Option<Instant>,
    ) -> Self {
        Reach {
            relays,
            entitlement,
            cancel,
            deadline,
        }
    }

    fn within(&self, d: Duration) -> Instant {
        let at = Instant::now() + d;
        self.deadline.map_or(at, |dl| dl.min(at))
    }
}

/// Races `fut` against the reach's cancel and deadline (Go's context errors).
async fn bounded<T>(
    r: &Reach,
    deadline: Instant,
    fut: impl std::future::Future<Output = Result<T, SessionError>>,
) -> Result<T, SessionError> {
    tokio::select! {
        x = fut => x,
        () = r.cancel.cancelled() => Err(SessionError::other("context canceled")),
        () = tokio::time::sleep_until(deadline) => Err(SessionError::other("context deadline exceeded")),
    }
}

/// Test hooks run around each machine's dial in an account join race (Go's `raceHooks`).
pub type RaceHook = Arc<dyn Fn(&str) + Send + Sync>;

/// The protocol step of an account join on a confirmed kind 0x04 session (Go's `mesh.AccountJoin`): `assertion` is the
/// assertion's JSON. An installed node routes it through its seams (unit tests replace it); [`JoinCtx::new`] runs the
/// protocol itself.
pub(crate) trait JoinStep: Send + Sync {
    fn account_join<'a>(
        &'a self,
        link: MeshLink,
        id: &'a PenIdentity,
        ch: ChannelTag,
        name: &'a str,
        assertion: &'a [u8],
        deadline: Instant,
    ) -> BoxFuture<'a, Result<AccountOutcome, JoinError>>;
}

/// `mesh.AccountJoin` itself.
pub(crate) struct Protocol;

/// `mesh.AccountJoin` over `link`: `assertion`, the assertion's JSON, parsed and sent.
pub(crate) async fn protocol_account_join(
    link: MeshLink,
    id: &PenIdentity,
    ch: ChannelTag,
    name: &str,
    assertion: &[u8],
    deadline: Instant,
) -> Result<AccountOutcome, JoinError> {
    let raw = goat2_pen_proto::strictjson::parse(assertion)
        .map_err(|e| JoinError::Session(SessionError::other(e.to_string())))?;
    crate::account::admission::account_join(link.as_ref(), id, ch, name, &raw, deadline).await
}

impl JoinStep for Protocol {
    fn account_join<'a>(
        &'a self,
        link: MeshLink,
        id: &'a PenIdentity,
        ch: ChannelTag,
        name: &'a str,
        assertion: &'a [u8],
        deadline: Instant,
    ) -> BoxFuture<'a, Result<AccountOutcome, JoinError>> {
        Box::pin(protocol_account_join(
            link, id, ch, name, assertion, deadline,
        ))
    }
}

/// An installed node's step: its seams' `mesh_account_join`.
struct SeamStep<'a>(&'a Account);

impl JoinStep for SeamStep<'_> {
    fn account_join<'a>(
        &'a self,
        link: MeshLink,
        _id: &'a PenIdentity,
        _ch: ChannelTag,
        name: &'a str,
        assertion: &'a [u8],
        deadline: Instant,
    ) -> BoxFuture<'a, Result<AccountOutcome, JoinError>> {
        self.0
            .joiner
            .seams
            .mesh_account_join(self.0, link, name, assertion, deadline)
    }
}

static NO_HOOKS: (Option<RaceHook>, Option<RaceHook>) = (None, None);

/// What reaching an account's members needs besides a [`Reach`]: Go's `AccountJoin`, `SyncApproved`, `SyncWith` and
/// `FinishJoin` take the identity, and run their handshakes with the process's channel and PQ policy. No daemon state:
/// the CLI builds one with [`JoinCtx::new`].
pub struct JoinCtx<'a> {
    pub channel: ChannelTag,
    pub pq: PqMode,
    pub identity: &'a Arc<PenIdentity>,
    pub dialer: &'a dyn AccountDialer,
    race_hooks: &'a (Option<RaceHook>, Option<RaceHook>),
    step: &'a dyn JoinStep,
}

impl<'a> JoinCtx<'a> {
    /// A context over `identity` and `dialer` with the protocol's own join step and no race hooks.
    pub fn new(
        channel: ChannelTag,
        pq: PqMode,
        identity: &'a Arc<PenIdentity>,
        dialer: &'a dyn AccountDialer,
    ) -> Self {
        JoinCtx {
            channel,
            pq,
            identity,
            dialer,
            race_hooks: &NO_HOOKS,
            step: &Protocol,
        }
    }

    fn dial(&self) -> DialCtx {
        DialCtx {
            channel: self.channel,
            pq: self.pq,
        }
    }
}

impl Account {
    /// This node's [`JoinCtx`]: its channel, PQ policy, identity, dialer and race hooks, with `step` (its seams).
    fn join_ctx<'a>(&'a self, step: &'a SeamStep<'a>) -> JoinCtx<'a> {
        JoinCtx {
            channel: self.core.channel(),
            pq: self.core.settings().pq_mode,
            identity: &self.joiner.identity,
            dialer: self.joiner.dialer.as_ref(),
            race_hooks: &self.joiner.opts.race_hooks,
            step,
        }
    }

    /// The handshake settings of this node's dials.
    pub(crate) fn dial_ctx(&self) -> DialCtx {
        DialCtx {
            channel: self.core.channel(),
            pq: self.core.settings().pq_mode,
        }
    }

    /// [`JoinCtx::account_join`] with this node's context.
    pub async fn account_join(
        &self,
        r: &Reach,
        name: &str,
        a: Option<&Assertion>,
        members: &[OfferedMember],
    ) -> (Result<AccountOutcome, JoinFail>, OfferedMember) {
        let step = SeamStep(self);
        self.join_ctx(&step).account_join(r, name, a, members).await
    }

    /// [`JoinCtx::sync_approved`] with this node's context.
    pub async fn sync_approved(
        &self,
        r: &Reach,
        member: &OfferedMember,
        mesh_id: &str,
    ) -> Result<RecordSet, JoinFail> {
        let step = SeamStep(self);
        self.join_ctx(&step).sync_approved(r, member, mesh_id).await
    }

    /// [`JoinCtx::sync_with_members`] with this node's context.
    pub async fn sync_with_members(&self, r: &Reach, s: &Mutex<RecordSet>) -> (usize, usize) {
        let step = SeamStep(self);
        self.join_ctx(&step).sync_with_members(r, s).await
    }

    /// [`JoinCtx::finish_join`] with this node's context, for a flow that tries again (`refusers`: its refusers).
    pub(crate) async fn finish_join(
        &self,
        r: &Reach,
        s: &Mutex<RecordSet>,
        listed: &[OfferedMember],
        a: Option<&Assertion>,
        refusers: &RefuserSet,
    ) -> (usize, usize, Result<(), JoinFail>) {
        let step = SeamStep(self);
        self.join_ctx(&step)
            .finish_join_with(r, s, listed, a, Some(refusers))
            .await
    }
}

impl JoinCtx<'_> {
    /// `AccountJoin`: races the offered members for a kind 0x04 session and runs the join on the first that answers.
    /// A machine that refuses as not a member of its mesh is left out and the race runs again among the rest. The
    /// outcome and the member that served it (also on failure, as Go returns it).
    pub async fn account_join(
        &self,
        r: &Reach,
        name: &str,
        a: Option<&Assertion>,
        members: &[OfferedMember],
    ) -> (Result<AccountOutcome, JoinFail>, OfferedMember) {
        // Phones and this machine's own entry admit nobody: left in, they would keep "every machine refused" from being
        // seen.
        let me = self.identity.node_id();
        let mut left = members.to_vec();
        left.retain(|m| m.is_host() && m.node_id != me);
        let mut skipped: Vec<String> = Vec::new();
        loop {
            let (out, by) = self.account_join_once(r, name, a, &left).await;
            match out {
                Err(JoinFail::Refused {
                    not_member: true, ..
                }) => {
                    skipped.push(by.name.clone());
                    left.retain(|m| m.node_id != by.node_id);
                    if left.is_empty() {
                        let e = format!(
                            "every listed machine that answered ({}) is not a member of the mesh; sign in on a current member so the account lists it, then sign in here again",
                            skipped.join(", ")
                        );
                        return (
                            Err(JoinFail::Own {
                                code: REFUSAL_NOT_MEMBER,
                                msg: e,
                            }),
                            by,
                        );
                    }
                }
                other => return (other, by),
            }
        }
    }

    /// `accountJoinOnce`.
    async fn account_join_once(
        &self,
        r: &Reach,
        name: &str,
        a: Option<&Assertion>,
        members: &[OfferedMember],
    ) -> (Result<AccountOutcome, JoinFail>, OfferedMember) {
        let raw = match goat2_pen_proto::control::goencode::marshal(&a) {
            Ok(b) => b,
            Err(e) => {
                return (
                    Err(JoinFail::Other(e.to_string())),
                    OfferedMember::default(),
                );
            }
        };
        let race = r.cancel.child();
        let deadline = r.within(Duration::from_secs(24 * 3600));
        let hooks = &self.race_hooks;
        let self_node = self.identity.node_id();
        let mut dials = FuturesUnordered::new();
        for m in members {
            let Some(noise) = decode_key(&m.noise_pub) else {
                continue;
            };
            if !m.is_host() || m.node_id == self_node || !valid_node_id(&m.node_id) {
                continue; // a phone admits nobody
            }
            let race = race.clone();
            dials.push(async move {
                if let Some(h) = &hooks.0 {
                    h(&m.node_id);
                }
                let dial = self.dialer.open_account(
                    self.dial(),
                    self.identity,
                    &r.relays,
                    r.entitlement.as_deref(),
                    &m.node_id,
                    noise,
                    name,
                    &race,
                );
                let res = tokio::select! {
                    x = dial => x,
                    () = tokio::time::sleep_until(deadline) => Err(SessionError::other("context deadline exceeded")),
                };
                if let Some(h) = &hooks.1 {
                    h(&m.node_id);
                }
                (res, m.clone())
            });
        }
        let mut first: Option<(MeshLink, OfferedMember)> = None;
        let mut errs: Vec<SessionError> = Vec::new();
        while let Some((res, m)) = dials.next().await {
            match res {
                Err(e) => errs.push(e),
                Ok(link) if first.is_none() => {
                    first = Some((link, m));
                    race.cancel();
                }
                Ok(link) => link.close(close_code::NORMAL).await,
            }
        }
        let Some((link, by)) = first else {
            for e in errs {
                if e.code != close_code::OFFLINE {
                    // As it is: its close code says whether trying again can help (`judge_join`).
                    return (Err(session_fail(e)), OfferedMember::default());
                }
            }
            return (Err(JoinFail::NoMemberOnline), OfferedMember::default());
        };
        // The exchange reads with the caller's ctx (account.go:522-523, mesh/account.go:347,367): its cancel ends it
        // with `context canceled`, and the link closes on every exit.
        let exchange = self.step.account_join(
            Arc::clone(&link),
            self.identity,
            self.channel,
            name,
            &raw,
            deadline,
        );
        let out = tokio::select! {
            x = exchange => x.map_err(join_fail),
            () = r.cancel.cancelled() => Err(JoinFail::Canceled),
        };
        link.close(close_code::NORMAL).await;
        (out, by)
    }

    /// `SyncApproved`: fetches the mesh from `member` with a kind 0x01 sync once a locked mesh admitted this node,
    /// applying the join checks.
    pub async fn sync_approved(
        &self,
        r: &Reach,
        member: &OfferedMember,
        mesh_id: &str,
    ) -> Result<RecordSet, JoinFail> {
        let Some(noise) = decode_key(&member.noise_pub) else {
            return Err(JoinFail::Other(bad_key(&member.noise_pub)));
        };
        let deadline = r.within(Duration::from_secs(24 * 3600));
        let opened = bounded(r, deadline, async {
            self.dialer
                .open_mesh(
                    self.dial(),
                    self.identity,
                    &[],
                    &r.relays,
                    r.entitlement.as_deref(),
                    &member.node_id,
                    noise,
                    &r.cancel,
                )
                .await
                .map_err(|(e, _)| e)
        })
        .await;
        let (link, _) = match opened {
            Err(e) if e.code == close_code::NOT_ADMITTED => return Err(JoinFail::NotApproved),
            Err(e) => return Err(session_fail(e)),
            Ok(x) => x,
        };
        let s = Mutex::new(RecordSet::new(self.channel, mesh_id));
        let synced = bounded(r, deadline, sync_initiate(link.as_ref(), &s, deadline)).await;
        link.close(close_code::NORMAL).await;
        match synced {
            Err(e) if e.code == close_code::NOT_ADMITTED => return Err(JoinFail::NotApproved),
            Err(e) => return Err(session_fail(e)),
            Ok(()) => {}
        }
        let recs = s.into_inner().unwrap_or_else(|e| e.into_inner()).records();
        check_joined(self.channel, &self.identity.sign_pub_b64(), mesh_id, &recs)
            .map_err(JoinFail::Other)
    }

    /// One member's sync of `syncWith`: the race over its direct candidates and the relays, a sync held to half the
    /// time left when the direct path won, and on a direct failure a retry over the relays.
    async fn sync_one(
        &self,
        r: &Reach,
        s: &Mutex<RecordSet>,
        node_id: &str,
        noise: [u8; 32],
        direct: &[String],
    ) -> Result<(), SessionError> {
        let pdl = r.within(PUSH_TIMEOUT);
        let opened = bounded(r, pdl, async {
            match self
                .dialer
                .open_mesh(
                    self.dial(),
                    self.identity,
                    direct,
                    &r.relays,
                    r.entitlement.as_deref(),
                    node_id,
                    noise,
                    &r.cancel,
                )
                .await
            {
                Ok(x) => Ok(Ok(x)),
                Err((e, used)) => Ok(Err((e, used))),
            }
        })
        .await;
        let (mut err, used) = match opened {
            Err(e) => (Some(e), String::new()),
            Ok(Err((e, used))) => (Some(e), used),
            Ok(Ok((link, used))) => {
                // A sync on a direct path is held to half the time left, so the relay retry keeps the other half;
                // the session is closed 4408 when that time is up.
                let sdl = if used == DIRECT_LABEL {
                    Instant::now() + pdl.saturating_duration_since(Instant::now()) / 2
                } else {
                    pdl
                };
                let synced = bounded(r, sdl, sync_initiate(link.as_ref(), s, sdl)).await;
                if used == DIRECT_LABEL && Instant::now() >= sdl {
                    link.close(close_code::TIMEOUT).await;
                }
                // Closed in the background: a retry does not wait for a direct socket to finish closing.
                tokio::spawn(async move { link.close(close_code::NORMAL).await });
                (synced.err().map(|e| direct_close(&used, e)), used)
            }
        };
        if err.is_some() && used == DIRECT_LABEL {
            // The direct path won the handshake but failed after it: the relays may still sync, or carry the member's
            // own refusal.
            let retry = bounded(r, pdl, async {
                self.dialer
                    .open_mesh(
                        self.dial(),
                        self.identity,
                        &[],
                        &r.relays,
                        r.entitlement.as_deref(),
                        node_id,
                        noise,
                        &r.cancel,
                    )
                    .await
                    .map_err(|(e, _)| e)
            })
            .await;
            err = match retry {
                Err(e) => Some(e),
                Ok((link, _)) => {
                    let synced = bounded(r, pdl, sync_initiate(link.as_ref(), s, pdl)).await;
                    link.close(close_code::NORMAL).await;
                    synced.err()
                }
            };
        }
        err.map_or(Ok(()), Err)
    }

    /// `SyncWith`: syncs `s` with every other member it lists; how many of the others took part, and how many there are.
    pub async fn sync_with_members(&self, r: &Reach, s: &Mutex<RecordSet>) -> (usize, usize) {
        let (taken, _, others) = self.sync_with(r, s, None).await;
        (taken, others)
    }

    /// `syncWith`: also counts the members that refused this node (4401).
    async fn sync_with(
        &self,
        r: &Reach,
        s: &Mutex<RecordSet>,
        refusers: Option<&RefuserSet>,
    ) -> (usize, usize, usize) {
        let members = s
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .compute_view()
            .sorted_members();
        let self_node = self.identity.node_id();
        let mut others = 0;
        let mut syncs = Vec::new();
        for m in members {
            if m.node_id == self_node {
                continue;
            }
            others += 1;
            let Some(noise) = decode_key(&m.noise_pub) else {
                continue;
            };
            let direct = direct_urls(&m, false);
            syncs.push(async move {
                let done = self.sync_one(r, s, &m.node_id, noise, &direct).await;
                match (&done, refusers) {
                    (Ok(()), Some(x)) => x.accepted(&m.node_id),
                    (Err(e), Some(x)) if e.code == close_code::NOT_ADMITTED => {
                        x.add(&m.node_id, &m.name)
                    }
                    _ => {}
                }
                done
            });
        }
        let results = futures_util::future::join_all(syncs).await;
        let taken = results.iter().filter(|x| x.is_ok()).count();
        let refused = results
            .iter()
            .filter(|x| {
                x.as_ref()
                    .is_err_and(|e| e.code == close_code::NOT_ADMITTED)
            })
            .count();
        (taken, refused, others)
    }

    /// `FinishJoin`: syncs a freshly joined set with every reachable member, as a joiner must before it serves tcp
    /// streams; how many took part and how many there are. It fails when a member refuses this node (it holds a revoke
    /// the admitting member had not heard of), when a listed machine the copy leaves out refuses it, or when the synced
    /// view no longer makes it a member. `a` is the joiner's assertion.
    pub async fn finish_join(
        &self,
        r: &Reach,
        s: &Mutex<RecordSet>,
        listed: &[OfferedMember],
        a: Option<&Assertion>,
    ) -> (usize, usize, Result<(), JoinFail>) {
        self.finish_join_with(r, s, listed, a, None).await
    }

    /// `finishJoin`: [`JoinCtx::finish_join`] for a flow that tries again. `refusers` carries the machines that refused an
    /// earlier attempt, and the join does not finish while one of them has not taken part since. Only a synced view
    /// without this machine is a [`JoinFail::Own`]; a machine that refuses may just not have heard of the admission yet.
    pub(crate) async fn finish_join_with(
        &self,
        r: &Reach,
        s: &Mutex<RecordSet>,
        listed: &[OfferedMember],
        a: Option<&Assertion>,
        refusers: Option<&RefuserSet>,
    ) -> (usize, usize, Result<(), JoinFail>) {
        let (taken, refused, others) = self.sync_with(r, s, refusers).await;
        if refused > 0 {
            let e = format!(
                "{refused} member(s) refuse this machine (revoked, or they have not heard of its admission yet); nothing was changed here, run goat2-pen login again later"
            );
            return (taken, others, Err(JoinFail::Other(e)));
        }
        let names = self.refused_by_listed(r, s, listed, a, refusers).await;
        if !names.is_empty() {
            let e = format!(
                "{}, listed for this account but not a member in the copy of the mesh this machine was given, refuse(s) this machine. Nothing was changed here. Run goat2-pen login again; if it keeps failing, the machine that admitted this one is not a member of the mesh (its own admission lost to a revoke): on a current member check goat2-pen ls, join that machine again with an invite or goat2-pen login through a current member, then sign in here again. If goat2-pen ls on a member you trust shows a machine you do not know, or the machine that admitted this one was lost or stolen, revoke it with goat2-pen revoke --compromised; the machines registered with the account then make the login service forget it",
                names.join(", ")
            );
            return (taken, others, Err(JoinFail::Other(e)));
        }
        let member = s
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .compute_view()
            .members
            .contains_key(&self.identity.sign_pub_b64());
        if !member {
            let e = "after syncing with the other members this machine is not a member (revoked); nothing was changed here";
            let e = JoinFail::Own {
                code: REFUSAL_REVOKED,
                msg: e.into(),
            };
            return (taken, others, Err(e));
        }
        let names = refusers.map(RefuserSet::names).unwrap_or_default();
        if !names.is_empty() {
            let e = format!(
                "{} refused this machine and has not answered since; nothing was changed here",
                names.join(", ")
            );
            return (taken, others, Err(JoinFail::Other(e)));
        }
        (taken, others, Ok(()))
    }

    /// `refusedByListed`: syncs with each listed machine `s` does not count as a member and names those that refuse this
    /// node (4401) after a check with the assertion when there is one. One that accepts merges its records into `s`.
    async fn refused_by_listed(
        &self,
        r: &Reach,
        s: &Mutex<RecordSet>,
        listed: &[OfferedMember],
        a: Option<&Assertion>,
        refusers: Option<&RefuserSet>,
    ) -> Vec<String> {
        let raw = match a
            .map(goat2_pen_proto::control::goencode::marshal)
            .transpose()
        {
            Ok(raw) => raw,
            Err(e) => return vec![e.to_string()],
        };
        let view = s.lock().unwrap_or_else(|e| e.into_inner()).compute_view();
        let me = view
            .members
            .get(&self.identity.sign_pub_b64())
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let self_node = self.identity.node_id();
        let mut checks = Vec::new();
        for m in listed {
            if m.node_id == self_node || !m.is_host() || view.members.contains_key(&m.sign_pub) {
                continue;
            }
            let Some(noise) = decode_key(&m.noise_pub) else {
                continue;
            };
            let (raw, me) = (raw.as_deref(), me.as_str());
            checks.push(async move {
                let pdl = r.within(PUSH_TIMEOUT);
                let opened = bounded(r, pdl, async {
                    self.dialer
                        .open_mesh(
                            self.dial(),
                            self.identity,
                            &[],
                            &r.relays,
                            r.entitlement.as_deref(),
                            &m.node_id,
                            noise,
                            &r.cancel,
                        )
                        .await
                        .map_err(|(e, _)| e)
                })
                .await;
                let err = match opened {
                    Err(e) => Some(e),
                    Ok((link, used)) => {
                        let synced = bounded(r, pdl, sync_initiate(link.as_ref(), s, pdl)).await;
                        link.close(close_code::NORMAL).await;
                        synced.err().map(|e| direct_close(&used, e))
                    }
                };
                // A refusal stands unless the check completes: a member that times out, is older than the check or
                // breaks the session leaves it in place.
                let answered = err
                    .as_ref()
                    .is_none_or(|e| e.code == close_code::NOT_ADMITTED);
                let mut refused = err.is_some_and(|e| e.code == close_code::NOT_ADMITTED);
                if refused && let Some(raw) = raw {
                    refused = self
                        .check_listed(r, pdl, m, noise, me, s, raw)
                        .await
                        .is_err();
                }
                if let Some(x) = refusers {
                    if refused {
                        x.add(&m.node_id, &m.name);
                    } else if answered {
                        x.accepted(&m.node_id); // it synced, or it refused and then the check passed
                    }
                }
                refused.then(|| m.name.clone())
            });
        }
        let mut names: Vec<String> = futures_util::future::join_all(checks)
            .await
            .into_iter()
            .flatten()
            .collect();
        names.sort();
        names
    }

    /// `checkListed`: asks `m` over kind 0x04 whether the records `s` holds make this node a member there.
    // discipline-allow: suppression-reason Go's checkListed takes these arguments one by one
    #[allow(clippy::too_many_arguments)]
    async fn check_listed(
        &self,
        r: &Reach,
        deadline: Instant,
        m: &OfferedMember,
        noise: [u8; 32],
        name: &str,
        s: &Mutex<RecordSet>,
        raw: &[u8],
    ) -> Result<(), SessionError> {
        let link = bounded(r, deadline, async {
            self.dialer
                .open_account(
                    self.dial(),
                    self.identity,
                    &r.relays,
                    r.entitlement.as_deref(),
                    &m.node_id,
                    noise,
                    name,
                    &r.cancel,
                )
                .await
        })
        .await?;
        let checked = bounded(r, deadline, check_with(link.as_ref(), s, raw, deadline)).await;
        link.close(close_code::NORMAL).await;
        checked
    }
}
