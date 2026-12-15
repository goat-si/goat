use super::*;

#[test]
fn keeps_a_short_instruction_in_the_persons_voice() {
    for (raw, shown) in [
        ("Run the test suite again", "Run the test suite again"),
        ("  \"Commit these changes\"  ", "Commit these changes"),
        (
            "Open a pull request for this branch.",
            "Open a pull request for this branch.",
        ),
        ("테스트를 다시 실행해 줘", "테스트를 다시 실행해 줘"),
        ("테스트 돌려줘", "테스트 돌려줘"),
        ("2번도 진행해", "2번도 진행해"),
        ("먼저 테스트 돌려줘", "먼저 테스트 돌려줘"),
        ("다음으로 로그인 부분 고쳐줘", "다음으로 로그인 부분 고쳐줘"),
        ("「変更をコミットして」", "変更をコミットして"),
        ("『PRを作成して』", "PRを作成して"),
    ] {
        assert_eq!(accept(raw).as_deref(), Some(shown), "{raw:?}");
    }
}

#[test]
fn stays_silent_on_anything_the_person_would_not_type() {
    for raw in [
        "",
        "   ",
        "...",
        "—",
        "---",
        "done",
        "Done.",
        "Nothing to suggest",
        "Nothing found.",
        "No suggestion",
        "No further action needed",
        "Stay silent",
        "없음",
        "제안 없음",
        "해당 없음",
        "완료",
        "[none]",
        "(no next step)",
        "<empty>",
        "Suggestion: run the tests",
        "Next prompt: commit this",
        "제안: 테스트 돌려줘",
        "다음 프롬프트: 커밋해줘",
        "Error: the model failed",
        "API Error: 500",
        "Sorry, I cannot help",
        "오류가 발생했습니다",
        "Let me run the tests",
        "Let\u{2019}s see what failed",
        "I'll fix the build",
        "I\u{2019}ll check the logs",
        "I've fixed the race condition",
        "I\u{2019}ve updated the handler",
        "Here\u{2019}s the summary",
        "I'm checking the logs now",
        "You should run the test suite",
        "We should refactor this module",
        "Looking into the retry loop",
        "Working on the fix",
        "Here's the next step",
        "Sure, run it",
        "Delegated task completed",
        "[User attached one or more files without additional text.]",
        "제가 테스트를 돌려볼게요",
        "테스트를 실행하겠습니다",
        "먼저 로그를 확인해 보겠습니다",
        "테스트를 수정했습니다",
        "테스트를 마쳤습니다",
        "문제를 해결했습니다",
        "원인을 파악했습니다",
        "모든 테스트가 통과했습니다",
        "변경 사항을 반영했습니다",
        "PR 생성을 추천합니다",
        "다음 단계를 진행할 수 있습니다",
        "빌드를 확인하는 것이 좋습니다",
        "작업을 진행 중입니다",
        "Looks good",
        "Sounds good",
        "That worked",
        "Makes sense",
        "Thanks!",
        "좋아요",
        "감사합니다",
        "수고했어",
        "잘했어",
        "Should I run the tests?",
        "테스트를 돌릴까요？",
        "커밋할까요",
        "테스트 끝났나요",
        "PR 올릴까",
        "Run the tests. Then commit it.",
        "테스트 돌려줘. 그리고 커밋해.",
        "Run `cargo test`",
        "**Run** the tests",
        "- run the tests",
        "1. Run the tests",
        "See [docs](https://example.com)",
        "Run the tests\nthen commit",
        "Please run every single test in the whole workspace again right now before you commit",
        "이 변경 사항을 모두 검토한 다음 테스트를 실행하고 결과를 정리해서 풀 리퀘스트 설명에 붙여 줘",
    ] {
        assert_eq!(accept(raw), None, "{raw:?} must stay silent");
    }
}

#[test]
fn accept_for_context_rejects_user_and_full_answer_echoes() {
    let context = RunContext {
        prior_turns: vec![],
        message: "Fix the flaky test\nAlso check retry logic".to_owned(),
        answer: "Fixed the retry loop.".to_owned(),
    };
    assert_eq!(accept_for_context("Fix the flaky test", &context), None);
    assert_eq!(
        accept_for_context("also check retry logic.", &context),
        None
    );
    assert_eq!(accept_for_context("Fixed the retry loop", &context), None);
    assert_eq!(
        accept_for_context("Run the full test suite", &context).as_deref(),
        Some("Run the full test suite")
    );
}

