//! Capability flags of the native Cursor driver.
//!
//! Started from the v1 Cursor literal (`goat2-engine-sdk/src/capabilities/cursor.json`, v1
//! `packages/provider-cursor/src/server/capabilities.ts:3-101`) and changed only where the print-mode
//! transport differs from the SDK: no live steering (`supports_active_steering` false; steering by
//! interrupt and restart stays), runtime mode can change per turn (each turn is a new process), tool
//! output arrives with the completed call only, no plan text stream or proposed plan, no snapshot read,
//! no subagent wait, and turn ids are the driver's own (weak). The test below pins every difference
//! against the v1 literal, so a later v1 change shows up here.

use goat2_contracts::{
    ApprovalCapabilities, CheckpointCapabilities, ContextCapabilities, IdentityCapabilities,
    NativeRefStrength, PlanningCapabilities, ProviderCapabilities, RuntimePolicyCapabilities,
    RuntimePolicyEnforcement, SessionCapabilities, StreamingCapabilities, SubagentCapabilities,
    TerminalStatusQuality, ThreadCapabilities, ToolCapabilities, TurnCapabilities,
};

/// The native driver's flags.
pub fn native() -> ProviderCapabilities {
    ProviderCapabilities {
        memory: None,
        sessions: SessionCapabilities {
            source_restriction: Default::default(),
            execution_location: Default::default(),
            follow_up: Default::default(),
            owns_process: None,
            supports_multiple_provider_threads_per_session: false,
            supports_model_switch_in_session: true,
            supports_provider_switching_via_handoff: true,
            supports_runtime_mode_switch_in_session: true,
            pending_requests_survive_restart: false,
        },
        threads: ThreadCapabilities {
            can_create_empty_thread: true,
            can_read_thread_snapshot: false,
            can_rollback_thread: false,
            can_fork_thread: false,
            can_fork_from_turn: false,
            can_fork_while_source_running: None,
            can_fork_from_subagent_thread: false,
            exposes_native_thread_id: true,
            fork_honors_target_cwd: None,
        },
        turns: TurnCapabilities {
            supports_native_goals: None,
            exposes_native_turn_id: false,
            emits_turn_started: true,
            emits_turn_completed: true,
            supports_interrupt: true,
            supports_native_resume: Some(false),
            supports_active_steering: false,
            active_steering_interrupts_tools: Some(false),
            active_steering_accepts_attachments: Some(false),
            active_steering_during_compaction: None,
            supports_steering_by_interrupt_restart: true,
            supports_queued_messages: true,
            terminal_status_quality: TerminalStatusQuality::Strong,
        },
        streaming: StreamingCapabilities {
            streams_assistant_text: true,
            streams_reasoning: true,
            streams_tool_output: false,
            streams_plan_text: false,
            emits_message_completed: true,
        },
        tools: ToolCapabilities {
            exposes_tool_item_ids: true,
            emits_tool_started: true,
            emits_tool_completed: true,
            emits_tool_output: true,
            supports_mcp_tools: true,
            supports_dynamic_tool_callbacks: false,
        },
        approvals: ApprovalCapabilities {
            supports_command_approval: false,
            supports_file_read_approval: false,
            supports_file_change_approval: false,
            supports_apply_patch_approval: false,
            approvals_have_native_request_ids: false,
            approval_callbacks_are_live_only: false,
            approvals_can_originate_from_subagents: false,
        },
        planning: PlanningCapabilities {
            emits_plan_updated: false,
            emits_todo_list: true,
            emits_proposed_plan: false,
            supports_structured_questions: false,
            plan_deltas_have_item_ids: false,
        },
        subagents: SubagentCapabilities {
            supports_subagents: true,
            exposes_subagent_thread_ids: false,
            emits_subagent_lifecycle: true,
            can_wait_for_subagents: false,
            can_close_subagents: false,
            can_fork_subagent_thread: false,
        },
        context: ContextCapabilities {
            accepts_system_context: false,
            accepts_developer_context: false,
            accepts_synthetic_user_context: true,
            can_generate_summaries: true,
            can_consume_handoff_summaries: true,
            supports_delta_handoff: true,
            supports_full_thread_handoff: true,
            max_recommended_handoff_chars: None,
        },
        checkpointing: CheckpointCapabilities {
            app_can_checkpoint_filesystem: true,
            supports_nested_checkpoint_scopes: true,
            provider_can_rollback_conversation: false,
            provider_rollback_returns_snapshot: false,
            provider_can_read_conversation_snapshot: false,
        },
        identity: IdentityCapabilities {
            native_thread_ids: NativeRefStrength::Strong,
            native_turn_ids: NativeRefStrength::Weak,
            native_item_ids: NativeRefStrength::Weak,
            native_request_ids: NativeRefStrength::None,
        },
        runtime_policy: RuntimePolicyCapabilities {
            enforcement: RuntimePolicyEnforcement::Native,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::EngineDriver;

    /// Every flag equals the v1 Cursor literal except the ones the transport cannot keep.
    #[test]
    fn only_the_transport_differences_leave_the_v1_literal() {
        let mut expected =
            goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Cursor).unwrap();
        expected.sessions.supports_runtime_mode_switch_in_session = true;
        expected.threads.can_read_thread_snapshot = false;
        expected.turns.exposes_native_turn_id = false;
        expected.turns.supports_active_steering = false;
        expected.turns.active_steering_interrupts_tools = Some(false);
        expected.streaming.streams_tool_output = false;
        expected.streaming.streams_plan_text = false;
        expected.planning.emits_plan_updated = false;
        expected.planning.emits_proposed_plan = false;
        expected.planning.plan_deltas_have_item_ids = false;
        expected.subagents.can_wait_for_subagents = false;
        expected
            .checkpointing
            .provider_can_read_conversation_snapshot = false;
        expected.identity.native_turn_ids = NativeRefStrength::Weak;
        assert_eq!(native(), expected);
        assert!(native().turns.supports_steering_by_interrupt_restart);
    }
}
