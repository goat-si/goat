use super::*;
use crate::{echo_loop_failure, policy_refusal_failure, policy_refusal_message};

fn refusal_failure() -> ProviderFailure {
    policy_refusal_failure(policy_refusal_message("Pi"))
}

fn entry(id: &str, turn: &str, kind: ContextEntryKind) -> ContextEntry {
    ContextEntry {
        entry_id: id.to_owned(),
        turn_id: turn.to_owned(),
        kind,
    }
}

#[test]
fn recovery_is_strictly_opt_in_and_rejects_non_policy_failures() {
    let entries = vec![
        entry(
            "e1",
            "t1",
            ContextEntryKind::UserPrompt {
                input_id: "in-1".into(),
                text: "blocked prompt".into(),
            },
        ),
        entry(
            "e2",
            "t1",
            ContextEntryKind::AssistantReply {
                text: String::new(),
                refused: true,
            },
        ),
    ];

    let mut disabled = PolicyRefusalRecoverySession::default();
    assert!(!disabled.config().enabled);
    assert_eq!(
        disabled.stage_recovery(&entries, "t1", &refusal_failure()),
        Err(RefusalRecoveryError::OptInRequired)
    );
    assert_eq!(disabled.stage(), &RefusalRecoveryStage::Idle);

    let mut enabled = PolicyRefusalRecoverySession::new(PolicyRefusalRecoveryConfig::opt_in());
    assert_eq!(
        enabled.stage_recovery(&entries, "t1", &echo_loop_failure("Pi")),
        Err(RefusalRecoveryError::NotPolicyRefusal)
    );
    assert_eq!(enabled.stage(), &RefusalRecoveryStage::Idle);
}

#[test]
fn strips_only_refused_turn_and_preserves_prior_turns_and_executed_tool_receipts() {
    let entries = vec![
        entry(
            "t1-u",
            "t1",
            ContextEntryKind::UserPrompt {
                input_id: "in-1".into(),
                text: "inspect workspace".into(),
            },
        ),
        entry(
            "t1-tc",
            "t1",
            ContextEntryKind::ToolCall {
                call_id: "call-1".into(),
                tool_name: "read_file".into(),
                disposition: ToolExecutionDisposition::Executed,
            },
        ),
        entry(
            "t1-tr",
            "t1",
            ContextEntryKind::ToolResult {
                call_id: "call-1".into(),
                tool_name: "read_file".into(),
                succeeded: true,
                summary: "read Cargo.toml".into(),
            },
        ),
        entry(
            "t1-a",
            "t1",
            ContextEntryKind::AssistantReply {
                text: "Workspace looks healthy.".into(),
                refused: false,
            },
        ),
        entry(
            "t2-u",
            "t2",
            ContextEntryKind::UserPrompt {
                input_id: "in-2".into(),
                text: "apply migration and summarize".into(),
            },
        ),
        entry(
            "t2-commentary",
            "t2",
            ContextEntryKind::AssistantReply {
                text: "Applying migration now.".into(),
                refused: false,
            },
        ),
        entry(
            "t2-tc-ran",
            "t2",
            ContextEntryKind::ToolCall {
                call_id: "call-write".into(),
                tool_name: "write_file".into(),
                disposition: ToolExecutionDisposition::Executed,
            },
        ),
        entry(
            "t2-tr-ran",
            "t2",
            ContextEntryKind::ToolResult {
                call_id: "call-write".into(),
                tool_name: "write_file".into(),
                succeeded: true,
                summary: "updated schema.sql".into(),
            },
        ),
        entry(
            "t2-tc-dispatched",
            "t2",
            ContextEntryKind::ToolCall {
                call_id: "call-deploy".into(),
                tool_name: "run_command".into(),
                disposition: ToolExecutionDisposition::DispatchedUnknown,
            },
        ),
        entry(
            "t2-tc-unrun",
            "t2",
            ContextEntryKind::ToolCall {
                call_id: "call-unrun".into(),
                tool_name: "notify".into(),
                disposition: ToolExecutionDisposition::NotExecuted,
            },
        ),
        entry(
            "t2-a",
            "t2",
            ContextEntryKind::AssistantReply {
                text: "partial text before refusal".into(),
                refused: true,
            },
        ),
    ];

    let mut session = PolicyRefusalRecoverySession::new(PolicyRefusalRecoveryConfig::opt_in());
    let staged = session
        .stage_recovery(&entries, "t2", &refusal_failure())
        .expect("opt-in recovery stages cleanly");

    // Only t2 prompt, unexecuted tool call, and refused assistant reply are stripped; non-refused
    // commentary and all prior turn entries stay intact.
    assert_eq!(
        staged.stripped_entry_ids,
        vec!["t2-u", "t2-tc-unrun", "t2-a"]
    );
    assert_eq!(&staged.recovered_entries[..4], &entries[..4]);
    assert_eq!(staged.recovered_entries[4].entry_id, "t2-commentary");
    assert_eq!(staged.recovered_entries.len(), 7);
    assert!(matches!(
        &staged.recovered_entries[5].kind,
        ContextEntryKind::ExecutedToolReceiptNote(r)
            if r.call_id == "call-write"
                && r.disposition == ToolExecutionDisposition::Executed
                && r.succeeded
                && r.summary == "updated schema.sql"
    ));
    assert!(matches!(
        &staged.recovered_entries[6].kind,
        ContextEntryKind::ExecutedToolReceiptNote(r)
            if r.call_id == "call-deploy"
                && r.disposition == ToolExecutionDisposition::DispatchedUnknown
                && !r.succeeded
    ));
    assert!(staged.non_rerun_call_ids.contains("call-1"));
    assert!(staged.non_rerun_call_ids.contains("call-write"));
    assert!(staged.non_rerun_call_ids.contains("call-deploy"));
    assert!(!staged.non_rerun_call_ids.contains("call-unrun"));
    assert_eq!(session.recoveries_used(), 0);
    assert!(session.may_execute_tool_call("call-write"));

    assert_eq!(
        session.stage_recovery(&entries, "t2", &refusal_failure()),
        Err(RefusalRecoveryError::AlreadyStaged)
    );

    let committed = session.commit().expect("commit succeeds");
    assert_eq!(committed.refused_turn_id, "t2");
    assert_eq!(committed.recoveries_used, 1);
    assert_eq!(session.recoveries_used(), 1);
    assert!(!session.may_execute_tool_call("call-1"));
    assert!(!session.may_execute_tool_call("call-write"));
    assert!(!session.may_execute_tool_call("call-deploy"));
    assert!(session.may_execute_tool_call("call-unrun"));

    let note = render_preserved_tool_receipts_note(&committed.preserved_tool_receipts)
        .expect("note rendered");
    assert!(note.contains("do not re-run"));
    assert!(note.contains("call-write"));
    assert!(note.contains("updated schema.sql"));
    assert!(note.contains("dispatched_unknown_state"));
}

