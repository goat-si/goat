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
            crash_classes: Vec::new(),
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

/// What the log lines, fields and messages of a report can hold about a person's devices, network and chats.
const PRIVATE_IDS: &[&str] = &[
    "00008140-001A2B3C4D5E001E",
    "4D5E001E",
    "00008140",
    "7F48C86F-2ED9-4006-9172-0D77F2046F44",
    "R5CT10ABCDE",
    "192.168.1.24",
    "fe80::1c3e:aff:fe12:9b",
    "2001:db8::17",
    "a4:83:e7:12:9b:0c",
    "a483e7129b0c",
    "1001234567890",
    "C01ABCDEF23",
    "U01ABCDEF23",
    "821012345678",
    "98765",
    "alice",
    "7f48c86f-2ed9-4006-9172-0d77f2046f45",
    "dead:beef::cafe",
];

fn report_with_private_ids() -> ProblemReportBundle {
    build_problem_report(ProblemReportInput {
        request: ProblemReportRequest {
            category: ProblemReportCategory::Broken,
            summary: "My iPhone …001E at 192.168.1.24 and chat 98765 stopped".into(),
            thread_id: None,
            include_diagnostics: true,
            include_thread_outline: true,
            include_redacted_transcript: true,
        },
        diagnostics: Some(json!({
            "serverVersion": "0.1.0-nightly",
            "uptimeSec": 42,
            "chatId": -1001234567890_i64,
            "recentLogs": [
                { "level": "error", "message": "dial tcp [fe80::1c3e:aff:fe12:9b%en0]:443: refused for 4D5E001E" },
                { "level": "warn", "message": "serial R5CT10ABCDE left", "fields": { "serial": "R5CT10ABCDE", "udid": "00008140-001A2B3C4D5E001E" } },
                { "level": "warn", "message": "slack failed", "fields": { "channel_id": "C01ABCDEF23", "user_id": "U01ABCDEF23" } },
                { "level": "warn", "message": "bssid a4:83:e7:12:9b:0c (a483e7129b0c), simulator 7F48C86F-2ED9-4006-9172-0D77F2046F44" },
                { "level": "warn", "message": "userId: alice, simulator 7f48c86f-2ed9-4006-9172-0d77f2046f45, no route to dead:beef::cafe" },
                { "level": "warn", "message": "alice stopped answering", "fields": { "userId": "alice" } }
            ]
        })),
        thread_outline: Some(ThreadOutline {
            thread_kind: "user".into(),
            turn_count: 1,
            user_message_count: 1,
            assistant_message_count: 0,
            tool_outcomes: Vec::new(),
            recent_stop_reasons: vec!["connect [2001:db8::17]:443 refused".into()],
            crash_classes: Vec::new(),
        }),
        transcript_turns: vec![RawTranscriptTurn {
            role: "user".into(),
            seq: 1,
            text: "write to 821012345678@s.whatsapp.net or +821012345678, http://[2001:db8::17]:80/a?token=xyz".into(),
        }],
        private_literals: PrivateLiterals::default(),
    })
}

#[test]
fn device_network_chat_and_person_ids_never_reach_any_file_of_a_report() {
    let bundle = report_with_private_ids();
    let mut texts =
        zip_entries(&crate::problem_report_zip::build_problem_report_zip(&bundle).unwrap());
    let (share, share_zip) =
        crate::support_share::build_support_share(bundle.clone(), None, &[], str::to_owned)
            .unwrap();
    texts.extend(zip_entries(&share_zip));
    texts.push(("preview".into(), serde_json::to_string(&share).unwrap()));
    assert!(texts.len() >= 10);
    for (name, text) in &texts {
        for id in PRIVATE_IDS {
            assert!(
                !text.to_lowercase().contains(&id.to_lowercase()),
                "{id} is left in {name}: {text}"
            );
        }
        assert!(!text.contains("token=xyz"), "{name}");
    }
    // The report stays useful: one phone has one name, from the summary to the log.
    let logs = &bundle.diagnostics.as_ref().unwrap()["recentLogs"];
    let phone = logs[1]["fields"]["udid"].as_str().unwrap();
    assert!(phone.starts_with("[DEVICE_"), "{phone}");
    assert!(
        bundle.summary.contains(&format!("…{phone}")),
        "{}",
        bundle.summary
    );
    let refused = logs[0]["message"].as_str().unwrap();
    assert!(
        refused.ends_with(&format!("]:443: refused for {phone}")),
        "{refused}"
    );
    assert_eq!(bundle.diagnostics.as_ref().unwrap()["uptimeSec"], 42);
    assert!(bundle.redaction_summary.private_context >= 12);
}

