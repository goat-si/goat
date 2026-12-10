//! The Pool's brain on this machine (W2-Pool-2, S1c-2): which machine answers for the Pool's main
//! bot, and the fence its replies and dispatches pass.
//!
//! The record holds one brain lease (goat2-control `state::pool_brain`). This module keeps it:
//!
//! - **Keeper** ([`start`], one tick is [`keep_once`]): every [`BRAIN_RENEW_EVERY`] a desktop in
//!   a Pool reads its replica and asks [`route_main_request`] what to do. It renews the lease it
//!   holds, takes the brain over when the holder's lease ran out (the holder slept or went
//!   offline: a new `lease_seq` and `fence`), and, as the primary computer (the one set, or the
//!   Pool main bot's machine), asks a stand-in to hand the brain back. A worker never asks.
//! - **Gate** ([`output_allowed`]): before the Pool's main bot changes anything (every MCP tool
//!   whose registry `effect` is not `read`, at the MCP router's chokepoint
//!   `McpHost::brain_fence`, and again in the write fence `Host::fence` of the tools that take
//!   it), this machine must hold the brain and a quorum must confirm its fence with
//!   [`BRAIN_CHECK_MARGIN_MS`] to spare (`ControlNode::check_brain_fence`). Anything else
//!   refuses the write: a stale or expired fence (this machine slept and another took over), no
//!   quorum in time, or no control record. So a main bot that wakes after a stand-in answered
//!   cannot answer a second time. The main bot answers on its session thread and on its channel
//!   conversations ([`main_bot_of`]); both are gated.
//! - **Permit** ([`BrainPermit`], [`output_still_valid`]): a live answer is good only until the
//!   time the lease had left minus the margin, counted from before the check was sent, on both
//!   this process's monotonic clock and the wall clock (which keeps running while a laptop
//!   sleeps). The reply is checked against it again right before it is written, so a machine
//!   that paused or slept after its check writes nothing. The record keeps its clock at real
//!   pace within `MAX_BRAIN_SKEW_MS` (goat2-control `state::pool_brain`), and the margin is at
//!   least twice that, so no other machine can be granted the brain before the permit ends.
//!   For the same reason a later gate of the same thread reuses a permit that is still good under
//!   the fence this machine still holds instead of asking the quorum again (the router's gates and
//!   `Host::fence` of one call cost one check). An answer that arrives after the permit it allows
//!   has ended (the machine paused or slept while it waited) confirms nothing. The router asks at
//!   a call's entry and again right before its handler (after authorization, which may wait on a
//!   person), and runs the handler inside the absolute end of the permit that check confirmed
//!   ([`output_permit`], `goat2_engine_api::brain_deadline`): the effect sites check it right
//!   before they act, inside the services that wait (the terminal service before it sends input,
//!   clears, closes or starts a terminal; worktree removal before it stops sessions, prunes, and
//!   right before the folder moves, and a cleanup sweep before each worktree; workspace writes
//!   before the file is written; [`call_deadline_refusal`]); `Host::fence` takers check again at
//!   their fence, and a screen cell of the main bot carries it into the cell runtime, which
//!   refuses every input after it however late the cell started. Thread writes carry it into the
//!   thread's actor (`core::commands::ask` wraps them in `Msg::Fenced`; taken after it they are
//!   refused, and input, stop and interrupt check it again before they commit), and terminal
//!   frames carry it to the socket writer, which never writes one after it. A receiving machine runs a
//!   fenced request inside the deadline of its own confirmation, carried into the task a keyed
//!   launch spawns, and checks it before it creates the thread, queues the input, stops,
//!   interrupts, answers or wakes.
//! - **Dispatch** ([`dispatch_fence`], [`verify_peer_fence`]): an agent-origin write to another
//!   machine (`remote_dispatch`: launch, send, stop, interrupt, decision answer, report) from the
//!   main bot carries this machine's `(bot id, machine, fence)` while its permit is good, and only
//!   to a peer that advertises `remote_dispatch.brain_fence/1`. The receiving machine checks it
//!   again against its own Pool record before it runs anything: the fence must be the live lease
//!   of the Pen-proved sending machine with the margin to spare. A stale fence, a fence of another
//!   machine, a receiver with the Pool off (it cannot check) and no quorum are refused there.
//! - **Failover notice** ([`failover_notice`]): a request that needs a sleeping machine's own files,
//!   login or browser is not run elsewhere silently; the notice names the machine that sleeps and
//!   the one answering meanwhile.
//!
//! Off unless `GOAT2_POOL=1` (as the join): off, no keeper runs and the gate lets every write
//! through, so a machine on its own is unchanged. On, a machine is in a Pool once its join
//! journal says it enrolled (written before its first claim) or named a main, or once its running
//! control record holds Pool state (a lost journal); otherwise it is not gated.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use goat2_contracts::{BotProfile, BotRole, ThreadId, ThreadKind};
use goat2_control::ControlNode;
use goat2_control::node::{BrainFence, FenceCheckError};
use goat2_control::state::{Command, MAX_BRAIN_SKEW_MS, PoolBrainLease, PoolRefusal, Response};
use goat2_host_peer::rpc::PeerBrainFence;
use serde::Serialize;