#[test]
fn preserves_cross_turn_tool_result_pairs_and_guards_standalone_prior_results() {
    let entries = vec![
        // Standalone prior ToolResult (e.g. after earlier compaction) must still be guarded.
        entry(
            "t0-tr",
            "t0",
            ContextEntryKind::ToolResult {
                call_id: "call-prior-standalone".into(),
                tool_name: "migrate".into(),
                succeeded: true,
                summary: "migrated v1".into(),
            },
        ),
        // Prior turn ToolCall whose ToolResult arrives during refused turn t2.
        entry(
            "t1-tc",
            "t1",
            ContextEntryKind::ToolCall {
                call_id: "call-cross-turn".into(),
                tool_name: "build".into(),
                disposition: ToolExecutionDisposition::DispatchedUnknown,
            },
        ),
        entry(
            "t2-u",
            "t2",
            ContextEntryKind::UserPrompt {
                input_id: "in-2".into(),
                text: "refused follow-up".into(),
            },
        ),
        entry(
            "t2-tr-cross",
            "t2",
            ContextEntryKind::ToolResult {
                call_id: "call-cross-turn".into(),
                tool_name: "build".into(),
                succeeded: true,
                summary: "build passed".into(),
            },
        ),
        entry(
            "t2-a",
            "t2",
            ContextEntryKind::AssistantReply {
                text: String::new(),
                refused: true,
            },
        ),
    ];

    let mut session = PolicyRefusalRecoverySession::new(PolicyRefusalRecoveryConfig::opt_in());
    let staged = session
        .stage_recovery(&entries, "t2", &refusal_failure())
        .expect("stage");

    assert_eq!(staged.stripped_entry_ids, vec!["t2-u", "t2-a"]);
    // Cross-turn ToolResult stays verbatim so t1's ToolCall is never left dangling.
    assert!(staged
        .recovered_entries
        .iter()
        .any(|e| e.entry_id == "t2-tr-cross"
            && matches!(&e.kind, ContextEntryKind::ToolResult { call_id, .. } if call_id == "call-cross-turn")));
    let committed = session.commit().expect("commit");
    assert!(!session.may_execute_tool_call("call-prior-standalone"));
    assert!(!session.may_execute_tool_call("call-cross-turn"));
    assert_eq!(committed.preserved_tool_receipts.len(), 2);

    // Refused turn's ToolCall whose ToolResult arrives in a later non-refused turn leaves no
    // orphan ToolResult in the later turn.
    let late_entries = vec![
        entry(
            "t2-u",
            "t2",
            ContextEntryKind::UserPrompt {
                input_id: "in-2".into(),
                text: "refused".into(),
            },
        ),
        entry(
            "t2-tc-late",
            "t2",
            ContextEntryKind::ToolCall {
                call_id: "call-late".into(),
                tool_name: "deploy".into(),
                disposition: ToolExecutionDisposition::DispatchedUnknown,
            },
        ),
        entry(
            "t3-tr-late",
            "t3",
            ContextEntryKind::ToolResult {
                call_id: "call-late".into(),
                tool_name: "deploy".into(),
                succeeded: true,
                summary: "deployed".into(),
            },
        ),
    ];
    let mut s2 = PolicyRefusalRecoverySession::new(PolicyRefusalRecoveryConfig::opt_in());
    let plan2 = s2
        .stage_recovery(&late_entries, "t2", &refusal_failure())
        .expect("stage late result");
    assert!(plan2.stripped_entry_ids.contains(&"t3-tr-late".to_owned()));
    assert!(!plan2
        .recovered_entries
        .iter()
        .any(|e| matches!(&e.kind, ContextEntryKind::ToolResult { call_id, .. } if call_id == "call-late")));
    assert!(plan2.recovered_entries.iter().any(|e| matches!(
        &e.kind,
        ContextEntryKind::ExecutedToolReceiptNote(r) if r.call_id == "call-late" && r.succeeded && r.summary == "deployed"
    )));
}

