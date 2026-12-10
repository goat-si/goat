//! `host_status.poolMain` (W2-Pool, multi-desktop Bot home): where the Pool's main bot lives when
//! this machine lost the main claim and so has none of its own ([`super::pool::suppresses_local_main`]).
//! The join run refreshes it from its journal after every run, finished or cut off, and host start
//! once; a change wakes `subscribe_host_status`. Off (`GOAT2_POOL` unset) it stays empty.
//!
//! `host_status.poolBrain` (Step 3): the brain as this machine's replica shows it ([`brain_status`]),
//! refreshed by the brain keeper on every tick and right after `pool_primary_set` ([`set_primary`]).

use std::sync::atomic::Ordering;

use goat2_contracts::{PoolBrainStatus, PoolFailoverNotice, PoolMainBot, PoolPrimaryResult};
use goat2_control::ControlNode;
use goat2_control::state::{Command, PoolRefusal, Response};

use super::pool::{JoinJournal, read_journal};
use super::pool_brain::{BrainView, brain_asleep};
use crate::core::Host;

/// The view while the switch is on.
pub(crate) fn for_clients(host: &Host) -> Option<PoolMainBot> {
    let state = host.inner.bot.state();
    let on = state.pool_on.load(Ordering::Relaxed);
    on.then(|| state.pool_main_view.lock().expect("pool main view").clone())
        .flatten()
}

/// The main a journal names on another machine. Ids a client could not read are left out (and
/// logged), so the status frame itself still goes out.
pub(crate) fn main_elsewhere(journal: &JoinJournal) -> Option<PoolMainBot> {
    let main = journal.main.as_ref().filter(|_| journal.main_elsewhere())?;
    let view = PoolMainBot::new(&main.bot_id, &main.machine);
    if view.is_none() {
        tracing::warn!(bot = %main.bot_id, "the Pool's main bot has ids clients cannot read");
    }
    view
}

/// Reads the journal again; wakes host-status subscribers and answers true when the view changed.
pub(crate) fn refresh(host: &Host) -> bool {
    let state = host.inner.bot.state();
    let next = match state
        .pool_on
        .load(Ordering::Relaxed)
        .then(|| read_journal(&host.options().data_dir))
    {
        Some(Ok(journal)) => main_elsewhere(&journal),
        Some(Err(err)) => {
            tracing::warn!(%err, "pool/join.json cannot be read; the Pool main is not shown");
            None
        }
        None => None,
    };
    let previous = std::mem::replace(
        &mut *state.pool_main_view.lock().expect("pool main view"),
        next.clone(),
    );
    let changed = previous != next;
    if changed {
        host.notify_host_status();
    }
    changed
}

/// `host_status.poolBrain` while the switch is on.
pub(crate) fn brain_for_clients(host: &Host) -> Option<PoolBrainStatus> {
    let state = host.inner.bot.state();
    let on = state.pool_on.load(Ordering::Relaxed);
    on.then(|| {
        state
            .pool_brain_view
            .lock()
            .expect("pool brain view")
            .clone()
    })
    .flatten()
}

/// The brain for clients at `now_ms` (pure): `me` is this machine, `primary_set` the primary computer the
/// record names (None = Auto). The failover notice is the [`super::pool_brain::failover_notice`] rule for the
/// primary computer itself: it shows while the record has had a brain lease (a machine answered before) and
/// [`brain_asleep`] says the primary computer is asleep or offline; it names the machine answering meanwhile.
/// Its id changes with the lease generation, so each failover is a new notice.
pub(crate) fn brain_status(
    view: &BrainView,
    primary_set: Option<&str>,
    me: &str,
    now_ms: u64,
) -> Option<PoolBrainStatus> {
    let answering = view
        .lease
        .as_ref()
        .filter(|l| l.live_at(now_ms))
        .map(|l| l.holder_machine.as_str());
    let failover = view
        .lease
        .as_ref()
        .zip(view.primary.as_deref())
        .filter(|(_, primary)| brain_asleep(view, primary, now_ms))
        .map(|(lease, primary)| PoolFailoverNotice {
            id: format!("{primary}:{}", lease.lease_seq),
            sleeping_machine: primary.to_owned(),
            answered_by: answering.filter(|a| *a != primary).map(str::to_owned),
        });
    PoolBrainStatus::new(
        me,
        primary_set,
        view.primary.as_deref(),
        answering,
        failover,
    )
}

