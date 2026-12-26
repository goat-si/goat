//! Cursor's static ACP capabilities, before live negotiation.
//!
//! Against the engine helper's flags (crates/goat2-engine-sdk/src/capabilities/cursor.json), from the
//! installed cursor-agent 2026.09.18 ACP server: `loadSession: true` (thread snapshot by
//! `session/load` replay, as Grok and fx), subagents with a child-session stream (crate::subagents).
//! Not reachable over `cursor-agent acp`: active steering (a second `session/prompt` cancels the
//! running one), native turn ids (`session/prompt` answers only `stopReason`), plan text streaming
//! and plan delta ids (`cursor/create_plan` carries the whole plan), waiting on subagents (no wait
//! or close call). docs/design/devlog/2026-12-11-cursor-native-parity.md has the evidence.
use goat2_contracts::ProviderCapabilities;

pub fn native() -> ProviderCapabilities {
    let mut caps = goat2_engine_acp::capabilities::acp_base_capabilities();
    caps.sessions.supports_model_switch_in_session = true;
    caps.sessions.supports_runtime_mode_switch_in_session = true;
    caps.threads.can_rollback_thread = false;
    caps.threads.can_read_thread_snapshot = true;
    caps.checkpointing.provider_can_read_conversation_snapshot = true;
    caps.checkpointing.provider_rollback_returns_snapshot = false;
    caps.tools.supports_mcp_tools = true;
    caps.planning.emits_proposed_plan = true;
    caps.subagents.supports_subagents = true;
    caps.subagents.emits_subagent_lifecycle = true;
    // A child's own permission requests arrive on its session, and its session id is reported.
    caps.subagents.exposes_subagent_thread_ids = true;
    caps.approvals.approvals_can_originate_from_subagents = true;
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
        expected.threads.can_read_thread_snapshot = true;
        expected
            .checkpointing
            .provider_can_read_conversation_snapshot = true;
        expected.checkpointing.provider_rollback_returns_snapshot = false;
        expected.tools.supports_mcp_tools = true;
        expected.planning.emits_proposed_plan = true;
        expected.subagents.supports_subagents = true;
        expected.subagents.emits_subagent_lifecycle = true;
        expected.subagents.exposes_subagent_thread_ids = true;
        expected.approvals.approvals_can_originate_from_subagents = true;
        assert_eq!(super::native(), expected);
        assert!(!expected.turns.supports_active_steering);
        assert!(!expected.turns.exposes_native_turn_id);
        assert!(!expected.streaming.streams_plan_text);
        assert!(!expected.subagents.can_wait_for_subagents);
        assert!(
            expected.approvals.supports_command_approval
                && expected.approvals.supports_file_change_approval
        );
        assert!(
            expected.planning.supports_structured_questions && expected.planning.emits_todo_list
        );
    }
}
