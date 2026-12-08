use super::*;

#[test]
fn claude_subagent_trace_captures_model_steps_duration_and_redacts() {
    let mut trace = SubagentTrace::new(
        1_795_953_000_000,
        sanitize_subagent_name("claude-sonnet-4-5", 200),
        Some("Audit secret-token-xyz"),
    );
    trace.push_step(SubagentTraceStep {
        kind: goat2_contracts::SubagentStepKind::Model,
        at_ms: 1_795_953_002_000,
        model: Some("claude-sonnet-4-5".into()),
        text: Some("Inspecting files".into()),
        tools: vec!["Read".into()],
        error: false,
    });
    trace.push_step(SubagentTraceStep {
        kind: goat2_contracts::SubagentStepKind::ToolOutput,
        at_ms: 1_795_953_004_000,
        model: None,
        text: Some("saw secret-token-xyz".into()),
        tools: Vec::new(),
        error: false,
    });
    trace.result = Some("Finished with secret-token-xyz".into());

    let detail = trace.to_detail(&|s| s.replace("secret-token-xyz", "[REDACTED]"));
    assert_eq!(detail.model.as_deref(), Some("claude-sonnet-4-5"));
    assert_eq!(detail.duration_ms, Some(4_000));
    assert_eq!(detail.result.as_deref(), Some("Finished with [REDACTED]"));
    assert_eq!(detail.activity.steps.len(), 3);
    assert!(
        detail.activity.steps[0]
            .text
            .as_deref()
            .unwrap()
            .contains("[REDACTED]")
    );
    assert!(
        detail.activity.steps[2]
            .text
            .as_deref()
            .unwrap()
            .contains("[REDACTED]")
    );
}
