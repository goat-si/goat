//! Cursor's static ACP capabilities, before live negotiation.
use goat2_contracts::ProviderCapabilities;

pub fn native() -> ProviderCapabilities {
    let mut caps = goat2_engine_acp::capabilities::acp_base_capabilities();
    caps.sessions.supports_model_switch_in_session = true;
    caps.sessions.supports_runtime_mode_switch_in_session = true;
    caps.threads.can_rollback_thread = false;
    caps.checkpointing.provider_rollback_returns_snapshot = false;
    caps.tools.supports_mcp_tools = true;
    caps.planning.emits_proposed_plan = true;
    caps
}

#[cfg(test)]
mod tests {
    #[test]
    fn differences_from_acp_base_are_explicit() {
        let mut expected = goat2_engine_acp::capabilities::acp_base_capabilities();
        expected.sessions.supports_model_switch_in_session = true;
        expected.sessions.supports_runtime_mode_switch_in_session = true;
        expected.threads.can_rollback_thread = false;
        expected.checkpointing.provider_rollback_returns_snapshot = false;
        expected.tools.supports_mcp_tools = true;
        expected.planning.emits_proposed_plan = true;
        assert_eq!(super::native(), expected);
        assert!(!expected.turns.supports_active_steering);
        assert!(
            expected.approvals.supports_command_approval
                && expected.approvals.supports_file_change_approval
        );
        assert!(
            expected.planning.supports_structured_questions && expected.planning.emits_todo_list
        );
    }
}