#[test]
fn a_support_share_replaces_an_id_that_the_report_left() {
    for (left, id, want) in [
        ("lost 10.1.2.3", "10.1.2.3", "lost [IP_"),
        ("userId: bob", "bob", "userId: [PERSON_"),
        (
            "simulator 7f48c86f-2ed9-4006-9172-0d77f2046f44",
            "7f48c86f-2ed9-4006-9172-0d77f2046f44",
            "simulator [DEVICE_",
        ),
        (
            "no route to dead:beef::cafe",
            "dead:beef::cafe",
            "no route to [IP_",
        ),
    ] {
        // The check at the end stays strict: a text that nobody cleaned does not pass it.
        assert!(!crate::support_share::verify_no_residual_leaks(
            left,
            &[],
            &str::to_owned
        ));
        let mut bundle = report_with_private_ids();
        let before = serde_json::to_string(&bundle).unwrap();
        bundle.thread_outline.as_mut().unwrap().recent_stop_reasons = vec![left.into()];
        bundle.diagnostics.as_mut().unwrap()["late"] = json!([left]);
        let (share, zip) =
            crate::support_share::build_support_share(bundle, None, &[], str::to_owned).unwrap();
        let reason = &share
            .report
            .thread_outline
            .as_ref()
            .unwrap()
            .recent_stop_reasons[0];
        let marker = &reason[want.rfind('[').unwrap()..];
        assert!(reason.starts_with(want), "{reason}");
        assert!(
            !before.contains(marker),
            "{marker} already names something else"
        );
        assert_eq!(
            share.report.diagnostics.as_ref().unwrap()["late"][0],
            reason.as_str()
        );
        for (name, text) in zip_entries(&zip) {
            assert!(!text.contains(id), "{id} is left in {name}");
        }
    }
}

fn zip_entries(bytes: &[u8]) -> Vec<(String, String)> {
    use std::io::Read as _;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            (file.name().unwrap().into_owned(), text)
        })
        .collect()
}

#[test]
fn diagnostic_zip_holds_only_the_redacted_bundle() {
    let bundle = build_problem_report(ProblemReportInput {
        request: ProblemReportRequest {
            category: ProblemReportCategory::Other,
            summary: "Exported from Settings at /Users/dave by dave@example.com".into(),
            thread_id: None,
            include_diagnostics: true,
            include_thread_outline: true,
            include_redacted_transcript: true,
        },
        diagnostics: Some(json!({
            "serverVersion": "0.1.0-nightly",
            "api_token": "super-secret-value-999",
            "recentLogs": [{ "level": "error", "message": "failed reading /Users/dave/.goat2 on daves-macbook.local with sk-proj-1234567890abcdefghijklmnop" }]
        })),
        thread_outline: Some(ThreadOutline {
            thread_kind: "user".into(),
            turn_count: 1,
            user_message_count: 1,
            assistant_message_count: 0,
            tool_outcomes: Vec::new(),
            recent_stop_reasons: Vec::new(),
            crash_classes: Vec::new(),
        }),
        transcript_turns: vec![RawTranscriptTurn {
            role: "user".into(),
            seq: 1,
            text: "see https://alice:hunter2@internal.example/path?token=xyz".into(),
        }],
        private_literals: PrivateLiterals {
            paths: vec!["/Users/dave".into()],
            identifiers: vec!["daves-macbook.local".into()],
        },
    });
    let bytes = crate::problem_report_zip::build_problem_report_zip(&bundle).unwrap();
    assert_eq!(
        bytes,
        crate::problem_report_zip::build_problem_report_zip(&bundle).unwrap(),
        "the same bundle always gives the same archive (no local times inside)"
    );
    let entries = zip_entries(&bytes);
    let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "README.md",
            "report.json",
            "diagnostics.json",
            "thread-outline.json",
            "transcript.json"
        ]
    );
    assert_eq!(entries[0].1, bundle.markdown_summary);
    let report: serde_json::Value = serde_json::from_str(&entries[1].1).unwrap();
    assert_eq!(report, serde_json::to_value(&bundle).unwrap());
    for (name, text) in &entries {
        for forbidden in [
            "/Users/dave",
            "dave@example.com",
            "daves-macbook.local",
            "super-secret-value-999",
            "sk-proj-1234567890",
            "alice:hunter2",
            "token=xyz",
        ] {
            assert!(!text.contains(forbidden), "{name} leaked {forbidden}");
        }
    }
}

