//! Focused permanent regression tests for compaction failure taxonomy, gateway HTTP 500 Context
//! Full vs TPM exclusion, accepted-model extraction, pre-`/compact` snapshot invalidation,
//! handoff/image deferral FSM, and Gemini 4 wire folding.

use goat2_contracts::{ChatAttachment, ChatAttachmentType, InputId, TurnItemBody, TurnItemStatus};
use goat2_engine_api::{EngineEvent, EngineInput, EngineInputKind, TurnOutcome};
use serde_json::json;

use super::compaction_taxonomy::{
    AUTO_COMPACT_EXHAUSTED_MESSAGE, GatewayContextFull, classify_gateway_context_full,
    extract_accepted_models,
};
use super::handoff_deferral::{
    DeferredPromptContext, is_ordinary_user_prompt, is_slash_command_inputs,
};
use super::*;
use crate::gemini_wire::{
    fold_trailing_user_text_in_blocks, fold_trailing_user_text_in_messages, is_gemini_4_model,
};

fn mk_input(text: &str, attachments: Vec<ChatAttachment>) -> EngineInput {
    EngineInput {
        kind: EngineInputKind::Prompt,
        input_id: InputId::from("in_1"),
        text: text.to_owned(),
        authored_text: Some(text.to_owned()),
        authored_range: Some(0..text.len()),
        source_range: None,
        native_skills: None,
        attachments,
    }
}

fn mk_image(id: &str, name: &str) -> ChatAttachment {
    ChatAttachment {
        id: id.to_owned(),
        kind: ChatAttachmentType::Image,
        name: name.to_owned(),
        mime_type: "image/png".to_owned(),
        size_bytes: 128,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    }
}

#[test]
fn failed_auto_compaction_result_frames_surface_explicitly_without_silent_loop() {
    for frame in [
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "terminal_reason": "auto_compaction_failed",
            "result": ""
        }),
        json!({
            "type": "result",
            "subtype": "error_during_compaction",
            "is_error": true,
            "errors": ["compaction could not shrink context"]
        }),
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "result": "Auto-compaction failed: prompt is too long"
        }),
    ] {
        let outcome = results::result_outcome(&frame, false, false, false);
        assert_eq!(
            outcome,
            TurnOutcome::Failed {
                reason: AUTO_COMPACT_EXHAUSTED_MESSAGE.to_owned(),
            },
            "{frame:?}"
        );
    }

    // Failed system compaction frame followed by an empty success result must fail explicitly
    // with context exhaustion and never trigger an empty-reply follow-up loop.
    let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
    let mut state = inner.state.lock().unwrap();
    state.lifecycle = Lifecycle::Reported;
    let mut turn = Turn::new("turn-compact-fail".into(), Some(840_000), Some("p1".into()), None);
    turn.prompt_started = true;
    turn.empty.plain_prompt = true;
    state.turn = Some(turn);

    inner.on_message(
        &mut state,
        &json!({
            "type": "system",
            "subtype": "compact_boundary",
            "uuid": "cb-fail-1",
            "status": "failed",
            "compact_metadata": { "pre_tokens": 980_000, "failed": true, "error": "context exhausted" }
        }),
    );
    inner.on_message(
        &mut state,
        &json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": ""
        }),
    );
    assert!(
        state.turn.is_none(),
        "turn must settle immediately rather than looping on empty reply"
    );
    let events = tool_redaction_tests::drain_events(&mut rx);
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::ItemCompleted { item, .. }
            if item.status == TurnItemStatus::Failed
                && matches!(item.body, TurnItemBody::Compaction { .. })
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { reason },
            ..
        } if reason == AUTO_COMPACT_EXHAUSTED_MESSAGE
    )));
}

#[test]
fn gateway_http_500_context_full_classifies_overflow_and_strictly_excludes_tpm_rate_limits() {
    // Positive cases: HTTP 500 gateway context limit errors.
    assert_eq!(
        classify_gateway_context_full(
            Some(500),
            &["Gateway error: input token limit is 1,000,000 tokens"]
        ),
        Some(GatewayContextFull {
            token_limit: Some(1_000_000)
        })
    );
    assert_eq!(
        classify_gateway_context_full(Some(500), &["API Error: 500 Input exceeds the context limit"]),
        Some(GatewayContextFull { token_limit: None })
    );

    let result_500 = json!({
        "type": "result",
        "subtype": "success",
        "is_error": true,
        "api_error_status": 500,
        "result": "Upstream gateway error: input token limit is 200000"
    });
    let outcome = results::result_outcome(&result_500, false, false, false);
    assert!(
        matches!(&outcome, TurnOutcome::Failed { reason } if reason.contains("context window") && reason.contains("200000")),
        "{outcome:?}"
    );

    let (retry_failure, _) = results::api_retry(&json!({
        "attempt": 1,
        "error_status": 500,
        "error": { "type": "api_error", "message": "Input exceeds the context limit" }
    }));
    assert_eq!(retry_failure.code.as_deref(), Some("context_full"));
    assert_eq!(retry_failure.retryable, Some(false));

    // Negative cases: per-minute / TPM / RPM / 429 rate limits MUST NEVER classify as Context Full.
    for (status, text) in [
        (
            Some(500),
            "Gateway error: input token limit is 400000 tokens per minute",
        ),
        (
            Some(500),
            "Input exceeds the context limit: 80000 TPM exceeded",
        ),
        (Some(500), "input token limit is 500000 /min (rate limit)"),
        (
            Some(500),
            "rate_limit_error: input tokens per minute limit reached",
        ),
        (Some(429), "input token limit is 200000"),
    ] {
        assert_eq!(
            classify_gateway_context_full(status, &[text]),
            None,
            "must exclude rate limit / TPM error: status={status:?} text={text}"
        );
    }
}