#[test]
fn bounds_by_words_and_characters() {
    let twelve = "a b c d e f g h i j k l";
    assert_eq!(accept(twelve).as_deref(), Some(twelve));
    assert_eq!(accept("a b c d e f g h i j k l m"), None);
    assert!(accept(&"x".repeat(80)).is_some());
    assert_eq!(accept(&"x".repeat(81)), None);
    assert!(accept(&"가".repeat(40)).is_some());
    assert_eq!(accept(&"가".repeat(41)), None);
}

fn line(seq: u64, event: serde_json::Value) -> LogLine {
    let mut value = serde_json::json!({ "v": 1, "seq": seq, "at": "2026-12-12T00:00:00Z" });
    value
        .as_object_mut()
        .expect("object")
        .extend(event.as_object().expect("event").clone());
    serde_json::from_value(value).expect("a log line")
}

fn accepted(seq: u64, input: &str, from: serde_json::Value, text: &str) -> LogLine {
    line(
        seq,
        serde_json::json!({
            "type": "input.accepted", "inputId": input, "from": from, "mode": "followup",
            "text": text, "clientRequestId": format!("c-{input}")
        }),
    )
}

fn input_changed(seq: u64, input: &str, text: &str) -> LogLine {
    line(
        seq,
        serde_json::json!({
            "type": "input.changed", "inputId": input, "text": text
        }),
    )
}

fn input_delivered(seq: u64, input: &str, run: &str, as_kind: &str) -> LogLine {
    line(
        seq,
        serde_json::json!({
            "type": "input.delivered", "inputId": input, "runId": run,
            "as": as_kind, "outcome": "accepted"
        }),
    )
}

fn answer(seq: u64, run: &str, text: &str) -> LogLine {
    answer_with(seq, run, text, None, None, None)
}

fn answer_with(
    seq: u64,
    run: &str,
    text: &str,
    phase: Option<&str>,
    delivery: Option<&str>,
    blob: Option<BlobRef>,
) -> LogLine {
    let mut item = serde_json::json!({
        "id": format!("a-{seq}"), "threadId": "t", "runId": run, "providerThreadId": null,
        "providerTurnId": null, "nativeItemRef": null, "parentItemId": null,
        "ordinal": seq, "status": "completed", "title": null, "startedAt": null,
        "completedAt": null, "updatedAt": "2026-12-12T00:00:00Z",
        "type": "assistant_message", "messageId": format!("m-{seq}"), "text": text, "streaming": false
    });
    if let Some(p) = phase {
        item["phase"] = serde_json::json!(p);
    }
    if let Some(d) = delivery {
        item["delivery"] = serde_json::json!(d);
    }
    let mut event = serde_json::json!({
        "type": "item.completed", "runId": run, "engineLocator": null, "item": item
    });
    if let Some(b) = blob {
        event["blob"] = serde_json::to_value(b).expect("blob");
    }
    line(seq, event)
}

fn started(seq: u64, run: &str, inputs: &[&str]) -> LogLine {
    line(
        seq,
        serde_json::json!({
            "type": "run.started", "runId": run, "inputIds": inputs, "generation": 1,
            "engineRef": null
        }),
    )
}

fn finished(seq: u64, run: &str, outcome: &str) -> LogLine {
    line(
        seq,
        serde_json::json!({
            "type": "run.finished", "runId": run, "outcome": outcome
        }),
    )
}

#[test]
fn reads_final_answer_ignoring_mid_turn_commentary_and_async_deliveries() {
    let run = RunId::new("run-2".to_owned());
    let lines = vec![
        accepted(
            1,
            "in-1",
            serde_json::json!({"kind": "user"}),
            "A랑 B 둘 다 고쳐줘",
        ),
        started(2, "run-1", &["in-1"]),
        answer_with(
            3,
            "run-1",
            "먼저 A를 살펴보겠습니다.",
            Some("commentary"),
            None,
            None,
        ),
        answer_with(
            4,
            "run-1",
            "A를 수정했습니다. B도 바로 진행할까요?",
            Some("final_answer"),
            None,
            None,
        ),
        finished(5, "run-1", "completed"),
        accepted(6, "in-2", serde_json::json!({"kind": "user"}), "ㅇㅇ"),
        started(7, "run-2", &["in-2"]),
        answer_with(
            8,
            "run-2",
            "로그를 확인해 보겠습니다.",
            Some("commentary"),
            None,
            None,
        ),
        answer_with(
            9,
            "run-2",
            "B까지 수정 완료했습니다. 테스트를 아직 안 돌렸습니다.",
            Some("final_answer"),
            None,
            None,
        ),
        // Trailing mid-turn commentary or async delivery must NEVER shadow FinalAnswer.
        answer_with(
            10,
            "run-2",
            "중간 백그라운드 알림 처리 중입니다.",
            Some("commentary"),
            None,
            None,
        ),
        answer_with(
            11,
            "run-2",
            "Async side note",
            Some("final_answer"),
            Some("async"),
            None,
        ),
    ];
    let ctx = run_context(&lines, &run).expect("context");
    assert_eq!(ctx.message, "ㅇㅇ");
    assert_eq!(
        ctx.answer,
        "B까지 수정 완료했습니다. 테스트를 아직 안 돌렸습니다."
    );
    assert_eq!(
        ctx.prior_turns,
        vec![PriorTurn {
            user: "A랑 B 둘 다 고쳐줘".to_owned(),
            answer: "A를 수정했습니다. B도 바로 진행할까요?".to_owned(),
        }]
    );
}

