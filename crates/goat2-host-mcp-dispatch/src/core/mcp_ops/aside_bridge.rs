//! A local outside client that acts as the running Aside thread ([goat2_host_ports::mcp::aside_turns]).

use goat2_contracts::RunId;
use goat2_host_ports::api::{AsideTurnRef, McpGrant, SurfaceError};

use crate::api::ErrorCode;
use crate::auth::ClientTokenGrant;
use crate::providers::settings::shares_active_thread_mcp;
use crate::surface::McpSurface;

impl McpSurface {
    /// Whether the person lets the agent of this Aside account act as its running thread. Read at each request, so
    /// turning it off counts at once.
    fn aside_account_shares(&self, instance_id: &str) -> bool {
        self.provider_registry()
            .instance(instance_id)
            .is_some_and(|account| shares_active_thread_mcp(&account.driver, &account.config))
    }

    /// The [goat2_host_ports::api::McpHost::aside_turn_grant] effect.
    pub(super) fn running_aside_grant(&self, client: &ClientTokenGrant) -> Option<McpGrant> {
        // Remote MCP Connect builds its own grants and never asks. It gets nothing here either way.
        if crate::auth::active_remote_mcp().is_some() {
            return None;
        }
        self.mcp_state()
            .aside_turns()
            .grant_for(client, |id| self.aside_account_shares(id))
            .filter(|grant| !self.is_confined_thread(&grant.thread_id))
    }

    /// B-08: a confined API thread never acts through MCP, whatever token is presented.
    pub(super) fn is_confined_thread(&self, thread: &goat2_contracts::ThreadId) -> bool {
        self.store()
            .card(thread)
            .is_some_and(|card| card.execution_fence.is_confined())
    }

    /// Why a grant that came from [Self::running_aside_grant] no longer counts. Asked at every use, because a code cell or a
    /// subscription keeps its grant for longer than one request: the same turn still runs, the client token still
    /// counts and the setting is still on, or this answers why not.
    pub(super) fn aside_turn_refusal(
        &self,
        grant: &McpGrant,
        turn: &AsideTurnRef,
        active_run: &RunId,
    ) -> Option<SurfaceError> {
        let refuse = |code, reason, message| Some(SurfaceError::new(code, reason, message, false));
        if turn.run_id != *active_run || !self.mcp_state().aside_turns().is_running(turn) {
            return refuse(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "the Aside turn this call was made in has ended, so nothing was written",
            );
        }
        let tokens = self.secrets_state().client_tokens();
        if !tokens.is_active(&turn.client_token_id) {
            return refuse(
                ErrorCode::Unauthenticated,
                "token_revoked",
                "This GOAT MCP client token has been revoked or expired.",
            );
        }
        let account = grant.provider_instance_id.as_deref();
        if !account.is_some_and(|id| self.aside_account_shares(id)) {
            return refuse(
                ErrorCode::Unauthenticated,
                "thread_credential_required",
                "The person turned off sharing the active GOAT thread with Aside.",
            );
        }
        None
    }
}
