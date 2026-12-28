//! The Aside turns running on this host, and which of them a local outside client may act as.
//!
//! Aside takes no MCP servers per session: it only has its one registered `goat2` server, which signs in with a client
//! token. While an Aside turn runs, and only when the person turned it on for that Aside account, a request with a
//! full-access client token gets the grant of the running thread instead of an outside client's.
//!
//! Everything here is in memory. An entry lives as long as its [AsideTurnLease], which the thread's actor keeps inside
//! the running turn: however the turn ends, dropping it takes the entry away.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_contracts::{EngineDriver, RunId};

use crate::api::{AsideTurnRef, McpGrant};
use crate::auth::{AUTH_STANDARD_CLIENT_SCOPES, ClientTokenGrant, ClientTokenMode};

#[derive(Default)]
pub struct AsideTurns {
    running: Mutex<Vec<RunningTurn>>,
    next_id: AtomicU64,
}

struct RunningTurn {
    lease_id: u64,
    run_id: RunId,
    /// None: the turn's process has no grant. The turn still counts as running.
    grant: Option<McpGrant>,
    /// Aside sent something of this turn, so it works on it. A turn that waits for another one is silent.
    has_output: bool,
}

/// One running Aside turn. Dropping it ends the turn for [AsideTurns].
#[must_use = "the turn counts as running only while its lease is kept"]
pub struct AsideTurnLease {
    turns: Arc<AsideTurns>,
    lease_id: u64,
}

impl AsideTurnLease {
    /// The engine sent output of this turn.
    pub fn note_output(&self) {
        let mut running = self.turns.locked();
        if let Some(turn) = running.iter_mut().find(|t| t.lease_id == self.lease_id) {
            turn.has_output = true;
        }
    }
}

impl Drop for AsideTurnLease {
    fn drop(&mut self) {
        self.turns.locked().retain(|t| t.lease_id != self.lease_id);
    }
}

impl AsideTurns {
    fn locked(&self) -> MutexGuard<'_, Vec<RunningTurn>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes a turn that starts now. None for every engine but Aside.
    pub fn begin(
        self: &Arc<Self>,
        driver: &EngineDriver,
        run_id: &RunId,
        grant: Option<McpGrant>,
    ) -> Option<AsideTurnLease> {
        if *driver != EngineDriver::Aside {
            return None;
        }
        let lease_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.locked().push(RunningTurn {
            lease_id,
            run_id: run_id.clone(),
            grant,
            has_output: false,
        });
        Some(AsideTurnLease {
            turns: Arc::clone(self),
            lease_id,
        })
    }

    /// The running thread's own grant for a request of `client`, or None to leave it an outside client.
    ///
    /// `shares` answers whether an Aside account has the setting on. Nothing in the request tells which of several turns
    /// is calling, so see [working_turn].
    pub fn grant_for(
        &self,
        client: &ClientTokenGrant,
        shares: impl FnOnce(&str) -> bool,
    ) -> Option<McpGrant> {
        if !is_unrestricted(client) {
            return None;
        }
        let (mut grant, turn) = {
            let running = self.locked();
            let working = working_turn(&running)?;
            let turn = AsideTurnRef {
                lease_id: working.lease_id,
                run_id: working.run_id.clone(),
                client_token_id: client.token_id.clone(),
            };
            (working.grant.clone()?, turn)
        };
        if !shares(grant.provider_instance_id.as_deref()?) {
            return None;
        }
        grant.aside_turn = Some(turn);
        Some(grant)
    }

    /// Whether the turn a grant was given for is still running.
    pub fn is_running(&self, turn: &AsideTurnRef) -> bool {
        self.locked()
            .iter()
            .any(|t| t.lease_id == turn.lease_id && t.run_id == turn.run_id)
    }
}

/// The one turn Aside works on now, or None when that is not certain.
///
/// Aside's bridge runs the turns of one account one after the other, so of several turns of the same account only the
/// one with output is at work and the others wait. Turns of different accounts can really run at the same time: then
/// nobody is picked, also when only one of the accounts shares its thread.
fn working_turn(running: &[RunningTurn]) -> Option<&RunningTurn> {
    if let [only] = running {
        return Some(only);
    }
    let account = |turn: &RunningTurn| turn.grant.as_ref()?.provider_instance_id.clone();
    let first = account(running.first()?)?;
    if running
        .iter()
        .any(|turn| account(turn).as_ref() != Some(&first))
    {
        return None;
    }
    let mut at_work = running.iter().filter(|turn| turn.has_output);
    at_work.next().filter(|_| at_work.next().is_none())
}

/// A full-access token that was not narrowed by scope: acting as the thread gives it nothing it was denied by name.
fn is_unrestricted(client: &ClientTokenGrant) -> bool {
    client.mode == ClientTokenMode::FullAccess
        && AUTH_STANDARD_CLIENT_SCOPES
            .iter()
            .all(|scope| client.has_scope(scope))
}

#[cfg(test)]
#[path = "aside_turns_tests.rs"]
mod tests;
