use serde_json::json;

use crate::problem_report::*;

#[test]
fn request_rejects_unknown_fields_and_oversized_summary() {
    let bad_json = json!({
        "category": "broken",
        "summary": "hi",
        "clientTranscript": "injected"
    });
    assert!(serde_json::from_value::<ProblemReportRequest>(bad_json).is_err());

    let req = ProblemReportRequest {
        category: ProblemReportCategory::Broken,
        summary: "a".repeat(MAX_SUMMARY_BYTES + 1),
        thread_id: None,
        include_diagnostics: true,
        include_thread_outline: false,
        include_redacted_transcript: false,
    };
    assert!(matches!(
        req.validate(),
        Err(ProblemReportValidationError::SummaryTooLong { .. })
    ));

    let bad_tid = ProblemReportRequest {
        category: ProblemReportCategory::Broken,
        summary: "ok".into(),
        thread_id: Some("../secret".into()),
        include_diagnostics: true,
        include_thread_outline: true,
        include_redacted_transcript: false,
    };
    assert_eq!(
        bad_tid.validate(),
        Err(ProblemReportValidationError::InvalidThreadId)
    );
}

#[test]
fn scrubs_secrets_paths_emails_urls_private_literals_and_json_keys() {
    let req = ProblemReportRequest {
        category: ProblemReportCategory::Broken,
        summary: "Failed for dave@example.com at /Users/dave/project with https://api.example.com/v1?token=abc123&foo=bar and sk-proj-1234567890abcdefghijklmnop".into(),
        thread_id: Some("thr_secret_12345".into()),
        include_diagnostics: true,
        include_thread_outline: true,
        include_redacted_transcript: true,
    };
    let bundle = build_problem_report(ProblemReportInput {
        request: req,
        diagnostics: Some(json!({
            "serverVersion": "0.1.0-nightly",
            "platform": "macos",
            "arch": "aarch64",
            "uptimeSec": 42,
            "api_token": "super-secret-value-999",
            "C:\\Users\\dave\\workspace": "Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc123def456",
            "recentLogs": [
                { "level": "error", "message": "failed reading /Users/dave/.goat2/data on daves-macbook.local" }
            ]
        })),
        thread_outline: Some(ThreadOutline {
            thread_kind: "bot".into(),
            turn_count: 2,
            user_message_count: 1,
            assistant_message_count: 1,
            tool_outcomes: vec![ToolOutcomeSummary {
                tool: "docs.search".into(),
                succeeded: 1,
                failed: 0,
            }],
            recent_stop_reasons: vec!["completed".into()],
        }),
        transcript_turns: vec![RawTranscriptTurn {
            role: "user".into(),
            seq: 1,
            text: "My home is /Users/dave and C:\\Users\\dave and my host is daves-macbook.local and email is bob@company.org and url is https://alice:hunter2@internal.example/path?token=xyz".into(),
        }],
        private_literals: PrivateLiterals {
            paths: vec!["/Users/dave".into(), "/".into(), "\\".into()],
            identifiers: vec![
                "daves-macbook.local".into(),
                "thr_secret_12345".into(),
                "abc".into(), // < 4 chars: must be skipped
            ],
        },
    });

    let dumped = serde_json::to_string(&bundle).unwrap();
    for forbidden in [
        "dave@example.com",
        "bob@company.org",
        "/Users/dave",
        "C:\\Users\\dave",
        "daves-macbook.local",
        "token=abc123",
        "alice:hunter2",
        "token=xyz",
        "sk-proj-1234567890",
        "super-secret-value-999",
        "eyJhbGciOiJIUzI1NiI",
    ] {
        assert!(
            !dumped.contains(forbidden),
            "leaked {forbidden} in bundle: {dumped}"
        );
    }
    assert!(bundle.redaction_summary.total_redactions > 0);
    assert!(bundle.redaction_summary.emails >= 2);
    assert!(bundle.redaction_summary.urls >= 1);
    assert!(bundle.redaction_summary.secrets >= 2);
}

#[test]
fn transcript_respects_24kib_utf8_cap_and_double_scrub() {
    let big_korean = "가나다라마바사아자차카타파하 ".repeat(200);
    let turns: Vec<RawTranscriptTurn> = (0..30)
        .map(|i| RawTranscriptTurn {
            role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
            seq: i as u64 + 1,
            text: format!("Turn {i}: {big_korean}"),
        })
        .collect();
    let req = ProblemReportRequest {
        category: ProblemReportCategory::Confusing,
        summary: "long chat".into(),
        thread_id: None,
        include_diagnostics: false,
        include_thread_outline: false,
        include_redacted_transcript: true,
    };
    let bundle = build_problem_report(ProblemReportInput {
        request: req,
        diagnostics: None,
        thread_outline: None,
        transcript_turns: turns,
        private_literals: PrivateLiterals::default(),
    });
    let tr = bundle.transcript.expect("transcript included");
    assert!(tr.total_bytes <= MAX_TRANSCRIPT_BYTES);
    assert!(tr.truncated);
    assert!(tr.omitted_older_turns > 0);
    assert_eq!(tr.turns.last().unwrap().seq, 30);
}
