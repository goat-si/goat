//! ACP capability flags, equal to GOAT v1.
//!
//! v1: `packages/provider-acp/src/server/capabilities.ts:15-108` (`AcpProviderCapabilitiesV2`) and
//! `:110-147` (`negotiatedCapabilities`). The literal below is the v1 object with the same keys and
//! values, decoded through `goat2-contracts::ProviderCapabilities` so a typo fails the build's tests.

use goat2_contracts::ProviderCapabilities;
use serde_json::json;

use crate::wire::InitializeInfo;

/// v1 `AcpProviderCapabilitiesV2` (capabilities.ts:15-108), verbatim values.
pub fn acp_base_capabilities() -> ProviderCapabilities {
    serde_json::from_value(json!({
        "sessions": {
            "supportsMultipleProviderThreadsPerSession": false,
            "supportsModelSwitchInSession": false,
            "supportsProviderSwitchingViaHandoff": true,
            "supportsRuntimeModeSwitchInSession": false,
            "pendingRequestsSurviveRestart": false
        },
        "threads": {
            "canCreateEmptyThread": true,
            "canReadThreadSnapshot": false,
            "canRollbackThread": true,
            "canForkThread": false,
            "canForkFromTurn": false,
            "canForkFromSubagentThread": false,
            "exposesNativeThreadId": true
        },
        "turns": {
            "exposesNativeTurnId": false,
            "emitsTurnStarted": true,
            "emitsTurnCompleted": true,
            "supportsInterrupt": true,
            "supportsNativeResume": false,
            "supportsActiveSteering": false,
            "supportsSteeringByInterruptRestart": true,
            "supportsQueuedMessages": true,
            "terminalStatusQuality": "strong"
        },
        "streaming": {
            "streamsAssistantText": true,
            "streamsReasoning": true,
            "streamsToolOutput": true,
            "streamsPlanText": false,
            "emitsMessageCompleted": true
        },
        "tools": {
            "exposesToolItemIds": true,
            "emitsToolStarted": true,
            "emitsToolCompleted": true,
            "emitsToolOutput": true,
            "supportsMcpTools": false,
            "supportsDynamicToolCallbacks": false
        },
        "approvals": {
            "supportsCommandApproval": true,
            "supportsFileReadApproval": true,
            "supportsFileChangeApproval": true,
            "supportsApplyPatchApproval": false,
            "approvalsHaveNativeRequestIds": false,
            "approvalCallbacksAreLiveOnly": true,
            "approvalsCanOriginateFromSubagents": false
        },
        "planning": {
            "emitsPlanUpdated": true,
            "emitsTodoList": true,
            "emitsProposedPlan": false,
            "supportsStructuredQuestions": true,
            "planDeltasHaveItemIds": false
        },
        "subagents": {
            "supportsSubagents": false,
            "exposesSubagentThreadIds": false,
            "emitsSubagentLifecycle": false,
            "canWaitForSubagents": false,
            "canCloseSubagents": false,
            "canForkSubagentThread": false
        },
        "context": {
            "acceptsSystemContext": false,
            "acceptsDeveloperContext": false,
            "acceptsSyntheticUserContext": true,
            "canGenerateSummaries": true,
            "canConsumeHandoffSummaries": true,
            "supportsDeltaHandoff": true,
            "supportsFullThreadHandoff": true,
            "maxRecommendedHandoffChars": null
        },
        "checkpointing": {
            "appCanCheckpointFilesystem": true,
            "supportsNestedCheckpointScopes": true,
            "providerCanRollbackConversation": false,
            "providerRollbackReturnsSnapshot": true,
            "providerCanReadConversationSnapshot": false
        },
        "identity": {
            "nativeThreadIds": "strong",
            "nativeTurnIds": "weak",
            "nativeItemIds": "weak",
            "nativeRequestIds": "weak"
        },
        "runtimePolicy": { "enforcement": "client-boundary" }
    }))
    .expect("v1 ACP capability literal decodes")
}

/// v1 `negotiatedCapabilities` (capabilities.ts:110-147): what the started agent adds.
///
/// `has_mcp_transport` is `true` when the session wires GOAT's MCP server into the agent (via
/// HTTP, MCP-over-ACP, or the stdio bridge). Flavors that do not consume per-session ACP
/// `mcpServers` (such as `EngineDriver::Aside` without HTTP/ACP MCP) keep
/// `base.tools.supports_mcp_tools` instead of claiming MCP tools unconditionally.
pub fn negotiated_capabilities(
    base: &ProviderCapabilities,
    init: &InitializeInfo,
    can_switch_model: bool,
    can_switch_mode: bool,
    steers_with_prompt: bool,
    has_mcp_transport: bool,
) -> ProviderCapabilities {
    let mut caps = base.clone();
    caps.sessions.supports_model_switch_in_session = can_switch_model;
    caps.sessions.supports_runtime_mode_switch_in_session |= can_switch_mode;
    caps.threads.can_read_thread_snapshot = init.load_session;
    // Native fork is backed by session/fork (src/engine/fork.rs) only when the agent advertises
    // it and can reopen the forked session; a fork from a turn also needs an agent that forks at
    // its step messages ([offer_turn_fork], decided by the flavor).
    caps.threads.can_fork_thread = native_fork_backed(init);
    caps.threads.can_fork_from_turn = false;
    caps.turns.supports_active_steering = base.turns.supports_active_steering || steers_with_prompt;
    caps.tools.supports_mcp_tools = base.tools.supports_mcp_tools || has_mcp_transport;
    caps.checkpointing.provider_can_read_conversation_snapshot = init.load_session;
    caps
}