use super::pool::{JoinJournal, LocalMain, PoolRole, read_journal};
use super::registry;
use crate::core::Host;

/// How long a brain lease lasts without renewal (PRD home.md "봇 넘겨받기 15초").
pub const BRAIN_TTL_MS: u64 = 15_000;
/// How often the keeper renews (three tries per ttl).
pub const BRAIN_RENEW_EVERY: Duration = Duration::from_secs(5);
/// Lease time a reply needs left when its fence is checked: a stand-in can be granted the brain
/// only after the lease ran out, so a reply sent within this margin of a "live" answer is never
/// sent twice. At least twice the record's clock bound (both clocks may be off by it); the
/// reply must land before its [`BrainPermit`] ends.
pub const BRAIN_CHECK_MARGIN_MS: u64 = 5_000;
const _: () = assert!(BRAIN_CHECK_MARGIN_MS >= 2 * MAX_BRAIN_SKEW_MS);

/// How long a confirmed fence may be used: until either clock passes its deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrainPermit {
    pub until: Instant,
    pub until_wall_ms: u64,
    /// The fence the quorum confirmed.
    pub fence: u64,
}

impl BrainPermit {
    /// The permit for a live answer to a check sent at `sent` / `sent_wall_ms`.
    pub fn of(answer: &BrainFence, sent: Instant, sent_wall_ms: u64) -> Option<Self> {
        let lease = answer.lease.as_ref().filter(|_| answer.live)?;
        let left = lease
            .expires_at_ms
            .saturating_sub(answer.checked_at_ms)
            .checked_sub(BRAIN_CHECK_MARGIN_MS)?;
        Some(Self {
            until: sent + Duration::from_millis(left),
            until_wall_ms: sent_wall_ms.saturating_add(left),
            fence: lease.fence,
        })
    }

    /// Still good at these clocks.
    pub fn valid_at(&self, now: Instant, now_wall_ms: u64) -> bool {
        now < self.until && now_wall_ms < self.until_wall_ms
    }
}

/// The brain lease this machine was last granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldBrain {
    pub machine: String,
    pub lease_seq: u64,
    pub fence: u64,
    pub expires_at_ms: u64,
}

impl HeldBrain {
    fn of(lease: &PoolBrainLease) -> Self {
        Self {
            machine: lease.holder_machine.clone(),
            lease_seq: lease.lease_seq,
            fence: lease.fence,
            expires_at_ms: lease.expires_at_ms,
        }
    }
}

/// The record's brain in this machine's replica.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrainView {
    pub lease: Option<PoolBrainLease>,
    /// The primary computer in effect (`ControlState::pool_primary`).
    pub primary: Option<String>,
}

impl BrainView {
    fn live(&self, now_ms: u64) -> Option<&PoolBrainLease> {
        self.lease.as_ref().filter(|l| l.live_at(now_ms))
    }
}

/// Where a request to the Pool's main bot is answered, as this machine sees the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainRoute {
    /// This machine holds the live brain: it answers (each reply after a fence check).
    Here { fence: u64 },
    /// Another machine holds the live brain and answers.
    There { machine: String, until_ms: u64 },
    /// Nobody holds a live brain (`lapsed`: the holder whose lease ran out, asleep or offline):
    /// this machine takes it, then answers.
    TakeOver { lapsed: Option<String> },
    /// This machine is the primary computer and awake again: it asks the stand-in `holder` for the
    /// brain back (the stand-in answers until its lease runs out).
    AskBack { holder: String },
    /// This machine may not answer (a worker) and nobody holds a live brain.
    Unavailable(FailoverNotice),
}

/// What this machine does about a request to the Pool's main bot at `now_ms` (pure).
pub fn route_main_request(view: &BrainView, me: &str, role: PoolRole, now_ms: u64) -> MainRoute {
    let live = view.live(now_ms);
    match live {
        Some(l) if l.holder_machine == me => MainRoute::Here { fence: l.fence },
        Some(l)
            if role == PoolRole::Desktop
                && view.primary.as_deref() == Some(me)
                && l.hand_back_to.as_deref() != Some(me) =>
        {
            MainRoute::AskBack {
                holder: l.holder_machine.clone(),
            }
        }
        Some(l) => MainRoute::There {
            machine: l.holder_machine.clone(),
            until_ms: l.expires_at_ms,
        },
        None if role == PoolRole::Desktop => MainRoute::TakeOver {
            lapsed: view.lease.as_ref().map(|l| l.holder_machine.clone()),
        },
        None => MainRoute::Unavailable(notice(
            view.lease.as_ref().map(|l| l.holder_machine.clone()),
            None,
            Vec::new(),
        )),
    }
}