#[test]
fn diagnostic_zip_leaves_out_parts_the_bundle_does_not_have_and_names_the_file_safely() {
    let mut bundle = build_problem_report(ProblemReportInput {
        request: ProblemReportRequest {
            category: ProblemReportCategory::Other,
            summary: "plain".into(),
            thread_id: None,
            include_diagnostics: false,
            include_thread_outline: false,
            include_redacted_transcript: false,
        },
        diagnostics: None,
        thread_outline: None,
        transcript_turns: Vec::new(),
        private_literals: PrivateLiterals::default(),
    });
    let bytes = crate::problem_report_zip::build_problem_report_zip(&bundle).unwrap();
    let names: Vec<String> = zip_entries(&bytes).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["README.md", "report.json"]);

    bundle.report_id = "GOAT-AB12/../../etc passwd".into();
    assert_eq!(
        crate::problem_report_zip::problem_report_zip_file_name(&bundle),
        "goat-diagnostics-GOAT-AB12-------etc-passwd.zip"
    );
    bundle.report_id = String::new();
    assert_eq!(
        crate::problem_report_zip::problem_report_zip_file_name(&bundle),
        "goat-diagnostics-report.zip"
    );
}

#[test]
fn the_client_and_the_host_clean_a_typed_text_the_same_way() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/report-text.json")).unwrap();
    for case in vectors["cases"].as_array().unwrap() {
        let scrubber = crate::problem_report_scrub::Scrubber::new(&PrivateLiterals::default());
        let mut counts = RedactionSummary::default();
        let once = scrubber.scrub_text(case["text"].as_str().unwrap(), &mut counts);
        assert_eq!(once, case["scrubbed"].as_str().unwrap());
        assert_eq!(
            scrubber.scrub_text(&once, &mut counts),
            once,
            "a second pass"
        );
    }
}

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const OLD_PHONE: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";

/// The texts of every form a report leaves in: both archives and the answer of the preview.
fn every_text(bundle: &ProblemReportBundle) -> Vec<(String, String)> {
    let mut texts =
        zip_entries(&crate::problem_report_zip::build_problem_report_zip(bundle).unwrap());
    texts.push(("report".into(), serde_json::to_string(bundle).unwrap()));
    let (share, zip) =
        crate::support_share::build_support_share(bundle.clone(), None, &[], str::to_owned)
            .unwrap();
    texts.extend(zip_entries(&zip));
    texts.push(("preview".into(), serde_json::to_string(&share).unwrap()));
    texts
}

fn report_of(summary: String, diagnostics: serde_json::Value) -> ProblemReportBundle {
    let mut input = ProblemReportInput {
        request: ProblemReportRequest {
            category: ProblemReportCategory::Broken,
            summary,
            thread_id: None,
            include_diagnostics: true,
            include_thread_outline: true,
            include_redacted_transcript: true,
        },
        diagnostics: Some(diagnostics),
        thread_outline: None,
        transcript_turns: Vec::new(),
        private_literals: PrivateLiterals::default(),
    };
    input
        .private_literals
        .identifiers
        .push("private-build".into());
    build_problem_report(input)
}

#[test]
fn a_report_keeps_commits_and_versions() {
    let bundle = report_of(
        format!("commit {COMMIT} broke version 1.2.3.4"),
        json!({
            "serverVersion": "0.1.1-nightly.20261228.2",
            "version": "1.2.3.4",
            "gitCommit": COMMIT,
            "shortCommit": "a483e7129b0c",
        }),
    );
    assert_eq!(
        bundle.summary,
        format!("commit {COMMIT} broke version 1.2.3.4")
    );
    let diagnostics = bundle.diagnostics.as_ref().unwrap();
    assert_eq!(diagnostics["serverVersion"], "0.1.1-nightly.20261228.2");
    assert_eq!(diagnostics["version"], "1.2.3.4");
    assert_eq!(diagnostics["gitCommit"], COMMIT);
    assert_eq!(diagnostics["shortCommit"], "a483e7129b0c");
    for (name, text) in every_text(&bundle) {
        if matches!(
            name.as_str(),
            "README.md" | "report.json" | "report" | "preview"
        ) {
            assert!(text.contains(COMMIT), "{name}: {text}");
            assert!(text.contains("version 1.2.3.4"), "{name}: {text}");
        }
    }
}

