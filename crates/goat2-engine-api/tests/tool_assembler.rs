use std::collections::{BTreeMap, HashMap};

use goat2_engine_api::tool_assembler::{
    AssemblerConfig, DispatchJournal, InterruptReason, JournalDispatchStatus, JsonFieldKind,
    JsonFieldTypes, StreamingToolCallAssembler, ToolAssemblyError, ToolInputSchema,
    ToolInterruptState, ToolSchemaError,
};
use serde_json::json;

#[derive(Default)]
struct StubDispatchJournal {
    statuses: HashMap<String, JournalDispatchStatus>,
    default_status: Option<JournalDispatchStatus>,
}

impl StubDispatchJournal {
    fn with_default(status: JournalDispatchStatus) -> Self {
        Self {
            statuses: HashMap::new(),
            default_status: Some(status),
        }
    }

    fn set(&mut self, call_id: &str, status: JournalDispatchStatus) {
        self.statuses.insert(call_id.to_owned(), status);
    }
}

impl DispatchJournal for StubDispatchJournal {
    fn dispatch_status(&self, call_id: &str) -> JournalDispatchStatus {
        self.statuses
            .get(call_id)
            .copied()
            .or(self.default_status)
            .unwrap_or(JournalDispatchStatus::NotFound)
    }
}