#[test]
fn stays_silent_when_run_only_emitted_commentary_or_partial_answer() {
    let run = RunId::new("run-1".to_owned());
    let commentary_only = vec![
        accepted(1, "in-1", serde_json::json!({"kind": "user"}), "Check logs"),
        started(2, "run-1", &["in-1"]),
        answer_with(
            3,
            "run-1",
            "Let me check the logs first.",
            Some("commentary"),
            None,
            None,
        ),
    ];
    assert_eq!(run_context(&commentary_only, &run), None);

    let partial_only = vec![
        accepted(1, "in-1", serde_json::json!({"kind": "user"}), "Check logs"),
        started(2, "run-1", &["in-1"]),
        answer_with(
            3,
            "run-1",
            "Partial answer still in progress.",
            Some("partial_answer"),
            None,
            None,
        ),
    ];
    assert_eq!(run_context(&partial_only, &run), None);
}

#[test]
fn excludes_mcp_and_agent_launched_inputs_from_target_and_prior_turns() {
    let mcp_input = |seq: u64, id: &str, text: &str| {
        line(
            seq,
            serde_json::json!({
                "type": "input.accepted", "inputId": id, "from": {"kind": "user"},
                "mode": "followup", "text": text, "clientRequestId": format!("c-{id}"),
                "createdBy": "agent", "creationSource": "mcp", "senderThreadId": "thr-parent"
            }),
        )
    };
    // Target run started by MCP agent dispatch -> must stay silent (None).
    let target_mcp = vec![
        mcp_input(1, "in-1", "Run delegated task"),
        started(2, "run-1", &["in-1"]),
        answer_with(3, "run-1", "Done.", Some("final_answer"), None, None),
    ];
    assert_eq!(run_context(&target_mcp, &RunId::new("run-1")), None);

    // Prior MCP turn + MCP steer on human run -> both excluded from history & user message.
    let mixed = vec![
        mcp_input(1, "in-mcp-1", "SECRET_DELEGATED_PROMPT"),
        started(2, "run-1", &["in-mcp-1"]),
        answer_with(
            3,
            "run-1",
            "Delegated answer",
            Some("final_answer"),
            None,
            None,
        ),
        finished(4, "run-1", "completed"),
        accepted(
            5,
            "in-human",
            serde_json::json!({"kind": "user"}),
            "Fix auth",
        ),
        started(6, "run-2", &["in-human"]),
        mcp_input(7, "in-mcp-steer", "AGENT_STEER_NOISE"),
        input_delivered(8, "in-mcp-steer", "run-2", "steer"),
        answer_with(9, "run-2", "Fixed auth.", Some("final_answer"), None, None),
    ];
    let ctx = run_context(&mixed, &RunId::new("run-2")).expect("human run");
    assert!(ctx.prior_turns.is_empty(), "MCP prior turn excluded");
    assert_eq!(ctx.message, "Fix auth");
}

#[test]
fn fails_closed_when_spilled_final_answer_blob_is_unavailable_or_over_cap() {
    let run = RunId::new("run-1".to_owned());
    let missing_blob = BlobRef {
        path: "blobs/a-3.txt".to_owned(),
        size_bytes: 90_000,
    };
    let lines = vec![
        accepted(1, "in-1", serde_json::json!({"kind": "user"}), "Analyze"),
        started(2, "run-1", &["in-1"]),
        answer_with(
            3,
            "run-1",
            "TRUNCATED_HEAD_PREFIX_MUST_NOT_LEAK",
            Some("final_answer"),
            None,
            Some(missing_blob),
        ),
    ];
    assert_eq!(
        read_run_context(
            |_, _| Ok::<_, ()>((lines.clone(), false)),
            |_| Err(()),
            10,
            &run,
        )
        .unwrap(),
        None,
        "unavailable blob must fail closed instead of sending 2 KB head prefix"
    );

    let huge_blob = BlobRef {
        path: "blobs/a-3.txt".to_owned(),
        size_bytes: (MAX_BLOB_READ_BYTES as u64) + 1,
    };
    let huge_lines = vec![
        accepted(1, "in-1", serde_json::json!({"kind": "user"}), "Analyze"),
        started(2, "run-1", &["in-1"]),
        answer_with(
            3,
            "run-1",
            "TRUNCATED_HEAD_PREFIX_MUST_NOT_LEAK",
            Some("final_answer"),
            None,
            Some(huge_blob),
        ),
    ];
    let mut called = false;
    assert_eq!(
        read_run_context(
            |_, _| Ok::<_, ()>((huge_lines.clone(), false)),
            |_| {
                called = true;
                Ok(b"should not be read".to_vec())
            },
            10,
            &run,
        )
        .unwrap(),
        None,
    );
    assert!(!called, "over-cap blob must not be read");
}