#[test]
fn rollback_leaves_budget_and_guards_untouched_and_budget_bounds_recoveries() {
    let entries = vec![
        entry(
            "t1-u",
            "t1",
            ContextEntryKind::UserPrompt {
                input_id: "in-1".into(),
                text: "ok".into(),
            },
        ),
        entry(
            "t2-u",
            "t2",
            ContextEntryKind::UserPrompt {
                input_id: "in-2".into(),
                text: "refused".into(),
            },
        ),
        entry(
            "t2-tc",
            "t2",
            ContextEntryKind::ToolCall {
                call_id: "call-side-effect".into(),
                tool_name: "bash".into(),
                disposition: ToolExecutionDisposition::Executed,
            },
        ),
    ];

    let mut session = PolicyRefusalRecoverySession::new(PolicyRefusalRecoveryConfig {
        enabled: true,
        max_recoveries_per_session: 1,
    });

    assert_eq!(session.rollback(), Err(RefusalRecoveryError::NothingStaged));
    assert_eq!(session.commit(), Err(RefusalRecoveryError::NothingStaged));

    session
        .stage_recovery(&entries, "t2", &refusal_failure())
        .expect("stage");
    session.rollback().expect("rollback");
    assert_eq!(
        session.stage(),
        &RefusalRecoveryStage::RolledBack {
            turn_id: "t2".into()
        }
    );
    assert_eq!(session.recoveries_used(), 0);
    assert!(session.may_execute_tool_call("call-side-effect"));

    session
        .stage_recovery(&entries, "t2", &refusal_failure())
        .expect("re-stage");
    let committed = session.commit().expect("commit");
    assert_eq!(committed.recoveries_used, 1);
    assert!(!session.may_execute_tool_call("call-side-effect"));

    assert_eq!(
        session.stage_recovery(&entries, "t1", &refusal_failure()),
        Err(RefusalRecoveryError::BudgetExhausted)
    );
}

#[test]
fn missing_refused_turn_fails_closed() {
    let entries = vec![entry(
        "t1-u",
        "t1",
        ContextEntryKind::UserPrompt {
            input_id: "in-1".into(),
            text: "hello".into(),
        },
    )];
    let mut session = PolicyRefusalRecoverySession::new(PolicyRefusalRecoveryConfig::opt_in());
    assert_eq!(
        session.stage_recovery(&entries, "t-missing", &refusal_failure()),
        Err(RefusalRecoveryError::TurnNotFound {
            turn_id: "t-missing".into()
        })
    );
}