#[test]
fn a_report_names_an_old_iphone_and_a_list_of_ids_by_markers() {
    let bundle = report_of(
        format!(
            "udid {OLD_PHONE} left https://discord.com/channels/123456789012345678/987654321098765432"
        ),
        json!({
            "recentLogs": [{ "level": "warn", "message": format!("iPhone {OLD_PHONE}, ether 001122334455, [fe80::1]:8080") }],
            "deviceIds": ["Q0AF", OLD_PHONE],
            "channelIds": ["98765"],
            "wifiMac": "001122334455",
        }),
    );
    let diagnostics = bundle.diagnostics.as_ref().unwrap();
    let phone = diagnostics["deviceIds"][1].as_str().unwrap();
    assert!(phone.starts_with("[DEVICE_"), "{phone}");
    assert!(
        bundle.summary.starts_with(&format!("udid {phone} left")),
        "{}",
        bundle.summary
    );
    assert_eq!(
        diagnostics["recentLogs"][0]["message"],
        format!("iPhone {phone}, ether [MAC_1], [IP_1]:8080")
    );
    assert_eq!(diagnostics["wifiMac"], "[MAC_1]");
    for (name, text) in every_text(&bundle) {
        for id in [
            OLD_PHONE,
            "001122334455",
            "fe80::1",
            "98765\"",
            "Q0AF",
            "123456789012345678",
            "987654321098765432",
        ] {
            assert!(!text.contains(id), "{id} is left in {name}: {text}");
        }
    }
}

#[test]
fn a_value_that_can_be_a_key_or_an_address_is_not_kept_as_a_commit_or_version() {
    let live = "89abcdef0123456789abcdef0123456789abcde0";
    let held = goat2_secret_redaction::register_live_secret(live);
    let bundle = report_of(
        format!("bare {COMMIT}, token={COMMIT}, version 10.0.0.5, version 73.162.42.17"),
        json!({
            "commit": live,
            "version": "10.0.0.1",
            "osVersion": "73.162.42.17",
            "revision": "private-build",
            "gitSha": OLD_PHONE,
            "udid": OLD_PHONE,
        }),
    );
    drop(held);
    for (name, text) in every_text(&bundle) {
        for id in [
            COMMIT,
            live,
            OLD_PHONE,
            "10.0.0.5",
            "10.0.0.1",
            "73.162.42.17",
            "private-build",
        ] {
            assert!(!text.contains(id), "{id} is left in {name}: {text}");
        }
    }
}

