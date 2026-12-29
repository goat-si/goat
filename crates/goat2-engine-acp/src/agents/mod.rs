//! Vendor ACP flavors.
pub mod antigravity;
pub mod antigravity_account;
pub mod antigravity_auth;
mod antigravity_disposable;
pub mod antigravity_files;
mod antigravity_fork_source;
pub mod antigravity_goat1_sign_in;
pub mod antigravity_goat_tools;
pub mod antigravity_media;
pub mod antigravity_prompt;
pub mod antigravity_protocol;
pub mod antigravity_recovery;
mod antigravity_removal;
pub mod antigravity_sign_in;
pub mod antigravity_subagent;
pub mod antigravity_transcript;
pub mod antigravity_user_files;
mod antigravity_workflow;
pub mod aside;
pub mod fx;
pub mod fx_skills;
pub mod grok;
pub mod grok_auth;
pub mod grok_media;
pub mod grok_model;
pub mod grok_notifications;
pub mod grok_plan;
pub mod grok_probe_diag;
pub mod grok_sign_in;
pub mod grok_skills;
pub mod grok_slots;
pub mod grok_tools;
pub mod grok_xai_oauth;
pub mod skill_access;
pub mod xai_requests;

/// True for a 36-byte ASCII hyphenated UUID (`8-4-4-4-12` hex digits, any case).
pub(super) fn is_hyphenated_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, &byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::{antigravity::Antigravity, fx::Fx, grok::Grok};
    use crate::{
        flavor::{AcpFlavor, AuthPolicy, FlavorEvent, ResumeMethod},
        policy::{Disposition, RuntimePolicy},
        wire::{InitializeInfo, ModeState},
    };
    use goat2_contracts::RuntimeMode;
    use serde_json::json;
    #[test]
    fn flags_match_vendor_overrides() {
        let g = Grok::default().capabilities();
        assert!(
            g.sessions.supports_model_switch_in_session
                && g.threads.can_read_thread_snapshot
                && g.subagents.exposes_subagent_thread_ids
                && g.subagents.emits_subagent_lifecycle
                && g.tools.supports_mcp_tools
                && g.checkpointing.provider_can_read_conversation_snapshot
        );
        let f = Fx::default().capabilities();
        assert!(
            f.sessions.supports_model_switch_in_session
                && f.sessions.supports_runtime_mode_switch_in_session
                && f.threads.can_read_thread_snapshot
                && f.subagents.supports_subagents
                && f.subagents.emits_subagent_lifecycle
                && !f.subagents.exposes_subagent_thread_ids
        );
        let a = Antigravity::default().capabilities();
        assert!(
            a.sessions.supports_runtime_mode_switch_in_session
                && a.tools.supports_mcp_tools
                && a.subagents.supports_subagents
                && !a.threads.can_read_thread_snapshot
                && a.approvals.approvals_can_originate_from_subagents
                && a.subagents.exposes_subagent_thread_ids
                && a.subagents.emits_subagent_lifecycle
                && a.subagents.can_close_subagents
                && a.turns.supports_native_resume == Some(true)
        );
    }
    /// Only Grok has `search_tool`, so only Grok is told to use it; only Antigravity wraps a
    /// text generation prompt.
    #[test]
    fn tool_search_and_text_generation_prompt_belong_to_their_flavor() {
        let registry = crate::registry::RegistryAgentFlavor::new(
            "mock",
            crate::flavor::LaunchCommand {
                program: "mock-agent".into(),
                args: Vec::new(),
                env: Vec::new(),
                env_remove: Vec::new(),
            },
            true,
        );
        let flavors: [(&dyn AcpFlavor, bool, bool); 4] = [
            (&Grok::default(), true, false),
            (&Antigravity::default(), false, true),
            (&Fx::default(), false, false),
            (&registry, false, false),
        ];
        for (flavor, tool_search, wraps) in flavors {
            assert_eq!(flavor.tool_search(), tool_search, "{}", flavor.driver());
            let prompt = flavor.text_generation_prompt("Title this".into());
            assert!(prompt.ends_with("Title this"), "{}", flavor.driver());
            assert_eq!(prompt != "Title this", wraps, "{}", flavor.driver());
            if wraps {
                assert_eq!(
                    prompt,
                    "Use only the input below. Do not use tools, read or write files, run commands, or ask questions.\nReturn only the requested JSON object.\n\nTitle this"
                );
            }
        }
    }
    #[test]
    fn auth_modes_and_grok_completion() {
        let g = Grok::default();
        assert_eq!(
            g.auth_policy(),
            AuthPolicy::OnRequired {
                method_id: Some("cached_token".into())
            }
        );
        assert_eq!(
            Grok {
                has_api_key: true,
                ..Default::default()
            }
            .auth_policy(),
            AuthPolicy::OnRequired {
                method_id: Some("xai.api_key".into())
            }
        );
        assert_eq!(
            g.ext_notification(
                "_x.ai/session/prompt_complete",
                &json!({"sessionId":"s","promptId":"p1","stopReason":"cancelled"})
            ),
            vec![FlavorEvent::PromptComplete {
                session_id: "s".into(),
                prompt_id: Some("p1".into()),
                stop_reason: "cancelled".into()
            }]
        );
        let p = RuntimePolicy {
            runtime_mode: RuntimeMode::Auto,
            cwd: None,
            extra_roots: vec![],
        };
        assert_eq!(g.permission_disposition(&p, &json!({})), Disposition::Ask);
        assert_eq!(
            Fx::default().permission_disposition(&p, &json!({})),
            Disposition::Ask
        );
        let modes = ModeState {
            current_mode_id: "ask".into(),
            available: vec![("code".into(), "Code".into())],
        };
        assert_eq!(
            Fx::default()
                .session_mode_for(RuntimeMode::Auto, Some(&modes))
                .as_deref(),
            Some("code")
        );
    }
    #[test]
    fn antigravity_metadata_and_steering() {
        let a = Antigravity::default();
        assert_eq!(a.resume_method(), Some(ResumeMethod::Resume));
        assert!(a.restart_after_interrupt());
        assert_eq!(
            a.transcript_settlement(),
            Some(crate::flavor::TranscriptSettlementPolicy {
                settle_delay: std::time::Duration::from_secs(3),
                poll_interval: std::time::Duration::from_secs(10),
                ceiling: std::time::Duration::from_secs(30),
            })
        );
        let i = InitializeInfo {
            agent_version: Some("1.4.5".into()),
            ..Default::default()
        };
        assert_eq!(
            a.session_meta(&i, Some("hello")).unwrap()["antigravity"],
            json!({"disabledTools":["run_workflow","schedule"],"eagerMcpServers":["goat"],"systemPrompt":{"append":"hello"}})
        );
        assert!(!a.steers_with_prompt(&i));
        let i = InitializeInfo {
            agent_version: Some("v1.5.0".into()),
            ..Default::default()
        };
        assert!(a.steers_with_prompt(&i));
        assert!(!a.instructions_in_session_meta(&i));
    }
    #[test]
    fn launch_arguments_and_approval_scope() {
        use goat2_contracts::{ApprovalDecision, EngineConfig, ModelSelection};
        use goat2_engine_api::{McpEndpoint, SessionSpec};
        let instance = "grok".into();
        let mut spec = SessionSpec {
            host_generation: 0,
            process_generation: 0,
            ..SessionSpec::new(
                "t".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: instance,
                    model_selection: ModelSelection {
                        instance_id: "grok".into(),
                        model: "grok-build".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::ApprovalRequired,
                    cwd: "/tmp".into(),
                },
                McpEndpoint {
                    url: String::new(),
                    bearer_token: String::new(),
                },
            )
        };
        let g = Grok::default();
        assert_eq!(
            g.launch(&spec).unwrap().args,
            ["--permission-mode", "default", "agent", "stdio"]
        );
        spec.engine.runtime_mode = RuntimeMode::Auto;
        assert_eq!(
            g.launch(&spec).unwrap().args,
            ["--permission-mode", "auto", "agent", "stdio"]
        );
        spec.engine.runtime_mode = RuntimeMode::FullAccess;
        assert_eq!(
            g.launch(&spec).unwrap().args,
            ["agent", "--always-approve", "stdio"]
        );
        assert_eq!(Fx::default().launch(&spec).unwrap().args, ["acp"]);
        let choices=g.approval_options(&json!({"options":[{"kind":"allow_always","optionId":"persistent"},{"kind":"allow_once","optionId":"once"}]}));
        assert!(
            !choices
                .iter()
                .any(|x| x.decision == ApprovalDecision::AcceptForSession)
        );
        let choices = g.approval_options(
            &json!({"options":[{"kind":"allow_always","optionId":"allow-edits-session"}]}),
        );
        assert!(
            choices
                .iter()
                .any(|x| x.decision == ApprovalDecision::AcceptForSession)
        );
    }
}