/// A machine-local resource a request may need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalNeed {
    /// Files only on that machine.
    Files,
    /// A signed-in account or app on that machine.
    Login,
    /// That machine's browser (its profile, cookies, open tabs).
    Browser,
}

impl LocalNeed {
    fn words(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Login => "sign-in",
            Self::Browser => "browser",
        }
    }
}

/// Why a request to the Pool's main bot is not answered as asked, for the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailoverNotice {
    /// The machine that is asleep or offline, if known.
    pub sleeping_machine: Option<String>,
    /// The machine answering for the main bot meanwhile, if any.
    pub answered_by: Option<String>,
    /// What the request needs that only the sleeping machine has.
    pub needs: Vec<LocalNeed>,
    pub text: String,
}

fn notice(
    sleeping: Option<String>,
    answered_by: Option<String>,
    needs: Vec<LocalNeed>,
) -> FailoverNotice {
    let who = sleeping.as_deref().unwrap_or("The main bot's machine");
    let mut text = if needs.is_empty() {
        format!(
            "{who} is asleep or offline and no machine that may answer for the main bot is online."
        )
    } else {
        let what: Vec<&str> = needs.iter().map(|n| n.words()).collect();
        format!(
            "{who} is asleep or offline, and this needs its own {}.",
            what.join(", ")
        )
    };
    match &answered_by {
        Some(by) => text.push_str(&format!(
            " {by} answers for the main bot meanwhile; this runs once {who} is back."
        )),
        None => text.push_str(" It runs once that machine is back."),
    }
    FailoverNotice {
        sleeping_machine: sleeping,
        answered_by,
        needs,
        text,
    }
}

/// Whether the record shows `machine` asleep or offline: it is the primary computer (which
/// holds the brain whenever it is awake) or the last holder, its lease is not live, and it has not
/// asked for the brain back.
pub fn brain_asleep(view: &BrainView, machine: &str, now_ms: u64) -> bool {
    let live = view.live(now_ms);
    if live
        .is_some_and(|l| l.holder_machine == machine || l.hand_back_to.as_deref() == Some(machine))
    {
        return false;
    }
    let lapsed_holder = live.is_none()
        && view
            .lease
            .as_ref()
            .is_some_and(|l| l.holder_machine == machine);
    view.primary.as_deref() == Some(machine) || lapsed_holder
}

/// The notice for a request at `now_ms` that needs `needs` on `machine`, when that machine is
/// asleep as far as the record shows and it is not this one (`me`); None when the request can run
/// (it needs nothing machine-local, or the machine is here or awake).
pub fn failover_notice(
    view: &BrainView,
    me: &str,
    machine: &str,
    needs: &[LocalNeed],
    now_ms: u64,
) -> Option<FailoverNotice> {
    if needs.is_empty() || machine == me || !brain_asleep(view, machine, now_ms) {
        return None;
    }
    let answered_by = view.live(now_ms).map(|l| l.holder_machine.clone());
    Some(notice(
        Some(machine.to_owned()),
        answered_by,
        needs.to_vec(),
    ))
}

/// Why the Pool's main bot may not reply or dispatch from this machine now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrainRefusal {
    /// This machine does not hold the brain; `holder` holds a live one, if anyone.
    NotHolder { holder: Option<String> },
    /// This machine's fence is stale or expired in the record (it slept; `holder` took over).
    Stale { holder: Option<String> },
    /// No quorum confirmed the fence in time, or the control record is not running.
    Unconfirmed(String),
    /// The confirmed fence's time ran out before the write (the machine paused or slept).
    Expired,
}

impl std::fmt::Display for BrainRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let elsewhere = |holder: &Option<String>| match holder {
            Some(h) => format!("{h} answers for the Pool's main bot now"),
            None => "no machine holds the Pool's brain right now".to_owned(),
        };
        match self {
            Self::NotHolder { holder } => write!(
                f,
                "not sent: this machine does not hold the Pool's brain; {}",
                elsewhere(holder)
            ),
            Self::Stale { holder } => write!(
                f,
                "not sent: this machine's brain lease ran out while it was asleep or offline; {}",
                elsewhere(holder)
            ),
            Self::Unconfirmed(why) => write!(
                f,
                "not sent: the Pool could not confirm this machine still answers for the main bot ({why})"
            ),
            Self::Expired => write!(
                f,
                "not sent: this machine paused after the Pool confirmed it answers for the main bot; try again"
            ),
        }
    }
}

/// The control record as the keeper and the gate see it.
pub(crate) trait BrainRecord: Send + Sync {
    /// The brain in this replica (may lag the leader).
    fn view(&self) -> impl Future<Output = BrainView> + Send;
    /// Commits [`Command::PoolBrainAcquire`] through the leader, with this machine's clock and how
    /// long it has waited for a pending takeover (`waited_ms`, monotonic).
    fn acquire(
        &self,
        machine: &str,
        node: u64,
        ttl_ms: u64,
        waited_ms: u64,
    ) -> impl Future<Output = Result<Response, String>> + Send;
    /// `ControlNode::check_brain_fence`.
    fn check(
        &self,
        machine: &str,
        fence: u64,
        margin_ms: u64,
    ) -> impl Future<Output = Result<BrainFence, FenceCheckError>> + Send;
}