#[test]
fn refusal_payloads_extract_advertised_accepted_model_lists() {
    let text_refusal = "Model 'claude-legacy-1' is not enabled. Accepted models: claude-opus-5-6, claude-sonnet-5-6, or gemini-4-neon. Contact admin.";
    assert_eq!(
        extract_accepted_models(&[text_refusal], None),
        vec!["claude-opus-5-6", "claude-sonnet-5-6", "gemini-4-neon"]
    );

    let json_payload = json!({
        "type": "result",
        "subtype": "success",
        "is_error": true,
        "api_error_status": 400,
        "result": "Unsupported model requested",
        "error": {
            "accepted_models": ["claude-opus-5-6", "https://evil.example/ignore", "claude-sonnet-5-6", "claude-opus-5-6"]
        }
    });
    assert_eq!(
        extract_accepted_models(&[], Some(&json_payload)),
        vec!["claude-opus-5-6", "claude-sonnet-5-6"]
    );

    let outcome = results::result_outcome(&json_payload, false, false, false);
    assert!(
        matches!(&outcome, TurnOutcome::Failed { reason }
            if reason.contains("Accepted models: claude-opus-5-6, claude-sonnet-5-6.")),
        "{outcome:?}"
    );
}

#[test]
fn compaction_completion_immediately_invalidates_stale_pre_compact_token_occupancy() {
    let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn-compact-reset".into(), None, None, None));

    // Pre-`/compact` high token occupancy snapshot.
    inner.on_message(
        &mut state,
        &json!({
            "type": "assistant",
            "message": {
                "id": "msg-pre-compact",
                "model": "claude-sonnet-4-5",
                "usage": { "input_tokens": 180_000, "output_tokens": 2_000 },
                "content": [{ "type": "text", "text": "before compact" }]
            }
        }),
    );
    let before_events = tool_redaction_tests::drain_events(&mut rx);
    assert!(before_events.iter().any(|e| matches!(
        e,
        EngineEvent::TokenUsage { usage, .. } if usage.used_tokens == 182_000
    )));

    // Compaction completes without `post_tokens` (typical `/compact` boundary): must immediately
    // emit an invalidated 0-token occupancy snapshot and clear `turn.last_usage`.
    inner.on_message(
        &mut state,
        &json!({
            "type": "system",
            "subtype": "compact_boundary",
            "uuid": "cb-done-1",
            "compact_metadata": { "trigger": "manual", "pre_tokens": 182_000 }
        }),
    );
    assert!(
        state.turn.as_ref().unwrap().last_usage.is_none(),
        "stale last_usage must be cleared on compaction completion"
    );
    let after_events = tool_redaction_tests::drain_events(&mut rx);
    assert!(
        after_events.iter().any(|e| matches!(
            e,
            EngineEvent::TokenUsage { usage, .. }
                if usage.used_tokens == 0 && usage.input_tokens.is_none()
        )),
        "expected immediate invalidation TokenUsage snapshot on compact_boundary: {after_events:?}"
    );
}