#[test]
fn ids_in_a_list_inside_a_text_never_leave_in_any_file() {
    // No hex digits, so no digest or report id can hold them by chance.
    const IDS: [&str; 6] = ["Q01E", "Q0AF", "Q7ZT", "eng-private", "ops-hidden", "QX98"];
    let lists = [
        r#"deviceIds=["Q01E", "Q0AF"]"#,
        r#"Hub { device_ids: ["Q01E", "Q7ZT"] }"#,
        r#"{"channelIds":["98765","eng-private"]}"#,
        r#"{\"channelIds\":[\"ops-hidden\",\"98765\"]}"#,
        "deviceIds=[QX98, Q01E] counts=[123456789, 5]",
        r#"devices=2, deviceIds=["Q01E", "Q0AF"]"#,
        r#"{devices:2,channelIds:["ops-hidden"]}"#,
        "deviceIds=Q7ZT [offline]",
        "deviceIds=[Q01E -> offline, Q0AF -> online]",
        "deviceIds=Q01E=online,Q0AF=offline",
        "userIds=eng-private => failed",
        "userId=auth0|ops-hidden: timed out",
        "userIds=auth0|QX98: not found",
        r#"channelIds={0: "ops-hidden", 1: "eng-private"}"#,
        "channelIds={build-status: sent, eng-private: failed}",
        "userIds: ops-hidden: timed out, eng-private: error 500",
        r#"deviceIds={"Q01E-host": 3, "Q0AF-host": 4}"#,
        "channelIds=[slack=eng-private, discord=ops-hidden]",
        "deviceId=(name=Q7ZT98)",
    ];
    for list in lists {
        // The check of a share finds each of them by itself.
        assert!(
            !crate::support_share::verify_no_residual_leaks(list, &[], &str::to_owned),
            "{list}"
        );
    }
    let mut bundle = report_of(
        lists[0].into(),
        json!({ "recentLogs": lists.map(|list| json!({ "level": "warn", "message": list })) }),
    );
    let phone = bundle.summary.split('"').nth(1).unwrap().to_owned();
    assert!(phone.starts_with("[DEVICE_"), "{}", bundle.summary);
    let log = &bundle.diagnostics.as_ref().unwrap()["recentLogs"];
    assert!(
        log[1]["message"].as_str().unwrap().contains(&phone),
        "{log}"
    );
    let kept = log[4]["message"].as_str().unwrap();
    assert!(kept.ends_with("counts=[123456789, 5]"), "{kept}");
    // The same texts, when the report left them to the share.
    let clean = every_text(&bundle);
    bundle.diagnostics.as_mut().unwrap()["late"] = json!(lists);
    let (share, zip) =
        crate::support_share::build_support_share(bundle, None, &[], str::to_owned).unwrap();
    let mut texts = clean;
    texts.extend(zip_entries(&zip));
    texts.push((
        "late preview".into(),
        serde_json::to_string(&share).unwrap(),
    ));
    for (name, text) in &texts {
        for id in IDS {
            assert!(!text.contains(id), "{id} is left in {name}: {text}");
        }
    }
}

#[test]
fn a_report_scrubbed_twice_keeps_the_fields_beside_an_id() {
    let line = "deviceId=ABC123, counts=[123456789, 5], commit=a483e7129b0c";
    let bundle = report_of(
        line.into(),
        json!({ "recentLogs": [{ "level": "warn", "message": format!("devices=2, {line}") }] }),
    );
    let kept = "counts=[123456789, 5], commit=a483e7129b0c";
    assert_eq!(bundle.summary, format!("deviceId=[DEVICE_1], {kept}"));
    for (name, text) in every_text(&bundle) {
        if matches!(
            name.as_str(),
            "README.md" | "diagnostics.json" | "report" | "preview"
        ) {
            assert!(
                text.contains(&format!("devices=2, deviceId=[DEVICE_1], {kept}")),
                "{name}: {text}"
            );
        }
    }
}

#[test]
fn a_field_beside_ids_changes_nothing_else_in_a_report() {
    let bundle = report_of(
        "userIds=alice,status -> ok".into(),
        json!({
            "note": r#"{"channelId":{"type":"slack","name":"x"}}"#,
            "recentLogs": [
                { "level": "warn", "message": "userIds=alice [away], version: 1.2.3" },
                { "level": "warn", "message": "userIds: alice: timed out, retry: 3" },
                { "level": "warn", "message": "the type, name, version, status and retry of alice" },
            ],
        }),
    );
    let kept = "the type, name, version, status and retry of [PERSON_1]";
    assert_eq!(bundle.summary, "userIds=[PERSON_1],status -> ok");
    for (name, text) in every_text(&bundle) {
        assert!(!text.contains("alice"), "{name}: {text}");
        if matches!(
            name.as_str(),
            "README.md" | "diagnostics.json" | "report" | "preview"
        ) {
            assert!(text.contains(kept), "{name}: {text}");
        }
    }
}

#[test]
fn an_id_beside_a_note_is_replaced_in_the_lines_after_it() {
    let bundle = report_of(
        "retrying bobby in 5s".into(),
        json!({ "recentLogs": [
            { "level": "warn", "message": "userIds=alice,bobby (2 missing)" },
            { "level": "warn", "message": r#"channelIds={"ops-hidden": 3, "eng-private": 1}"# },
            { "level": "warn", "message": "posted to ops-hidden for bobby" },
        ] }),
    );
    for (name, text) in every_text(&bundle) {
        for id in ["alice", "bobby", "ops-hidden", "eng-private"] {
            assert!(!text.contains(id), "{id} is left in {name}: {text}");
        }
    }
}