/// The host's control node.
pub(crate) struct NodeBrain(pub Arc<ControlNode>);

impl BrainRecord for NodeBrain {
    async fn view(&self) -> BrainView {
        self.0
            .read(|s| BrainView {
                lease: s.pool.brain_lease.clone(),
                primary: s.pool_primary().map(str::to_owned),
            })
            .await
    }

    async fn acquire(
        &self,
        machine: &str,
        node: u64,
        ttl_ms: u64,
        waited_ms: u64,
    ) -> Result<Response, String> {
        self.0
            .propose_or_forward(Command::PoolBrainAcquire {
                machine: machine.to_owned(),
                node,
                ttl_ms,
                wall_ms: self.0.now_ms(),
                waited_ms,
            })
            .await
            .map(|(_, r)| r)
            .map_err(|e| e.to_string())
    }

    async fn check(
        &self,
        machine: &str,
        fence: u64,
        margin_ms: u64,
    ) -> Result<BrainFence, FenceCheckError> {
        self.0.check_brain_fence(machine, fence, margin_ms).await
    }
}

/// This machine for the keeper.
#[derive(Debug, Clone)]
pub(crate) struct BrainCtx {
    pub machine: String,
    pub node: u64,
    pub role: PoolRole,
}

/// The role the brain sees: a worker that holds the Pool's main bot (W2-Pool-1 keeps it there)
/// still answers for it, so it counts as a desktop.
pub(crate) fn brain_role(journal: &JoinJournal) -> PoolRole {
    if journal.role == PoolRole::Worker && journal.local_main != LocalMain::Kept {
        PoolRole::Worker
    } else {
        PoolRole::Desktop
    }
}

pub(crate) fn set_held(host: &Host, held: Option<HeldBrain>) {
    *host.inner.bot.state().brain.lock().expect("brain") = held;
}

/// The brain this machine holds, as last granted (None when it holds none).
pub fn held(host: &Host) -> Option<HeldBrain> {
    host.inner.bot.state().brain.lock().expect("brain").clone()
}

/// Milliseconds since the Unix epoch (the record's clock is the leaders' clocks).
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// One keeper tick at `now_ms`: renews, takes over or asks back as [`route_main_request`] says,
/// and records what the record granted. A takeover from another machine waits one ttl on
/// `mono` (this process's monotonic clock) from the answer that first showed it pending.
pub(crate) async fn keep_once(
    host: &Host,
    record: &impl BrainRecord,
    me: &BrainCtx,
    now_ms: u64,
    mono: &(dyn Fn() -> Instant + Sync),
) -> Result<MainRoute, String> {
    let view = record.view().await;
    let route = route_main_request(&view, &me.machine, me.role, now_ms);
    match &route {
        MainRoute::Here { .. } | MainRoute::TakeOver { .. } | MainRoute::AskBack { .. } => {}
        MainRoute::There { .. } | MainRoute::Unavailable(_) => {
            // Another machine holds the brain (or nobody may): this one holds none.
            if held(host).is_some_and(|h| view.live(now_ms).is_none_or(|l| l.fence != h.fence)) {
                set_held(host, None);
            }
            return Ok(route);
        }
    }
    // Waited for the lapsed lease of another machine whose takeover the record showed pending.
    let waiting = *host
        .inner
        .bot
        .state()
        .brain_takeover
        .lock()
        .expect("brain takeover");
    let waited_ms = match (&view.lease, waiting) {
        (Some(l), Some((fence, since))) if l.fence == fence && l.holder_machine != me.machine => {
            u64::try_from(mono().saturating_duration_since(since).as_millis()).unwrap_or(u64::MAX)
        }
        _ => 0,
    };
    let answer = record
        .acquire(&me.machine, me.node, BRAIN_TTL_MS, waited_ms)
        .await?;
    let mine_pending = |lease: &PoolBrainLease| {
        lease
            .pending_takeover
            .as_ref()
            .is_some_and(|p| p.machine == me.machine)
    };
    {
        let mut takeover = host
            .inner
            .bot
            .state()
            .brain_takeover
            .lock()
            .expect("brain takeover");
        match &answer {
            // Counted from this answer: it is after the old holder's last live confirmation.
            Response::PoolBrain {
                lease,
                granted: false,
            } if mine_pending(lease) => {
                if takeover.is_none_or(|(fence, _)| fence != lease.fence) {
                    *takeover = Some((lease.fence, mono()));
                }
            }
            _ => *takeover = None,
        }
    }
    match answer {
        Response::PoolBrain {
            lease,
            granted: true,
        } if lease.holder_machine == me.machine => {
            if !matches!(route, MainRoute::Here { .. }) {
                tracing::info!(
                    seq = lease.lease_seq,
                    fence = lease.fence,
                    "pool brain: this machine answers for the main bot"
                );
            }
            set_held(host, Some(HeldBrain::of(&lease)));
        }
        Response::PoolBrain { lease, .. } => {
            set_held(host, None);
            tracing::debug!(holder = %lease.holder_machine, "pool brain: held elsewhere");
        }
        Response::PoolRefused {
            reason: PoolRefusal::Worker,
        } => {
            set_held(host, None);
            return Err(
                "the record lists this machine as a worker; it never holds the brain".into(),
            );
        }
        Response::PoolRefused {
            reason: PoolRefusal::ClockSkew,
        } => {
            return Err(
                "this machine's clock and the Pool's differ too much; the brain is not taken"
                    .into(),
            );
        }
        Response::Unsupported => {
            return Err("the control record's leader does not run brain commands yet".into());
        }
        other => return Err(format!("unexpected answer to a brain acquire: {other:?}")),
    }
    Ok(route)
}