#[test]
fn redacts_boundary_spanning_bearer_secrets_in_prior_turns_before_clipping() {
    // Place an opaque Bearer token right across BOTH the prior-user tail boundary and the
    // prior-answer tail boundary so clipping before redaction would strip "Authorization: Bearer "
    // and leak the raw opaque token into the generated prompt.
    let opaque_user = "opaqueUserTokenValue9876543210abcdef";
    let opaque_answer = "opaqueAnswerTokenValue0123456789fedcba";
    let user_tail_keep = (PRIOR_USER_MAX_CHARS - "\n...\n".len()) / 2;
    let user_prefix = "u".repeat(PRIOR_USER_MAX_CHARS);
    let user_suffix = "x".repeat(user_tail_keep.saturating_sub(opaque_user.len()));
    let prior_user = format!("{user_prefix}Authorization: Bearer {opaque_user}{user_suffix}");

    let ans_prefix = "a".repeat(PRIOR_ANSWER_MAX_CHARS);
    let ans_suffix = "y".repeat(PRIOR_ANSWER_MAX_CHARS.saturating_sub(opaque_answer.len()));
    let prior_answer = format!("{ans_prefix}Authorization: Bearer {opaque_answer}{ans_suffix}");

    let lines = vec![
        accepted(1, "in-1", serde_json::json!({"kind": "user"}), &prior_user),
        started(2, "run-1", &["in-1"]),
        answer_with(3, "run-1", &prior_answer, Some("final_answer"), None, None),
        finished(4, "run-1", "completed"),
        accepted(5, "in-2", serde_json::json!({"kind": "user"}), "next"),
        started(6, "run-2", &["in-2"]),
        answer_with(7, "run-2", "Done.", Some("final_answer"), None, None),
    ];
    let mut ctx = run_context(&lines, &RunId::new("run-2")).expect("context");
    // A prefix-dependent redactor (matching how Authorization: Bearer rules work): only redacts
    // when "Authorization: Bearer " is still intact before the opaque value (i.e. before clipping).
    let redact_bearer = |s: &str| -> String {
        let mut out = s.to_owned();
        for tok in [opaque_user, opaque_answer] {
            let full = format!("Authorization: Bearer {tok}");
            out = out.replace(&full, "Authorization: Bearer [REDACTED]");
        }
        out
    };
    ctx.redact_with(redact_bearer);
    let prompt = build_prompt(&ctx);
    assert!(
        !prompt.contains(opaque_user),
        "prior user boundary-spanning Bearer token must not survive into prompt: {prompt}"
    );
    assert!(
        !prompt.contains(opaque_answer),
        "prior answer boundary-spanning Bearer token must not survive into prompt: {prompt}"
    );
}

#[test]
fn includes_accepted_mid_run_steers_and_queued_edits() {
    let run = RunId::new("run-1".to_owned());
    let lines = vec![
        accepted(
            1,
            "in-1",
            serde_json::json!({"kind": "user"}),
            "Old unedited draft",
        ),
        input_changed(2, "in-1", "Fix bug A"),
        started(3, "run-1", &["in-1"]),
        accepted(
            4,
            "in-steer",
            serde_json::json!({"kind": "user"}),
            "Actually fix bug B first",
        ),
        input_delivered(5, "in-steer", "run-1", "steer"),
        answer_with(
            6,
            "run-1",
            "Fixed bug B as requested.",
            Some("final_answer"),
            None,
            None,
        ),
    ];
    let ctx = run_context(&lines, &run).expect("context");
    assert_eq!(ctx.message, "Fix bug A\nActually fix bug B first");
    assert_eq!(ctx.answer, "Fixed bug B as requested.");
}