/// Whether a session with these modes (id, name) can follow every change of the thread's access mode: there
/// is a choice, and one of them works and asks. Without that one, a session that left it for a wider mode
/// could not go back.
pub fn modes_can_be_switched(modes: &[(String, String)]) -> bool {
    use crate::registry::modes::{ModeReach, mode_reach, plan_mode};
    let asks = |mode: &(String, String)| {
        mode_reach(&mode.0, &mode.1) == ModeReach::Asks
            && plan_mode(std::slice::from_ref(mode)).is_none()
    };
    modes.len() > 1 && modes.iter().any(asks)
}

/// Whether this agent can back GOAT's native fork: it advertises session/fork and can reopen
/// the forked session later (session/load or session resume).
pub fn native_fork_backed(init: &InitializeInfo) -> bool {
    init.session_fork && (init.load_session || init.session_resume)
}

/// A native fork that also forks from a turn: the turn is named to the agent by the step message
/// it ended on, which GOAT keeps for each turn it ran (src/engine/fork.rs).
pub fn offer_turn_fork(caps: &mut ProviderCapabilities) {
    caps.threads.can_fork_from_turn = true;
    caps.identity.native_turn_ids = goat2_contracts::NativeRefStrength::Strong;
}

/// v1 `ACP_PROMPT_ACTIVITY_UPDATES` (capabilities.ts:208-223).
pub const ACP_PROMPT_ACTIVITY_UPDATES: &[&str] = &[
    "agent_message",
    "agent_message_chunk",
    "agent_thought",
    "agent_thought_chunk",
    "tool_call",
    "tool_call_update",
    "tool_call_content_chunk",
    "terminal_output_chunk",
    "terminal_update",
    "plan",
    "plan_update",
    "plan_removed",
    "compaction_update",
    "compaction_summary_chunk",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_matches_v1_steering_flags() {
        let caps = acp_base_capabilities();
        assert!(!caps.turns.supports_active_steering);
        assert!(caps.turns.supports_steering_by_interrupt_restart);
        assert_eq!(caps.turns.supports_native_resume, Some(false));
        assert!(caps.threads.can_rollback_thread);
        assert!(caps.turns.supports_queued_messages);
    }

    #[test]
    fn negotiation_follows_agent() {
        let base = acp_base_capabilities();
        let init = InitializeInfo {
            load_session: true,
            session_fork: true,
            ..InitializeInfo::default()
        };
        let caps = negotiated_capabilities(&base, &init, true, true, true, true);
        assert!(caps.sessions.supports_model_switch_in_session);
        assert!(caps.sessions.supports_runtime_mode_switch_in_session);
        assert!(caps.threads.can_read_thread_snapshot);
        assert!(
            caps.threads.can_fork_thread,
            "an advertised fork the agent can reopen backs native fork"
        );
        assert!(!caps.threads.can_fork_from_turn);
        let unreopenable = InitializeInfo {
            session_fork: true,
            ..InitializeInfo::default()
        };
        assert!(
            !negotiated_capabilities(&base, &unreopenable, true, false, true, true)
                .threads
                .can_fork_thread,
            "a fork without session/load or resume cannot be resumed, so portable fork runs"
        );
        assert!(caps.turns.supports_active_steering);
        assert!(caps.tools.supports_mcp_tools);
        assert!(caps.checkpointing.provider_can_read_conversation_snapshot);
    }

    #[test]
    fn negotiation_preserves_mcp_honesty_without_transport() {
        let base = acp_base_capabilities();
        let init = InitializeInfo::default();
        let without_transport = negotiated_capabilities(&base, &init, true, true, false, false);
        assert!(
            !without_transport.tools.supports_mcp_tools,
            "without base MCP support or negotiated MCP transport, supports_mcp_tools stays false"
        );

        let mut base_out_of_band = acp_base_capabilities();
        base_out_of_band.tools.supports_mcp_tools = true;
        let out_of_band =
            negotiated_capabilities(&base_out_of_band, &init, true, true, false, false);
        assert!(
            out_of_band.tools.supports_mcp_tools,
            "base out-of-band MCP capability must be preserved even without ACP MCP transport"
        );
    }
}