#[test]
fn never_admits_or_dispatches_during_input_delta_and_admits_strictly_at_input_end() {
    let mut assembler = StreamingToolCallAssembler::default();
    let schema = ToolInputSchema::from_json_schema(&json!({
        "type": "object",
        "required": ["path", "line"],
        "properties": {
            "path": { "type": "string" },
            "line": { "type": "integer" },
            "note": { "type": ["string", "null"] }
        }
    }))
    .expect("valid schema");

    assembler
        .begin_call("call-1", "read_file", schema)
        .expect("begin_call");

    // Partial deltas: even a syntactically complete-looking prefix or chunk must never allow dispatch.
    assert_eq!(
        assembler.push_input_delta("call-1", r#"{"path":"src/lib.rs","#),
        Ok(21)
    );
    assert_eq!(
        assembler.mark_dispatched("call-1"),
        Err(ToolAssemblyError::NotYetAdmitted {
            call_id: "call-1".into(),
        })
    );
    assert_eq!(
        assembler.mark_completed("call-1"),
        Err(ToolAssemblyError::NotDispatched {
            call_id: "call-1".into(),
        })
    );

    // Split a multi-byte UTF-8 character ("한" = [0xED, 0x95, 0x9C]) across raw byte chunks.
    let prefix = br#""line":42,"note":""#;
    let utf8_char = "한".as_bytes();
    assert_eq!(utf8_char.len(), 3);
    assembler
        .push_input_delta_bytes("call-1", prefix)
        .expect("prefix bytes");
    assembler
        .push_input_delta_bytes("call-1", &utf8_char[..1])
        .expect("first utf8 byte");
    assembler
        .push_input_delta_bytes("call-1", &utf8_char[1..])
        .expect("remaining utf8 bytes");
    assembler
        .push_input_delta("call-1", r#""}"#)
        .expect("closing brace");

    // Only input_end (finish_input) validates and admits the tool call.
    let admitted = assembler.finish_input("call-1").expect("admitted");
    assert_eq!(admitted.call_id, "call-1");
    assert_eq!(admitted.tool_name, "read_file");
    assert_eq!(
        admitted.arguments,
        json!({"path": "src/lib.rs", "line": 42, "note": "한"})
    );

    // Duplicate finish_input is rejected.
    assert_eq!(
        assembler.finish_input("call-1"),
        Err(ToolAssemblyError::AlreadyAdmitted {
            call_id: "call-1".into(),
        })
    );

    // Now dispatch and completion succeed in order.
    assembler.mark_dispatched("call-1").expect("dispatched");
    assert_eq!(
        assembler.mark_dispatched("call-1"),
        Err(ToolAssemblyError::AlreadyDispatched {
            call_id: "call-1".into(),
        })
    );
    assembler.mark_completed("call-1").expect("completed");

    // Completed call is tombstoned: cannot be replayed or re-admitted.
    assert_eq!(
        assembler.begin_call("call-1", "read_file", ToolInputSchema::any_object()),
        Err(ToolAssemblyError::DuplicateCallId {
            call_id: "call-1".into(),
        })
    );
    assert!(
        assembler
            .interrupt(
                InterruptReason::TransportDrop,
                &StubDispatchJournal::with_default(JournalDispatchStatus::ProvenNotDispatched),
            )
            .is_empty()
    );
}

#[test]
fn rejects_invalid_json_missing_required_fields_and_type_mismatches_at_input_end() {
    let mut assembler = StreamingToolCallAssembler::default();

    // 1. Invalid JSON: error must never leak raw secret payload.
    assembler
        .begin_call("bad-json", "http_call", ToolInputSchema::any_object())
        .expect("begin");
    assembler
        .push_input_delta("bad-json", r#"{"token":"sk-live-secret-99999""#)
        .expect("delta");
    let err = assembler
        .finish_input("bad-json")
        .expect_err("truncated JSON must fail");
    assert!(matches!(err, ToolAssemblyError::InvalidJson { .. }));
    let rendered = format!("{err} | {err:?}");
    assert!(
        !rendered.contains("sk-live-secret-99999"),
        "error must not leak buffered payload: {rendered}"
    );
    // Rejected call is tombstoned and never dispatchable.
    assert_eq!(
        assembler.mark_dispatched("bad-json"),
        Err(ToolAssemblyError::AlreadyRejected {
            call_id: "bad-json".into(),
        })
    );

    // 2. Missing required fields.
    let schema = ToolInputSchema::object_with_required(["path", "content"]);
    assembler
        .begin_call("missing-req", "write_file", schema)
        .expect("begin");
    assembler
        .push_input_delta("missing-req", r#"{"path":"a.txt"}"#)
        .expect("delta");
    assert_eq!(
        assembler.finish_input("missing-req"),
        Err(ToolAssemblyError::MissingRequiredFields {
            call_id: "missing-req".into(),
            missing: vec!["content".into()],
        })
    );

    // 3. Field type mismatch (float for integer).
    let mut field_types = BTreeMap::new();
    field_types.insert(
        "count".to_owned(),
        JsonFieldTypes::single(JsonFieldKind::Integer),
    );
    let typed_schema = ToolInputSchema {
        require_object: true,
        required_fields: vec!["count".into()],
        field_types,
    };
    assembler
        .begin_call("bad-type", "repeat", typed_schema)
        .expect("begin");
    assembler
        .push_input_delta("bad-type", r#"{"count":3.5}"#)
        .expect("delta");
    assert!(matches!(
        assembler.finish_input("bad-type"),
        Err(ToolAssemblyError::FieldTypeMismatch { ref call_id, ref field, .. })
            if call_id == "bad-type" && field == "count"
    ));

    // 4. Empty buffer becomes {} for 0-arg tools, but whitespace-only fails strictly.
    assembler
        .begin_call("zero-arg", "git_status", ToolInputSchema::any_object())
        .expect("begin");
    let zero = assembler.finish_input("zero-arg").expect("empty -> {}");
    assert_eq!(zero.arguments, json!({}));

    assembler
        .begin_call("ws-only", "git_status", ToolInputSchema::any_object())
        .expect("begin");
    assembler
        .push_input_delta("ws-only", "   ")
        .expect("whitespace delta");
    assert!(matches!(
        assembler.finish_input("ws-only"),
        Err(ToolAssemblyError::InvalidJson { .. })
    ));
}

#[test]
fn two_way_interruption_triage_is_exact_and_fail_closed() {
    let mut assembler = StreamingToolCallAssembler::default();

    // call-a: still buffering (before input_end) -> NotExecuted
    assembler
        .begin_call("call-a", "bash", ToolInputSchema::any_object())
        .expect("begin a");
    assembler
        .push_input_delta("call-a", r#"{"cmd":"rm -rf"#)
        .expect("delta a");

    // call-b: admitted, journal proves NOT dispatched -> NotExecuted
    assembler
        .begin_call("call-b", "bash", ToolInputSchema::any_object())
        .expect("begin b");
    assembler
        .push_input_delta("call-b", r#"{"cmd":"ls"}"#)
        .expect("delta b");
    assembler.finish_input("call-b").expect("admit b");

    // call-c: admitted, journal returns Unknown -> fail closed UnknownExecutionState
    assembler
        .begin_call("call-c", "bash", ToolInputSchema::any_object())
        .expect("begin c");
    assembler
        .push_input_delta("call-c", r#"{"cmd":"deploy"}"#)
        .expect("delta c");
    assembler.finish_input("call-c").expect("admit c");

    // call-d: dispatched (already sent to tool host) -> ALWAYS UnknownExecutionState
    // even if journal erroneously claims ProvenNotDispatched!
    assembler
        .begin_call("call-d", "bash", ToolInputSchema::any_object())
        .expect("begin d");
    assembler
        .push_input_delta("call-d", r#"{"cmd":"migrate"}"#)
        .expect("delta d");
    assembler.finish_input("call-d").expect("admit d");
    assembler.mark_dispatched("call-d").expect("dispatch d");

    // call-e: buffering, but journal says Dispatched -> defense-in-depth fail closed
    assembler
        .begin_call("call-e", "bash", ToolInputSchema::any_object())
        .expect("begin e");

    // call-f: admitted, journal says Completed -> fail closed (never auto-retry)
    assembler
        .begin_call("call-f", "bash", ToolInputSchema::any_object())
        .expect("begin f");
    assembler.finish_input("call-f").expect("admit f");

    // call-g: buffering, but journal is Unavailable (read error) -> fail closed
    assembler
        .begin_call("call-g", "bash", ToolInputSchema::any_object())
        .expect("begin g");

    // call-h: admitted, journal is Unavailable -> fail closed
    assembler
        .begin_call("call-h", "bash", ToolInputSchema::any_object())
        .expect("begin h");
    assembler.finish_input("call-h").expect("admit h");

    // call-i: admitted, journal records a dispatch the assembler never saw -> fail closed
    assembler
        .begin_call("call-i", "bash", ToolInputSchema::any_object())
        .expect("begin i");
    assembler.finish_input("call-i").expect("admit i");

    let mut journal = StubDispatchJournal::with_default(JournalDispatchStatus::NotFound);
    journal.set("call-a", JournalDispatchStatus::NotFound);
    journal.set("call-b", JournalDispatchStatus::ProvenNotDispatched);
    journal.set("call-c", JournalDispatchStatus::NotFound);
    journal.set("call-d", JournalDispatchStatus::ProvenNotDispatched);
    journal.set("call-e", JournalDispatchStatus::Dispatched);
    journal.set("call-f", JournalDispatchStatus::Completed);
    journal.set("call-g", JournalDispatchStatus::Unavailable);
    journal.set("call-h", JournalDispatchStatus::Unavailable);
    journal.set("call-i", JournalDispatchStatus::Dispatched);

    let triaged = assembler.interrupt(InterruptReason::ProcessCrash, &journal);
    let pairs: Vec<(&str, ToolInterruptState, bool)> = triaged
        .iter()
        .map(|item| (item.call_id.as_str(), item.state, item.can_auto_retry()))
        .collect();

    assert_eq!(
        pairs,
        vec![
            ("call-a", ToolInterruptState::NotExecuted, true),
            ("call-b", ToolInterruptState::NotExecuted, true),
            ("call-c", ToolInterruptState::UnknownExecutionState, false),
            ("call-d", ToolInterruptState::UnknownExecutionState, false),
            ("call-e", ToolInterruptState::UnknownExecutionState, false),
            ("call-f", ToolInterruptState::UnknownExecutionState, false),
            ("call-g", ToolInterruptState::UnknownExecutionState, false),
            ("call-h", ToolInterruptState::UnknownExecutionState, false),
            ("call-i", ToolInterruptState::UnknownExecutionState, false),
        ]
    );
    assert!(triaged[2].state.requires_confirmation_or_reobservation());
    assert!(!triaged[0].state.requires_confirmation_or_reobservation());

    // After interrupt, the assembler latches interrupted and rejects late frames until reset().
    assert_eq!(
        assembler.mark_dispatched("call-b"),
        Err(ToolAssemblyError::Interrupted {
            reason: InterruptReason::ProcessCrash,
        })
    );
    assert_eq!(
        assembler.begin_call("call-late", "bash", ToolInputSchema::any_object()),
        Err(ToolAssemblyError::Interrupted {
            reason: InterruptReason::ProcessCrash,
        })
    );
}

#[test]
fn enforces_buffer_cap_in_flight_cap_schema_fail_closed_and_redacts_debug() {
    let mut assembler = StreamingToolCallAssembler::new(AssemblerConfig {
        max_buffered_bytes_per_call: 16,
        max_total_buffered_bytes: 24,
        max_in_flight_calls: 2,
        max_remembered_calls: 4,
        allow_empty_as_empty_object: true,
    });

    // Reject empty/whitespace call_id and tool_name.
    assert!(matches!(
        assembler.begin_call("  ", "bash", ToolInputSchema::any_object()),
        Err(ToolAssemblyError::InvalidIdentifier { .. })
    ));
    assert!(matches!(
        assembler.begin_call("c1", "", ToolInputSchema::any_object()),
        Err(ToolAssemblyError::InvalidIdentifier { .. })
    ));
    // Ids are capped so one oversized id cannot bypass the buffer limits.
    assert!(matches!(
        assembler.begin_call("c".repeat(4096), "bash", ToolInputSchema::any_object()),
        Err(ToolAssemblyError::InvalidIdentifier { field: "call_id" })
    ));
    assert!(matches!(
        assembler.begin_call("c1", "t".repeat(4096), ToolInputSchema::any_object()),
        Err(ToolAssemblyError::InvalidIdentifier { field: "tool_name" })
    ));

    // Schema fail-closed on boolean false and malformed required.
    assert!(matches!(
        ToolInputSchema::from_json_schema(&json!(false)),
        Err(ToolSchemaError::RejectedSchema)
    ));
    assert!(matches!(
        ToolInputSchema::from_json_schema(&json!({"type": "object", "required": [123]})),
        Err(ToolSchemaError::InvalidSchema(_))
    ));
    // Tool arguments must be an object even when the schema root allows anything else.
    assert!(
        ToolInputSchema::from_json_schema(&json!(true))
            .expect("true schema")
            .require_object
    );
    assert!(
        ToolInputSchema::from_json_schema(&json!({"type": ["object", "null"]}))
            .expect("nullable root")
            .require_object
    );

    // Buffer overflow tombstones the call and prevents admission.
    assembler
        .begin_call("c1", "bash", ToolInputSchema::any_object())
        .expect("begin c1");
    assert!(matches!(
        assembler.push_input_delta("c1", "0123456789abcdefX"),
        Err(ToolAssemblyError::BufferLimitExceeded { .. })
    ));
    assert_eq!(
        assembler.finish_input("c1"),
        Err(ToolAssemblyError::AlreadyRejected {
            call_id: "c1".into(),
        })
    );

    // Secret-redacted Debug output for AdmittedToolCall & Assembler.
    assembler
        .begin_call("c2", "secret_tool", ToolInputSchema::any_object())
        .expect("begin c2");
    assembler
        .push_input_delta("c2", r#"{"k":"sk-123"}"#)
        .expect("delta c2");
    let assembler_dbg = format!("{assembler:?}");
    assert!(!assembler_dbg.contains("sk-123"), "{assembler_dbg}");

    let admitted = assembler.finish_input("c2").expect("admit c2");
    let admitted_dbg = format!("{admitted:?}");
    assert!(!admitted_dbg.contains("sk-123"), "{admitted_dbg}");
}

#[test]
fn enforces_aggregate_buffer_cap_invalid_utf8_trailing_garbage_and_reset() {
    let mut assembler = StreamingToolCallAssembler::new(AssemblerConfig {
        max_buffered_bytes_per_call: 20,
        max_total_buffered_bytes: 24,
        max_in_flight_calls: 2,
        max_remembered_calls: 4,
        allow_empty_as_empty_object: true,
    });

    // Nullable property + forbidden boolean-false property schema.
    let schema = ToolInputSchema::from_json_schema(&json!({
        "type": "object",
        "properties": {
            "note": { "type": ["string", "null"] },
            "forbidden": false
        }
    }))
    .expect("schema");

    assembler
        .begin_call("c1", "tool", schema.clone())
        .expect("begin c1");
    assembler
        .push_input_delta("c1", r#"{"note":null}"#)
        .expect("13 bytes");
    assert_eq!(assembler.total_buffered_bytes(), 13);

    // Second call pushing 12 bytes would exceed aggregate cap (13 + 12 = 25 > 24).
    assembler
        .begin_call("c2", "tool", schema.clone())
        .expect("begin c2");
    assert_eq!(
        assembler.push_input_delta("c2", r#"{"note":"ab"}"#),
        Err(ToolAssemblyError::TotalBufferLimitExceeded { limit: 24 })
    );
    // c1 is still intact and its buffer accounting stayed accurate.
    assert_eq!(assembler.total_buffered_bytes(), 13);

    // c1 finishes and frees its buffered bytes.
    let c1 = assembler.finish_input("c1").expect("admit c1");
    assert_eq!(c1.arguments, json!({"note": null}));
    assert_eq!(assembler.total_buffered_bytes(), 0);

    // Duplicate finish_input on admitted c1 must NOT remove c1 from active/interrupt triage!
    assert_eq!(
        assembler.finish_input("c1"),
        Err(ToolAssemblyError::AlreadyAdmitted {
            call_id: "c1".into(),
        })
    );
    assert_eq!(assembler.active_len(), 1);

    // Forbidden property rejected at input_end.
    assembler
        .begin_call("c3", "tool", schema)
        .expect("begin c3");
    assembler
        .push_input_delta("c3", r#"{"forbidden":1}"#)
        .expect("delta c3");
    assert!(matches!(
        assembler.finish_input("c3"),
        Err(ToolAssemblyError::FieldTypeMismatch { ref field, .. }) if field == "forbidden"
    ));

    // Trailing garbage and invalid UTF-8 rejected cleanly at input_end.
    assembler
        .begin_call("c4", "tool", ToolInputSchema::any_object())
        .expect("begin c4");
    assembler
        .push_input_delta_bytes("c4", &[b'{', b'"', 0xFF, b'"', b':', b'1', b'}'])
        .expect("invalid utf8 bytes buffered");
    assert!(matches!(
        assembler.finish_input("c4"),
        Err(ToolAssemblyError::InvalidJson { .. })
    ));

    // A long turn never wedges: settled ids roll through the replay window (4) and new calls
    // keep being accepted. After c5 and c6 settle, c2 (the oldest) is forgotten, c3 is not.
    for id in ["c5", "c6"] {
        assembler
            .begin_call(id, "tool", ToolInputSchema::any_object())
            .expect("begin past the window");
        assembler.finish_input(id).expect("admit");
        assembler.mark_dispatched(id).expect("dispatch");
        assembler.mark_completed(id).expect("complete");
    }
    assert_eq!(
        assembler.begin_call("c3", "tool", ToolInputSchema::any_object()),
        Err(ToolAssemblyError::DuplicateCallId {
            call_id: "c3".into(),
        })
    );
    assert_eq!(
        assembler.finish_input("c2"),
        Err(ToolAssemblyError::UnknownCall {
            call_id: "c2".into(),
        })
    );

    // Interrupt drains c1 (still present after duplicate finish_input!) and latches interrupted.
    let triaged = assembler.interrupt(
        InterruptReason::UserCancel,
        &StubDispatchJournal::with_default(JournalDispatchStatus::ProvenNotDispatched),
    );
    assert_eq!(triaged.len(), 1);
    assert_eq!(triaged[0].call_id, "c1");
    assert_eq!(triaged[0].state, ToolInterruptState::NotExecuted);
    // Proven not executed, but the user stopped it: never retried automatically.
    assert!(!triaged[0].can_auto_retry());
    assert_eq!(
        assembler.interrupted_reason(),
        Some(InterruptReason::UserCancel)
    );

    // Explicit reset clears the latch so the stream can continue.
    assembler.reset().expect("reset after triage");
    assert_eq!(assembler.interrupted_reason(), None);
    assembler
        .begin_call("c-next", "tool", ToolInputSchema::any_object())
        .expect("begin after reset");
    assembler
        .push_input_delta("c-next", r#"{"a":1} trailing"#)
        .expect("delta");
    assert!(matches!(
        assembler.finish_input("c-next"),
        Err(ToolAssemblyError::InvalidJson { .. })
    ));
}

#[test]
fn dispatched_call_replayed_after_interrupt_and_reset_is_refused() {
    let mut assembler = StreamingToolCallAssembler::default();
    assembler
        .begin_call("call-x", "bash", ToolInputSchema::any_object())
        .expect("begin x");
    assembler
        .push_input_delta("call-x", r#"{"cmd":"deploy"}"#)
        .expect("delta x");
    assembler.finish_input("call-x").expect("admit x");
    assembler.mark_dispatched("call-x").expect("dispatch x");

    // A reset cannot silently drop an unsettled (dispatched) call.
    assert_eq!(
        assembler.reset(),
        Err(ToolAssemblyError::UnsettledCalls { count: 1 })
    );

    let triaged = assembler.interrupt(
        InterruptReason::TransportDrop,
        &StubDispatchJournal::with_default(JournalDispatchStatus::NotFound),
    );
    assert_eq!(triaged.len(), 1);
    assert_eq!(triaged[0].state, ToolInterruptState::UnknownExecutionState);

    // The host resets to keep the stream going after reconnect.
    assembler.reset().expect("reset after triage");

    // The provider replays call-x: it must never be admitted (and run) a second time.
    assert_eq!(
        assembler.begin_call("call-x", "bash", ToolInputSchema::any_object()),
        Err(ToolAssemblyError::DuplicateCallId {
            call_id: "call-x".into(),
        })
    );
    // New calls on the resumed stream are still accepted.
    assembler
        .begin_call("call-y", "bash", ToolInputSchema::any_object())
        .expect("fresh call after reset");
}