/// The gate itself: this machine holds the brain and a quorum confirms its fence. Returns how
/// long the confirmation may be used.
pub(crate) async fn gate(
    host: &Host,
    record: &impl BrainRecord,
    machine: &str,
) -> Result<BrainPermit, BrainRefusal> {
    let Some(held) = held(host).filter(|h| h.machine == machine) else {
        let now = now_ms();
        let holder = record
            .view()
            .await
            .live(now)
            .map(|l| l.holder_machine.clone());
        return Err(BrainRefusal::NotHolder { holder });
    };
    // Counted from before the check is sent: a slow answer only shortens the permit.
    let (sent, sent_wall_ms) = (Instant::now(), now_ms());
    match record
        .check(machine, held.fence, BRAIN_CHECK_MARGIN_MS)
        .await
    {
        // An answer that arrives after its permit ended (the machine paused or slept while it
        // waited) confirms nothing now: another machine may hold the brain by then.
        Ok(answer) if answer.live => BrainPermit::of(&answer, sent, sent_wall_ms)
            .filter(|p| p.valid_at(Instant::now(), now_ms()))
            .ok_or(BrainRefusal::Expired),
        Ok(BrainFence { lease, .. }) => {
            // Never valid again under this fence: the next grant is a new one.
            if self::held(host).is_some_and(|h| h.fence == held.fence) {
                set_held(host, None);
            }
            let holder = lease
                .filter(|l| l.fence != held.fence)
                .map(|l| l.holder_machine);
            Err(BrainRefusal::Stale { holder })
        }
        Err(e) => Err(BrainRefusal::Unconfirmed(e.to_string())),
    }
}

/// Whether this machine may be in a Pool: its journal enrolled or named a main; or, with no such
/// journal (lost), it is configured into a control record that is not running (failed, stopped,
/// superseded: membership unknown, so yes), or its running record has another member or holds
/// Pool state (a replica that has not applied the Pool yet still has the members). Only a machine
/// with no control record at all is standalone.
async fn in_pool(host: &Host, journal: &JoinJournal) -> bool {
    if journal.enrolled || journal.main.is_some() {
        return true;
    }
    let cp = host.control_plane();
    match cp.state() {
        crate::control_plane::ControlPlaneState::Disabled => false,
        crate::control_plane::ControlPlaneState::Active => {
            let Some(node) = cp.node() else {
                return true;
            };
            let health = cp.health_snapshot().await;
            health.voters + health.learners >= 2 || node.read(|s| !s.pool.is_empty()).await
        }
        _ => true,
    }
}

/// Records what [`output_allowed`] decided for the write on `thread` now: `Some(None)` not
/// gated, `Some(Some(_))` gated and confirmed, removed when refused.
pub(crate) fn set_permit(host: &Host, thread: &ThreadId, permit: Option<Option<BrainPermit>>) {
    let mut permits = host
        .inner
        .bot
        .state()
        .brain_permits
        .lock()
        .expect("brain permits");
    match permit {
        Some(p) => {
            permits.insert(thread.clone(), p);
        }
        None => {
            permits.remove(thread);
        }
    }
}

/// The Pool's main bot when it answers on `thread`: its session thread, or one of its channel
/// conversations (a `kind: bot` thread whose parent is the main bot's session thread and whose
/// `botId` is the main bot's, the rule `core::commands::is_bot_work_caller` reads). The Pool
/// stand-in ([`super::pool_sync::STANDIN_BOT_ID`]) counts as the main bot whatever its role, so
/// it is fenced while it starts or stops standing in too. Any other thread, member bots'
/// included, is not gated.
pub(crate) fn main_bot_of(host: &Host, thread: &ThreadId) -> Option<BotProfile> {
    let answers_for_main =
        |bot: &BotProfile| bot.role == BotRole::Main || super::pool_sync::is_standin(&bot.bot_id);
    if let Some(bot) = registry::bot_of_thread(host, thread) {
        return answers_for_main(&bot).then_some(bot);
    }
    let card = host.inner.store.card(thread)?;
    if card.kind != ThreadKind::Bot {
        return None;
    }
    let bot = registry::bot_of_thread(host, &card.parent.as_ref()?.thread_id)?;
    (answers_for_main(&bot) && card.bot_id.as_ref() == Some(&bot.bot_id)).then_some(bot)
}

