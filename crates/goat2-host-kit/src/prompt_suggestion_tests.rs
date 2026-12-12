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
        ("「変更をコミットして」", "変更をコミットして"),
    ] {
        assert_eq!(accept(raw).as_deref(), Some(shown), "{raw:?}");
    }
}

#[test]
fn stays_silent_on_anything_the_person_would_not_type() {
    for raw in [
        "",
        "   ",
        "done",
        "Done.",
        "Nothing to suggest",
        "No suggestion",
        "[none]",
        "(no next step)",
        "Error: the model failed",
        "Sorry, I cannot help",
        "Let me run the tests",
        "I'll fix the build",
        "Here's the next step",
        "Sure, run it",
        "제가 테스트를 돌려볼게요",
        "테스트를 실행하겠습니다",
        "Looks good",
        "Thanks!",
        "좋아요",
        "감사합니다",
        "Should I run the tests?",
        "테스트를 돌릴까요？",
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

fn answer(seq: u64, run: &str, text: &str) -> LogLine {
    line(
        seq,
        serde_json::json!({
            "type": "item.completed", "runId": run, "engineLocator": null,
            "item": {
                "id": format!("a-{seq}"), "threadId": "t", "runId": run, "providerThreadId": null,
                "providerTurnId": null, "nativeItemRef": null, "parentItemId": null,
                "ordinal": seq, "status": "completed", "title": null, "startedAt": null,
                "completedAt": null, "updatedAt": "2026-12-12T00:00:00Z",
                "type": "assistant_message", "messageId": format!("m-{seq}"), "text": text, "streaming": false
            }
        }),
    )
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

#[test]
fn reads_the_persons_message_and_the_runs_last_answer() {
    let run = RunId::new("run-2".to_owned());
    let lines = vec![
        accepted(
            1,
            "in-1",
            serde_json::json!({"kind": "user"}),
            "old message",
        ),
        started(2, "run-1", &["in-1"]),
        answer(3, "run-1", "old answer"),
        accepted(
            4,
            "in-2",
            serde_json::json!({"kind": "user"}),
            "Fix the flaky test",
        ),
        started(5, "run-2", &["in-2"]),
        answer(6, "run-2", "Looking at it."),
        answer(7, "run-2", "Fixed the race in the retry loop."),
    ];
    assert_eq!(
        run_context(&lines, &run),
        Some(RunContext {
            message: "Fix the flaky test".to_owned(),
            answer: "Fixed the race in the retry loop.".to_owned(),
        })
    );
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
fn prompt_carries_clipped_context_and_reads_the_schema_answer() {
    let context = RunContext {
        message: "m".repeat(CONTEXT_MAX_CHARS + 10),
        answer: format!("{}END", "a".repeat(CONTEXT_MAX_CHARS)),
    };
    let prompt = build_prompt(&context);
    assert!(prompt.contains(&format!(
        "<person_message>\n{}\n",
        "m".repeat(CONTEXT_MAX_CHARS)
    )));
    assert!(!prompt.contains(&"m".repeat(CONTEXT_MAX_CHARS + 1)));
    assert!(prompt.contains("END\n</agent_answer>"));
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
    let context = read_run_context(read_page, 2004, &RunId::new("run-1"))
        .unwrap()
        .expect("found past the first page");
    assert_eq!(context.message, "Fix the flaky retry test");
    assert_eq!(context.answer, "Fixed the race in the retry loop.");
    assert!(
        reads <= 4,
        "four 512-line pages reach line 1, then it stops: {reads}"
    );
}