/// Replaces the view; wakes host-status subscribers and answers true when it changed.
pub(crate) fn set_brain(host: &Host, next: Option<PoolBrainStatus>) -> bool {
    let state = host.inner.bot.state();
    let previous = std::mem::replace(
        &mut *state.pool_brain_view.lock().expect("pool brain view"),
        next.clone(),
    );
    let changed = previous != next;
    if changed {
        host.notify_host_status();
    }
    changed
}

fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Reads the brain from this machine's replica of the record (`me` is this machine) into the view.
pub(crate) async fn refresh_brain(host: &Host, node: &ControlNode, me: &str) -> bool {
    let (view, primary_set) = node
        .read(|s| {
            (
                BrainView {
                    lease: s.pool.brain_lease.clone(),
                    primary: s.pool_primary().map(str::to_owned),
                },
                s.pool.primary_machine.clone(),
            )
        })
        .await;
    set_brain(
        host,
        brain_status(&view, primary_set.as_deref(), me, wall_ms()),
    )
}

/// Why `pool_primary_set` did not change the primary computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PrimarySetError {
    /// Nothing to set here (the switch is off, or this machine is in no Pool).
    Unavailable(String),
    /// The record could not take it now (no running record, no leader, an older leader); try again.
    Retry(String),
    /// The record refused the machine itself (a worker, an empty or too long id).
    Refused(String),
}

/// The record's answer to [`Command::PoolPrimarySet`] (pure).
pub(crate) fn primary_answer(answer: Response) -> Result<PoolPrimaryResult, PrimarySetError> {
    match answer {
        Response::PoolPrimary { machine } => Ok(PoolPrimaryResult {
            primary_set: machine,
        }),
        Response::PoolRefused {
            reason: PoolRefusal::Worker,
        } => Err(PrimarySetError::Refused(
            "that machine is a worker in the Pool; only a desktop can be the primary computer"
                .into(),
        )),
        Response::PoolRefused { reason } => Err(PrimarySetError::Refused(format!(
            "the Pool refused that machine ({reason:?})"
        ))),
        Response::PayloadTooLarge { max_bytes, .. } => Err(PrimarySetError::Refused(format!(
            "that machine id is longer than the Pool keeps ({max_bytes} bytes)"
        ))),
        Response::Unsupported => Err(PrimarySetError::Retry(
            "the Pool's record leader runs an older build without the primary computer".into(),
        )),
        other => Err(PrimarySetError::Retry(format!(
            "unexpected answer from the Pool's record: {other:?}"
        ))),
    }
}

/// `pool_primary_set`: names the primary computer (`Some`) or sets Auto (`None`) through the record's
/// leader, then refreshes `host_status.poolBrain`.
pub(crate) async fn set_primary(
    host: &Host,
    machine: Option<String>,
) -> Result<PoolPrimaryResult, PrimarySetError> {
    if !host.inner.bot.state().pool_on.load(Ordering::Relaxed) {
        return Err(PrimarySetError::Unavailable(
            "the Pool is off on this machine (GOAT2_POOL)".into(),
        ));
    }
    let journal = read_journal(&host.options().data_dir)
        .map_err(|e| PrimarySetError::Unavailable(format!("pool/join.json cannot be read: {e}")))?;
    let me = journal
        .machine
        .clone()
        .filter(|_| journal.enrolled || journal.main.is_some())
        .ok_or_else(|| PrimarySetError::Unavailable("this machine is not in a Pool".into()))?;
    let cp = host.control_plane();
    let node =
        cp.is_active().then(|| cp.node()).flatten().ok_or_else(|| {
            PrimarySetError::Retry("the Pool's control record is not running".into())
        })?;
    let answer = node
        .propose_or_forward(Command::PoolPrimarySet { machine })
        .await
        .map(|(_, r)| r)
        .map_err(|e| PrimarySetError::Retry(e.to_string()))?;
    let result = primary_answer(answer)?;
    refresh_brain(host, &node, &me).await;
    Ok(result)
}

#[cfg(test)]
#[path = "pool_view_brain_tests.rs"]
mod brain_tests;