/// With the Pool off nothing is gated, except the Pool stand-in: it never answers outside a
/// Pool (a stand-in left active when the switch was turned off is retired at start,
/// `pool_sync::retire_when_off`, and refused until then).
fn ungated_unless_standin(host: &Host, thread: &ThreadId) -> Result<(), BrainRefusal> {
    match main_bot_of(host, thread) {
        Some(bot) if super::pool_sync::is_standin(&bot.bot_id) => Err(BrainRefusal::Unconfirmed(
            "the Pool is off on this machine, so its stand-in does not answer".into(),
        )),
        _ => Ok(()),
    }
}

/// A permit an earlier gate of `thread` recorded that is still good now under the fence this
/// machine still holds on `machine`: by the permit's construction no other machine can be granted
/// the brain before it ends, so a second write in that window needs no new quorum answer.
fn reusable_permit(host: &Host, thread: &ThreadId, machine: &str) -> Option<BrainPermit> {
    let permit = host
        .inner
        .bot
        .state()
        .brain_permits
        .lock()
        .expect("brain permits")
        .get(thread)
        .copied()
        .flatten()?;
    let held = held(host)?;
    (held.machine == machine
        && held.fence == permit.fence
        && permit.valid_at(Instant::now(), now_ms()))
    .then_some(permit)
}

/// Hook (the MCP router's chokepoint `McpHost::brain_fence` for every non-read tool, and the
/// write fence `Host::fence`): whether a bot run on `thread` may change anything. Only the
/// Pool's main bot ([`main_bot_of`]) on a machine with the Pool on is gated (see the module
/// docs); a gated write's permit is kept for [`output_still_valid`] and [`dispatch_fence`].
pub(crate) async fn output_allowed(host: &Host, thread: &ThreadId) -> Result<(), BrainRefusal> {
    if !host.inner.bot.state().pool_on.load(Ordering::Relaxed) {
        return ungated_unless_standin(host, thread);
    }
    let Some(bot) = main_bot_of(host, thread) else {
        return Ok(());
    };
    let decided = async {
        let journal = read_journal(&host.options().data_dir)
            .map_err(|e| BrainRefusal::Unconfirmed(format!("pool/join.json unreadable: {e}")))?;
        if !in_pool(host, &journal).await {
            return Ok(None);
        }
        let machine = journal.machine.clone().ok_or_else(|| {
            BrainRefusal::Unconfirmed("this machine's id in the Pool is not known".into())
        })?;
        // Back from a stand-in: nothing is written before its replica is taken in.
        if super::pool_sync::failback_pending(host, &bot) {
            return Err(BrainRefusal::Unconfirmed(
                "this machine is still taking in what the Pool's stand-in said and noted while it was away".into(),
            ));
        }
        let cp = host.control_plane();
        let node =
            cp.is_active().then(|| cp.node()).flatten().ok_or_else(|| {
                BrainRefusal::Unconfirmed("the control record is not running".into())
            })?;
        if let Some(permit) = reusable_permit(host, thread, &machine) {
            return Ok(Some(permit));
        }
        gate(host, &NodeBrain(node), &machine).await.map(Some)
    };
    match decided.await {
        Ok(permit) => {
            set_permit(host, thread, Some(permit));
            Ok(())
        }
        Err(refused) => {
            set_permit(host, thread, None);
            Err(refused)
        }
    }
}

/// Hook (right before a gated write lands, under the same thread fence as [`output_allowed`]):
/// the permit it got is still good now. Writes [`output_allowed`] did not gate pass.
pub(crate) fn output_still_valid(host: &Host, thread: &ThreadId) -> Result<(), BrainRefusal> {
    if !host.inner.bot.state().pool_on.load(Ordering::Relaxed) {
        return ungated_unless_standin(host, thread);
    }
    if main_bot_of(host, thread).is_none() {
        return Ok(());
    }
    let permit = host
        .inner
        .bot
        .state()
        .brain_permits
        .lock()
        .expect("brain permits")
        .get(thread)
        .copied();
    match permit {
        // Not gated (outside a Pool).
        Some(None) => Ok(()),
        Some(Some(p)) if p.valid_at(Instant::now(), now_ms()) => Ok(()),
        Some(Some(_)) => Err(BrainRefusal::Expired),
        None => Err(BrainRefusal::Unconfirmed(
            "no brain check preceded this write".into(),
        )),
    }
}

/// Hook (right before the mutation of an MCP handler that waited since the router's check, with no
/// await between this and the write): refused once the brain deadline of the call this task runs
/// has passed (`goat2_host_ports::brain_deadline`); None when it has not or the call is not gated.
pub(crate) fn call_deadline_refusal() -> Option<crate::api::SurfaceResult> {
    goat2_host_ports::brain_deadline::call_brain_deadline_passed().then(deadline_refusal)
}