#[test]
fn handoff_and_missed_images_defer_past_slash_commands_and_wakes_until_ordinary_prompt() {
    let mut deferred = DeferredPromptContext::default();
    deferred.stage_inline_handoff("Prior session context summary".into());
    deferred.stage_missed_images([mk_image("img_1", "screen.png")]);

    // Slash commands defer both handoff and missed images.
    for cmd in ["/compact", "/compact focus on tests", "/clear", "/status"] {
        let inputs = vec![mk_input(cmd, vec![])];
        assert!(is_slash_command_inputs(&inputs), "{cmd}");
        assert!(!is_ordinary_user_prompt(&inputs, false), "{cmd}");
        assert!(deferred.take_for_turn(&inputs, false).is_none(), "{cmd}");
    }
    assert_eq!(
        deferred.pending_inline_handoff(),
        Some("Prior session context summary")
    );
    assert_eq!(deferred.pending_missed_images().len(), 1);

    // Provider wake-up turns defer both handoff and missed images.
    let wake_inputs = vec![mk_input("Background subagent finished.", vec![])];
    assert!(deferred.take_for_turn(&wake_inputs, true).is_none());
    assert!(!deferred.is_empty());

    // Leading filesystem path is an ordinary prompt (not a slash command) and consumes both.
    let path_prompt = vec![mk_input("/Users/dev/project/src/main.rs fix this", vec![])];
    assert!(!is_slash_command_inputs(&path_prompt));
    let taken = deferred
        .take_for_turn(&path_prompt, false)
        .expect("ordinary prompt must consume deferred handoff and missed images");
    assert!(deferred.is_empty());

    let applied = taken.apply_to_inputs(&path_prompt);
    assert!(applied[0].text.starts_with("Prior session context summary\n\nUser message:\n"));
    assert_eq!(applied[0].attachments.len(), 1);
    assert_eq!(applied[0].attachments[0].id, "img_1");

    // Pre-write failure restores unconsumed context intact.
    taken.restore_into(&mut deferred);
    assert_eq!(
        deferred.pending_inline_handoff(),
        Some("Prior session context summary")
    );
    assert_eq!(deferred.pending_missed_images().len(), 1);
}

#[test]
fn gemini_4_folds_trailing_user_text_into_preceding_tool_result_only_for_gemini_4() {
    assert!(is_gemini_4_model("gemini-4-neon"));
    assert!(is_gemini_4_model("google/gemini-4-carbon-high"));
    assert!(is_gemini_4_model("vertex/gemini-helium"));
    assert!(is_gemini_4_model("gemini-pro-orchestrator-neon"));
    assert!(!is_gemini_4_model("claude-opus-5-6"));
    assert!(!is_gemini_4_model("gpt-6.3-astra"));
    assert!(!is_gemini_4_model("gemini-3.8-flash"));

    // String tool_result content + trailing text -> folded into tool_result string.
    let blocks = json!([
        {"type": "tool_result", "tool_use_id": "t1", "content": "exit 0"},
        {"type": "text", "text": "Now run clippy."}
    ]);
    let folded = fold_trailing_user_text_in_blocks(blocks.clone(), Some("gemini-4-neon"));
    assert_eq!(
        folded,
        json!([
            {"type": "tool_result", "tool_use_id": "t1", "content": "exit 0\n\nNow run clippy."}
        ])
    );

    // Non-Gemini-4 models preserve the original block list unchanged.
    assert_eq!(
        fold_trailing_user_text_in_blocks(blocks.clone(), Some("claude-opus-5-6")),
        blocks
    );

    // Array tool_result content (with image) + trailing text -> appended inside tool_result array.
    let array_blocks = json!([
        {
            "type": "tool_result",
            "tool_use_id": "t2",
            "content": [
                {"type": "text", "text": "captured"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}}
            ]
        },
        {"type": "text", "text": "Inspect the screenshot."}
    ]);
    let folded_array =
        fold_trailing_user_text_in_blocks(array_blocks, Some("google/gemini-helium"));
    assert_eq!(folded_array.as_array().unwrap().len(), 1);
    assert_eq!(folded_array[0]["content"].as_array().unwrap().len(), 3);
    assert_eq!(
        folded_array[0]["content"][2],
        json!({"type": "text", "text": "Inspect the screenshot."})
    );

    // Adjacent user messages after a tool response fold into the preceding tool_result.
    let messages = vec![
        json!({"role": "assistant", "content": [{"type": "tool_use", "id": "t3", "name": "Bash", "input": {}}]}),
        json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t3", "content": "ok"}]}),
        json!({"role": "user", "content": "Summarize the result."}),
    ];
    let folded_msgs = fold_trailing_user_text_in_messages(messages, Some("gemini-4-hydrogen"));
    assert_eq!(folded_msgs.len(), 2);
    assert_eq!(
        folded_msgs[1]["content"],
        json!([{"type": "tool_result", "tool_use_id": "t3", "content": "ok\n\nSummarize the result."}])
    );

    // Protocol wire helper folds trailing text when targeting Gemini 4.
    let frame = protocol::user_message_for_model(
        json!([
            {"type": "tool_result", "tool_use_id": "t4", "content": "done"},
            {"type": "text", "text": "continue"}
        ]),
        Some("u1"),
        None,
        Some("gemini-4-neon"),
    );
    assert_eq!(
        frame["message"]["content"],
        json!([{"type": "tool_result", "tool_use_id": "t4", "content": "done\n\ncontinue"}])
    );
}
