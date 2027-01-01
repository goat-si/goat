//! A local outside client that acts as the Aside thread whose turn it names ([goat2_host_ports::mcp::aside_turns]).

use goat2_contracts::RunId;
use goat2_host_ports::api::{AsideToolList, AsideTurnMatch, AsideTurnRef, McpGrant, SurfaceError};
use goat2_host_ports::mcp::aside_turns::may_act_as_a_thread;

use crate::api::ErrorCode;
use crate::auth::ClientTokenGrant;
use crate::skills::builtin::code_mode_off;
use crate::surface::McpSurface;

impl McpSurface {
    /// The [goat2_host_ports::api::McpHost::aside_turn_grant] effect.
    pub(super) fn named_aside_turn(
        &self,
        client: &ClientTokenGrant,
        goat_turn: &str,
    ) -> AsideTurnMatch {
        let shares = |account: &str| self.provider_registry().shares_active_thread(account);
        let named = (self.mcp_state().aside_turns()).named(goat_turn, client, shares);
        match named {
            // Remote MCP Connect builds its own grants and never asks. It gets nothing here either way.
            AsideTurnMatch::Thread(grant)
                if crate::auth::active_remote_mcp().is_some()
                    || self.is_confined_thread(&grant.thread_id) =>
            {
                AsideTurnMatch::NotAllowed
            }
            AsideTurnMatch::Thread(grant) => {
                let provider = grant.provider_instance_id.as_deref();
                if let Some(provider) = provider.filter(|_| !client.is_aside_connection()) {
                    self.client_tokens().note_full_token_turn(provider);
                }
                AsideTurnMatch::Thread(grant)
            }
            named => named,
        }
    }

    /// The [goat2_host_ports::api::McpHost::aside_turn_open_to] effect.
    pub(super) fn has_aside_turn_for(&self, client: &ClientTokenGrant) -> bool {
        let shares = |account: &str| self.provider_registry().shares_active_thread(account);
        may_act_as_a_thread(client) && self.mcp_state().aside_turns().any_running(shares)
    }

    /// The [goat2_host_ports::api::McpHost::aside_tool_list] effect: the token, the accounts' settings and the
    /// host's switches decide. Whether screen cells are on is the same switch for every caller.
    pub(super) fn aside_tools(&self, client: &ClientTokenGrant) -> Option<AsideToolList> {
        if !may_act_as_a_thread(client) {
            return None;
        }
        let settings = self.provider_registry().code_modes_of_sharing_accounts();
        if settings.is_empty() {
            return None;
        }
        let disabled = self.settings_store().get().disabled_built_in_skills;
        let code_mode = self.screen_state().sandbox_probe().gate_reason().is_none()
            && settings
                .iter()
                .any(|setting| !code_mode_off(*setting, &disabled));
        Some(AsideToolList { code_mode })
    }

    /// B-08: a confined API thread never acts through MCP, whatever token is presented.
    pub(super) fn is_confined_thread(&self, thread: &goat2_contracts::ThreadId) -> bool {
        self.store()
            .card(thread)
            .is_some_and(|card| card.execution_fence.is_confined())
    }

    /// Why a grant that came from [Self::named_aside_turn] no longer counts. Asked at every use, because a code cell
    /// keeps its grant for longer than one request: the same turn still runs, the client token still counts and the
    /// setting is still on, or this answers why not.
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
        if !account.is_some_and(|id| self.provider_registry().shares_active_thread(id)) {
            return refuse(
                ErrorCode::Unauthenticated,
                "thread_credential_required",
                "The person turned off sharing the active GOAT thread with Aside.",
            );
        }
        None
    }
}