#[test]
fn reads_spilled_blob_for_large_final_answer() {
    let run = RunId::new("run-1".to_owned());
    let blob_ref = BlobRef {
        path: "blobs/a-3.txt".to_owned(),
        size_bytes: 90_000,
    };
    let lines = vec![
        accepted(
            1,
            "in-1",
            serde_json::json!({"kind": "user"}),
            "Analyze the whole repo",
        ),
        started(2, "run-1", &["in-1"]),
        answer_with(
            3,
            "run-1",
            "TRUNCATED_HEAD_ONLY",
            Some("final_answer"),
            None,
            Some(blob_ref.clone()),
        ),
    ];
    let full = format!("{}FINAL_CONCLUSION_AT_END", "x".repeat(5000));
    let ctx = read_run_context(
        |_before, _limit| Ok::<_, ()>((lines.clone(), false)),
        |b| {
            assert_eq!(b, &blob_ref);
            Ok(full.as_bytes().to_vec())
        },
        10,
        &run,
    )
    .unwrap()
    .expect("blob resolved");
    assert!(ctx.answer.ends_with("FINAL_CONCLUSION_AT_END"));
    let prompt = build_prompt(&ctx);
    assert!(prompt.contains("FINAL_CONCLUSION_AT_END\n</latest_final_answer>"));
    assert!(!prompt.contains("TRUNCATED_HEAD_ONLY"));
}

#[test]
fn has_no_context_for_a_run_a_person_did_not_start() {
    let run = RunId::new("run-1".to_owned());
    let system = vec![
        accepted(
            1,
            "in-1",
            serde_json::json!({"kind": "system"}),
            "scheduled check",
        ),
        started(2, "run-1", &["in-1"]),
        answer(3, "run-1", "All clear."),
    ];
    assert_eq!(run_context(&system, &run), None);
    let unanswered = vec![
        accepted(1, "in-1", serde_json::json!({"kind": "user"}), "hello"),
        started(2, "run-1", &["in-1"]),
    ];
    assert_eq!(run_context(&unanswered, &run), None);
}

#[test]
fn prompt_carries_clipped_context_prior_turns_and_reads_the_schema_answer() {
    let mut context = RunContext {
        prior_turns: vec![PriorTurn {
            user: "비밀 키 ghp_secret123".to_owned(),
            answer: "이전 답변".to_owned(),
        }],
        message: format!("START{}END_STEER", "m".repeat(CONTEXT_MAX_CHARS)),
        answer: format!("{}END_ANSWER", "a".repeat(ANSWER_MAX_CHARS)),
    };
    context.redact_with(|s| s.replace("ghp_secret123", "[REDACTED]"));
    let prompt = build_prompt(&context);
    assert!(prompt.contains("<earlier_turns>"));
    assert!(prompt.contains("[REDACTED]"));
    assert!(!prompt.contains("ghp_secret123"));
    assert!(prompt.contains("<latest_user_message>\nSTART"));
    assert!(prompt.contains("END_STEER\n</latest_user_message>"));
    assert!(prompt.contains("END_ANSWER\n</latest_final_answer>"));
    assert_eq!(
        read_answer(&serde_json::json!({"suggestion": "Run the tests"})),
        Some("Run the tests")
    );
    assert_eq!(read_answer(&serde_json::json!({"other": "x"})), None);
}

#[test]
fn reads_back_far_enough_for_a_long_run_and_stops_once_its_inputs_are_in_reach() {
    // A long run: its start and the person's message lie two thousand lines before the answer.
    let mut log = vec![
        accepted(
            1,
            "in-1",
            serde_json::json!({"kind": "user"}),
            "Fix the flaky retry test",
        ),
        started(2, "run-1", &["in-1"]),
    ];
    log.extend((3..2003).map(|seq| answer(seq, "run-1", "Working on it")));
    log.push(answer(2003, "run-1", "Fixed the race in the retry loop."));
    let mut reads = 0;
    let read_page = |before: u64, limit: usize| -> Result<(Vec<LogLine>, bool), ()> {
        reads += 1;
        let end = log
            .iter()
            .position(|l| l.seq >= before)
            .unwrap_or(log.len());
        let start = end.saturating_sub(limit);
        Ok((log[start..end].to_vec(), start > 0))
    };
    let context = read_run_context(read_page, |_| Err(()), 2004, &RunId::new("run-1"))
        .unwrap()
        .expect("found past the first page");
    assert_eq!(context.message, "Fix the flaky retry test");
    assert_eq!(context.answer, "Fixed the race in the retry loop.");
    assert!(
        reads <= 4,
        "four 512-line pages reach line 1, then it stops: {reads}"
    );
}
