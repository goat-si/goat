//! Focused permanent regression tests for compaction failure taxonomy, gateway HTTP 500 Context
//! Full vs TPM exclusion, accepted-model extraction, pre-`/compact` snapshot invalidation, and
//! missed-image deferral past slash commands and provider wake-ups.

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

    // Overload / HTTP 429 / 529 compaction failures must NOT misclassify as context exhaustion.
    for frame in [
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "api_error_status": 529,
            "result": "compaction failed: overloaded"
        }),
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "api_error_status": 429,
            "result": "compaction failed"
        }),
    ] {
        let outcome = results::result_outcome(&frame, false, false, false);
        assert_ne!(
            outcome,
            TurnOutcome::Failed {
                reason: AUTO_COMPACT_EXHAUSTED_MESSAGE.to_owned(),
            },
            "non-overflow compaction error must not misclassify as context exhaustion: {frame:?}"
        );
    }

    // `SDKStatusMessage` (`subtype: "status"`) with `compact_result: "failed"` (even without
    // `compact_error`) marks compaction failed and settles with context exhaustion.
    let (inner, mut rx) = tool_redaction_tests::test_inner_with_events("fixture", &[]);
    let mut state = inner.state.lock().unwrap();
    state.lifecycle = Lifecycle::Reported;
    let mut turn = Turn::new(
        "turn-compact-fail".into(),
        Some(840_000),
        Some("p1".into()),
        None,
    );
    turn.prompt_started = true;
    turn.empty.plain_prompt = true;
    state.turn = Some(turn);

    inner.on_message(
        &mut state,
        &json!({
            "type": "system",
            "subtype": "status",
            "uuid": "cb-fail-1",
            "status": null,
            "compact_result": "failed"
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

    // `SDKStatusMessage` with `compact_result: "success"` clears `compaction_failed` without
    // emitting a duplicate compaction item or overwriting token occupancy.
    let mut turn = Turn::new("turn-compact-status-ok".into(), Some(840_000), None, None);
    turn.compaction_failed = true;
    turn.last_usage = Some(UsageSample::Count(42_000));
    state.turn = Some(turn);
    inner.on_message(
        &mut state,
        &json!({
            "type": "system",
            "subtype": "status",
            "uuid": "cb-status-ok",
            "status": null,
            "compact_result": "success"
        }),
    );
    assert!(!state.turn.as_ref().unwrap().compaction_failed);
    assert!(matches!(
        state.turn.as_ref().unwrap().last_usage,
        Some(UsageSample::Count(42_000))
    ));
    assert!(
        tool_redaction_tests::drain_events(&mut rx).is_empty(),
        "status compact_result=success must not duplicate compact_boundary items or zero usage"
    );

    // Recovery: if real non-synthetic assistant text arrives after a failed compaction, the turn
    // clears `compaction_failed` and completes normally.
    let mut turn = Turn::new("turn-compact-recover".into(), Some(840_000), None, None);
    turn.compaction_failed = true;
    state.turn = Some(turn);
    inner.on_message(
        &mut state,
        &json!({
            "type": "assistant",
            "message": {
                "id": "msg-recover",
                "model": "claude-sonnet-5-6",
                "content": [{ "type": "text", "text": "Recovered cleanly." }]
            }
        }),
    );
    assert!(!state.turn.as_ref().unwrap().compaction_failed);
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
        classify_gateway_context_full(
            Some(500),
            &["API Error: 500 Input exceeds the context limit"]
        ),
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

    // Non-model "must be one of" validation errors must NEVER be extracted as accepted models.
    assert!(
        extract_accepted_models(&["media_type must be one of: image/png, image/jpeg"], None)
            .is_empty()
    );
    assert_eq!(
        extract_accepted_models(
            &["Invalid model: must be one of: claude-opus-5-6, claude-sonnet-5-6"],
            None
        ),
        vec!["claude-opus-5-6", "claude-sonnet-5-6"]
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
fn missed_images_defer_past_slash_commands_and_wakes_until_ordinary_prompt() {
    let mut deferred = DeferredPromptContext::default();

    // Image attached to a slash command (including multi-line slash commands) is staged rather
    // than dropped, and stays deferred across subsequent slash commands and provider wakes.
    let mut slash_with_img = vec![mk_input(
        "/compact\nfocus on auth",
        vec![mk_image("img_1", "screen.png")],
    )];
    assert!(is_slash_command_inputs(&slash_with_img));
    deferred.defer_images_from_inputs(&mut slash_with_img);
    assert!(slash_with_img[0].attachments.is_empty());
    assert_eq!(deferred.pending_missed_images().len(), 1);

    for cmd in [
        "/compact",
        "/compact focus on tests",
        "/clear",
        "/status",
        "/compact\nkeep errors",
    ] {
        let inputs = vec![mk_input(cmd, vec![])];
        assert!(is_slash_command_inputs(&inputs), "{cmd}");
        assert!(!is_ordinary_user_prompt(&inputs, false), "{cmd}");
        assert!(deferred.take_for_turn(&inputs, false).is_none(), "{cmd}");
    }
    assert_eq!(deferred.pending_missed_images().len(), 1);

    // Provider wake-up turns defer missed images without consuming them.
    let wake_inputs = vec![mk_input("Background subagent finished.", vec![])];
    assert!(deferred.take_for_turn(&wake_inputs, true).is_none());
    assert!(!deferred.is_empty());

    // Custom skill command with a screenshot is NOT a deferred control command: it keeps its
    // own image inline and consumes any previously deferred missed images.
    let skill_with_img = vec![mk_input(
        "/fix-ui header bug",
        vec![mk_image("img_2", "ui.png")],
    )];
    assert!(!is_slash_command_inputs(&skill_with_img));
    assert!(is_ordinary_user_prompt(&skill_with_img, false));

    // Leading filesystem path is an ordinary prompt (not a slash command) and consumes images.
    let path_prompt = vec![mk_input("/Users/dev/project/src/main.rs fix this", vec![])];
    assert!(!is_slash_command_inputs(&path_prompt));
    let taken = deferred
        .take_for_turn(&path_prompt, false)
        .expect("ordinary prompt must consume deferred missed images");
    assert!(deferred.is_empty());

    let applied = taken.apply_to_inputs(&path_prompt);
    assert_eq!(applied[0].attachments.len(), 1);
    assert_eq!(applied[0].attachments[0].id, "img_1");

    // Pre-write decline restores unconsumed images intact.
    taken.restore_into(&mut deferred);
    assert_eq!(deferred.pending_missed_images().len(), 1);
}