/// The refusal of a write that comes after its call's brain deadline.
pub(crate) fn deadline_refusal() -> crate::api::SurfaceResult {
    crate::api::SurfaceResult::err(
        crate::api::ErrorCode::FailedPrecondition,
        "brain_fenced",
        BrainRefusal::Expired.to_string(),
        false,
    )
}

/// Hook (right after a gated check of a bot run: the MCP router before a handler, a screen cell
/// after its write fence): the permit that check confirmed, whose deadline bounds the writes that
/// follow (`goat2_host_ports::brain_deadline`). None when the write is not gated; refused when
/// the permit is gone.
pub(crate) fn output_permit(
    host: &Host,
    thread: &ThreadId,
) -> Result<Option<BrainPermit>, BrainRefusal> {
    if !host.inner.bot.state().pool_on.load(Ordering::Relaxed) {
        return ungated_unless_standin(host, thread).map(|()| None);
    }
    if main_bot_of(host, thread).is_none() {
        return Ok(None);
    }
    let permit = host
        .inner
        .bot
        .state()
        .brain_permits
        .lock()
        .expect("brain permits")
        .get(thread)
        .copied();
    match permit {
        Some(None) => Ok(None),
        Some(Some(p)) if p.valid_at(Instant::now(), now_ms()) => Ok(Some(p)),
        Some(Some(_)) => Err(BrainRefusal::Expired),
        None => Err(BrainRefusal::Unconfirmed(
            "no brain check preceded this write".into(),
        )),
    }
}

/// Hook (an agent-origin write to another machine, right after the caller's write fence): the
/// brain fence the request carries. None when the write is not gated (the Pool off, not the
/// Pool's main bot, outside a Pool); this machine's held lease while the permit the fence
/// recorded for `thread` is still good under it; refused otherwise (nothing is sent).
pub(crate) fn dispatch_fence(
    host: &Host,
    thread: &ThreadId,
) -> Result<Option<PeerBrainFence>, BrainRefusal> {
    if !host.inner.bot.state().pool_on.load(Ordering::Relaxed) {
        return ungated_unless_standin(host, thread).map(|()| None);
    }
    let Some(bot) = main_bot_of(host, thread) else {
        return Ok(None);
    };
    let permit = host
        .inner
        .bot
        .state()
        .brain_permits
        .lock()
        .expect("brain permits")
        .get(thread)
        .copied();
    let permit = match permit {
        // Not gated (outside a Pool).
        Some(None) => return Ok(None),
        Some(Some(p)) if p.valid_at(Instant::now(), now_ms()) => p,
        Some(Some(_)) => return Err(BrainRefusal::Expired),
        None => {
            return Err(BrainRefusal::Unconfirmed(
                "no brain check preceded this dispatch".into(),
            ));
        }
    };
    match held(host) {
        Some(h) if h.fence == permit.fence => Ok(Some(PeerBrainFence {
            bot_id: bot.bot_id.as_str().to_owned(),
            machine: h.machine,
            fence: h.fence,
        })),
        // The keeper or another gate learned the fence is gone since this permit.
        _ => Err(BrainRefusal::Stale { holder: None }),
    }
}

/// Why a peer's agent-origin write is refused on this machine before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerFenceRefusal {
    /// The fence names another machine than the Pen-proved sender.
    Mismatch { claimed: String },
    /// The Pool is off here: this machine cannot check the Pool's brain.
    PoolOff,
    /// No quorum answered, or this machine's control record is not running (retryable).
    Unverified(String),
    /// The record does not confirm the fence: the sender's lease ran out or another machine took
    /// the brain over (`holder`, if anyone holds it now).
    Fenced { holder: Option<String> },
}

impl std::fmt::Display for PeerFenceRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mismatch { claimed } => write!(
                f,
                "nothing ran: the request carries the brain fence of {claimed}, not of the machine that sent it"
            ),
            Self::PoolOff => write!(
                f,
                "nothing ran: the Pool is off on this machine, so it cannot check the Pool's brain fence this request carries"
            ),
            Self::Unverified(why) => write!(
                f,
                "nothing ran: this machine could not confirm the sender still answers for the Pool's main bot ({why})"
            ),
            Self::Fenced { holder: Some(h) } => write!(
                f,
                "nothing ran: the sender's brain lease is no longer live; {h} answers for the Pool's main bot now"
            ),
            Self::Fenced { holder: None } => write!(
                f,
                "nothing ran: the sender's brain lease is no longer live and no machine holds the Pool's brain right now"
            ),
        }
    }
}

