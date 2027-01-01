//! The Aside turns running on this host, and which of them a local outside client may act as.
//!
//! Aside takes no MCP servers per session: it only has its one registered `goat2` server, which signs in with a client
//! token, and nothing in its requests tells its conversations apart. So GOAT gives each turn an id
//! ([goat2_engine_api::goat_turn]), which the agent sends back with its calls. A call that names a running turn gets the
//! grant of that turn's thread, when its token may do everything the thread may. The id alone allows nothing.
//!
//! Everything here is in memory. An entry lives as long as its [AsideTurnLease], which the thread's actor keeps with the
//! run: however the turn ends, dropping it takes the entry away.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_contracts::RunId;
use goat2_engine_api::goat_turn::RunningGoatTurn;

use crate::api::{AsideTurnMatch, AsideTurnRef, McpGrant};
use crate::auth::{AUTH_STANDARD_CLIENT_SCOPES, ClientTokenGrant, ClientTokenMode};

#[derive(Default)]
pub struct AsideTurns {
    running: Mutex<Vec<RunningTurn>>,
    next_lease: AtomicU64,
}

struct RunningTurn {
    lease_id: u64,
    goat_turn: String,
    run_id: RunId,
    grant: McpGrant,
}

/// One running Aside turn. Dropping it ends the turn for [AsideTurns].
#[must_use = "the turn counts as running only while its lease is kept"]
pub struct AsideTurnLease {
    turns: Arc<AsideTurns>,
    lease_id: u64,
    goat_turn: RunningGoatTurn,
}

impl AsideTurnLease {
    /// The id for the messages of this turn.
    pub fn goat_turn(&self) -> &str {
        self.goat_turn.id()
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

    /// Notes a turn before its message goes out, so its first call finds it.
    pub fn begin(self: &Arc<Self>, run_id: &RunId, grant: McpGrant) -> AsideTurnLease {
        let lease_id = self.next_lease.fetch_add(1, Ordering::Relaxed);
        let goat_turn = RunningGoatTurn::begin();
        self.locked().push(RunningTurn {
            lease_id,
            goat_turn: goat_turn.id().to_owned(),
            run_id: run_id.clone(),
            grant,
        });
        AsideTurnLease {
            turns: Arc::clone(self),
            lease_id,
            goat_turn,
        }
    }

    /// What a call of `client` that named `goat_turn` may act as. `shares` answers whether an Aside account has the
    /// setting on.
    pub fn named(
        &self,
        goat_turn: &str,
        client: &ClientTokenGrant,
        shares: impl FnOnce(&str) -> bool,
    ) -> AsideTurnMatch {
        let (mut grant, turn) = {
            let running = self.locked();
            let Some(named) = running.iter().find(|turn| turn.goat_turn == goat_turn) else {
                return AsideTurnMatch::NotRunning;
            };
            let turn = AsideTurnRef {
                lease_id: named.lease_id,
                run_id: named.run_id.clone(),
                client_token_id: client.token_id.clone(),
            };
            (named.grant.clone(), turn)
        };
        let shared = grant.provider_instance_id.as_deref().is_some_and(shares);
        if !shared || !may_act_as_a_thread(client) {
            return AsideTurnMatch::NotAllowed;
        }
        grant.aside_turn = Some(turn);
        AsideTurnMatch::Thread(Box::new(grant))
    }

    /// Whether a turn runs whose account has the setting on.
    pub fn any_running(&self, shares: impl Fn(&str) -> bool) -> bool {
        let mut accounts: Vec<String> = (self.locked().iter())
            .filter_map(|turn| turn.grant.provider_instance_id.clone())
            .collect();
        accounts.sort_unstable();
        accounts.dedup();
        accounts.iter().any(|account| shares(account))
    }

    /// Whether the turn a grant was given for is still running.
    pub fn is_running(&self, turn: &AsideTurnRef) -> bool {
        self.locked()
            .iter()
            .any(|t| t.lease_id == turn.lease_id && t.run_id == turn.run_id)
    }
}

/// Aside's own connection, or a full-access token that was not narrowed by scope: acting as the thread gives it nothing
/// it was denied by name.
pub fn may_act_as_a_thread(client: &ClientTokenGrant) -> bool {
    client.is_aside_connection()
        || client.mode == ClientTokenMode::FullAccess
            && AUTH_STANDARD_CLIENT_SCOPES
                .iter()
                .all(|scope| client.has_scope(scope))
}

#[cfg(test)]
#[path = "aside_turns_tests.rs"]
mod tests;