/// The receiver's check of a brain fence against a record (pure apart from the record): `fence`
/// must name `peer` (the Pen-proved sender) and be its live lease with [`BRAIN_CHECK_MARGIN_MS`]
/// to spare, as a quorum confirms it now. Returns the permit that confirmation gives (from before
/// the check was sent), which bounds the writes the request then makes.
pub(crate) async fn verify_fence_with(
    record: Option<&impl BrainRecord>,
    pool_on: bool,
    peer: &str,
    fence: &PeerBrainFence,
) -> Result<BrainPermit, PeerFenceRefusal> {
    if fence.machine != peer {
        return Err(PeerFenceRefusal::Mismatch {
            claimed: fence.machine.clone(),
        });
    }
    if !pool_on {
        return Err(PeerFenceRefusal::PoolOff);
    }
    let Some(record) = record else {
        return Err(PeerFenceRefusal::Unverified(
            "the control record is not running".into(),
        ));
    };
    let (sent, sent_wall_ms) = (Instant::now(), now_ms());
    match record
        .check(&fence.machine, fence.fence, BRAIN_CHECK_MARGIN_MS)
        .await
    {
        Ok(answer) if answer.live => match BrainPermit::of(&answer, sent, sent_wall_ms) {
            Some(p) if p.valid_at(Instant::now(), now_ms()) => Ok(p),
            // Live when the record answered, but the answer reached this machine after the time
            // it allows (this machine paused or slept meanwhile): it confirms nothing now.
            Some(_) => Err(PeerFenceRefusal::Unverified(
                "the Pool's confirmation arrived after its time ran out".into(),
            )),
            None => Err(PeerFenceRefusal::Fenced { holder: None }),
        },
        Ok(BrainFence { lease, .. }) => Err(PeerFenceRefusal::Fenced {
            holder: lease
                .filter(|l| l.fence != fence.fence || l.holder_machine != fence.machine)
                .map(|l| l.holder_machine),
        }),
        Err(e) => Err(PeerFenceRefusal::Unverified(e.to_string())),
    }
}

/// Hook (the `/mesh/rpc` handler, before an agent-origin write runs): a request without a brain
/// fence passes as before (not from the Pool's main bot, no deadline); one with a fence runs only
/// when this machine's Pool record confirms it is the live lease of `peer`, the Pen-proved
/// sender, and then inside the deadline of that confirmation (its writes check it right before
/// they land, across waits and the tasks they spawn).
pub(crate) async fn verify_peer_fence(
    host: &Host,
    peer: &str,
    fence: Option<&PeerBrainFence>,
) -> Result<Option<goat2_host_ports::brain_deadline::BrainDeadline>, PeerFenceRefusal> {
    let Some(fence) = fence else {
        return Ok(None);
    };
    let pool_on = host.inner.bot.state().pool_on.load(Ordering::Relaxed);
    let record = if pool_on {
        let cp = host.control_plane();
        cp.is_active().then(|| cp.node()).flatten().map(NodeBrain)
    } else {
        None
    };
    let verdict = verify_fence_with(record.as_ref(), pool_on, peer, fence).await;
    match &verdict {
        Ok(_) => {
            tracing::debug!(%peer, fence = fence.fence, "pool brain: peer dispatch fence confirmed")
        }
        Err(refusal) => {
            tracing::info!(%peer, bot = %fence.bot_id, fence = fence.fence, %refusal, "pool brain: peer dispatch refused")
        }
    }
    verdict.map(|p| {
        Some(goat2_host_ports::brain_deadline::BrainDeadline {
            until: p.until,
            until_wall_ms: p.until_wall_ms,
        })
    })
}

/// Hook (Pool join start, switch on): runs the keeper while this machine is in a Pool.
pub(crate) fn start(host: &Host) {
    let h = host.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::time::sleep(BRAIN_RENEW_EVERY).await;
            let Some(cp) = h.inner.mesh.control_plane().get().cloned() else {
                continue;
            };
            let Some(node) = cp.is_active().then(|| cp.node()).flatten() else {
                set_held(&h, None);
                super::pool_view::set_brain(&h, None);
                // A stand-in stops answering at once.
                super::pool_sync::kick(&h);
                continue;
            };
            let journal = match read_journal(&h.options().data_dir) {
                Ok(j) => j,
                Err(err) => {
                    tracing::warn!(%err, "pool brain: pool/join.json unreadable");
                    continue;
                }
            };
            let Some(machine) = journal.machine.clone() else {
                continue;
            };
            if !(journal.enrolled || journal.main.is_some()) {
                // Not in a Pool yet: nothing to answer for.
                super::pool_view::set_brain(&h, None);
                continue;
            }
            let me = BrainCtx {
                machine,
                node: node.id(),
                role: brain_role(&journal),
            };
            if let Err(err) =
                keep_once(&h, &NodeBrain(node.clone()), &me, now_ms(), &Instant::now).await
            {
                tracing::warn!(%err, "pool brain: not renewed this time");
            }
            // host_status.poolBrain: who answers now, the primary computer, failover.
            super::pool_view::refresh_brain(&h, &node, &me.machine, true).await;
            // Back from a stand-in, the main bot takes in its replica before anything else.
            super::pool_sync::absorb_now(&h).await;
            // The stand-in follows the brain, and the holder sends its replica.
            super::pool_sync::kick(&h);
        }
    });
    host.track(&task);
}

#[cfg(test)]
#[path = "pool_brain_tests.rs"]
mod tests;
