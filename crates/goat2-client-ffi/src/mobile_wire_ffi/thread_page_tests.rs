//! Red-first unit tests for `wire_project_thread_page_json` (`R-17C`).

use super::wire_project_thread_page_json;
use crate::mobile_wire_ffi::FfiMobileWireError;
use serde_json::{Value, json};

fn project(raw: Value, opts: Option<Value>) -> Value {
    let out = wire_project_thread_page_json(raw.to_string(), opts.map(|v| v.to_string()))
        .expect("projection should succeed");
    serde_json::from_str(&out).expect("projected output must be valid JSON")
}

#[test]
fn rejects_empty_and_malformed_json_and_options() {
    for bad in ["", "   ", "{not json", "[]", "42", "null", "\"str\""] {
        let err = wire_project_thread_page_json(bad.into(), None).unwrap_err();
        assert!(
            matches!(err, FfiMobileWireError::InvalidJson { .. }),
            "expected InvalidJson for {bad:?}, got {err:?}"
        );
    }

    let valid_empty = json!({ "lines": [] }).to_string();
    for bad_opts in ["{bad", "[]", "123", r#"{"order":"sideways"}"#] {
        let err =
            wire_project_thread_page_json(valid_empty.clone(), Some(bad_opts.into())).unwrap_err();
        assert!(
            matches!(err, FfiMobileWireError::InvalidJson { .. }),
            "expected InvalidJson for options {bad_opts:?}, got {err:?}"
        );
    }
}

#[test]
fn projects_empty_page_cleanly() {
    let empty = project(json!({}), None);
    assert_eq!(empty["schemaVersion"], 1);
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["hasMore"], false);
    assert!(empty["nextBefore"].is_null());
    assert_eq!(empty["status"], "empty");
    assert_eq!(empty["cursors"]["nextAction"], "exhausted");
    assert_eq!(empty["metadata"]["projectedItemCount"], 0);
    assert_eq!(empty["metadata"]["hasOpenRun"], false);

    // Blank options string treated as default options.
    let raw_out = wire_project_thread_page_json(
        json!({ "lines": [], "hasMore": false }).to_string(),
        Some("   ".into()),
    )
    .expect("blank options should succeed");
    let parsed: Value = serde_json::from_str(&raw_out).unwrap();
    assert_eq!(parsed["status"], "empty");
    assert_eq!(parsed["items"], json!([]));
}

#[test]
fn sorts_dedups_inputs_attributes_roles_and_tracks_runs_and_read_receipts() {
    let page = json!({
        "type": "page",
        "reqId": "req-1",
        "threadId": "thr_abc",
        "machine": { "nodeId": "550e8400-e29b-41d4-a716-446655440000", "name": "Mac Studio" },
        "hasMore": true,
        "slashCommands": [
            { "name": "/review", "description": "Review changes" },
            { "name": "review", "description": "Duplicate ignored" },
            { "name": "plan", "input": { "hint": "Draft a plan" } }
        ],
        "lines": [
            // Intentionally out-of-order seqs to prove stable ascending seq sort
            {
                "seq": 15,
                "at": "2026-12-21T10:00:05.000Z",
                "type": "run.finished",
                "runId": "run-1",
                "outcome": "completed"
            },
            {
                "seq": 10,
                "at": "2026-12-21T10:00:00.000Z",
                "type": "input.accepted",
                "inputId": "in-human",
                "from": { "kind": "user" },
                "createdBy": "user",
                "text": "Fix the build",
                "attachments": [{ "id": "att-1", "name": "log.txt", "mimeType": "text/plain" }],
                "contextRecords": [{ "mentionId": "ctx-1" }]
            },
            {
                "seq": 11,
                "at": "2026-12-21T10:00:00.500Z",
                "type": "input.accepted",
                "inputId": "in-cancelled",
                "from": { "kind": "user" },
                "text": "Never mind"
            },
            {
                "seq": 11,
                "at": "2026-12-21T10:00:00.600Z",
                "type": "input.cancelled",
                "inputId": "in-cancelled"
            },
            {
                "seq": 12,
                "at": "2026-12-21T10:00:01.000Z",
                "type": "run.started",
                "runId": "run-1",
                "inputIds": ["in-human"]
            },
            {
                "seq": 13,
                "at": "2026-12-21T10:00:01.200Z",
                "type": "item.completed",
                "runId": "run-1",
                "item": {
                    "id": "item-u1",
                    "type": "user_message",
                    "messageId": "in-human",
                    "text": "Fix the build"
                }
            },
            {
                "seq": 14,
                "at": "2026-12-21T10:00:03.000Z",
                "type": "item.completed",
                "runId": "run-1",
                "item": {
                    "id": "item-cmd",
                    "type": "command_execution",
                    "input": "cargo test",
                    "output": "ok",
                    "exitCode": 0
                }
            },
            {
                "seq": 14,
                "at": "2026-12-21T10:00:04.000Z",
                "type": "item.completed",
                "runId": "run-1",
                "item": {
                    "id": "item-a1",
                    "type": "assistant_message",
                    "messageId": "msg-a1",
                    "text": "All tests pass.",
                    "streaming": true
                }
            },
            // Same-run mirrored user.notified should be deduplicated against assistant_message
            {
                "seq": 14,
                "at": "2026-12-21T10:00:04.500Z",
                "type": "user.notified",
                "runId": "run-1",
                "kind": "result",
                "text": "All tests pass."
            },
            // Placeholder user.notified should be suppressed
            {
                "seq": 14,
                "at": "2026-12-21T10:00:04.700Z",
                "type": "user.notified",
                "runId": "run-1",
                "kind": "ack",
                "text": "NO_REPLY"
            }
        ]
    });

    let out = project(page.clone(), None);
    assert_eq!(out["hasMore"], true);
    assert_eq!(out["nextBefore"], 10);
    assert_eq!(out["status"], "idle");
    assert_eq!(out["cursors"]["minSeq"], 10);
    assert_eq!(out["cursors"]["maxSeq"], 15);
    assert_eq!(out["cursors"]["nextAction"], "read_local_before");
    assert_eq!(out["metadata"]["threadId"], "thr_abc");
    assert_eq!(out["metadata"]["reqId"], "req-1");
    assert_eq!(out["metadata"]["machine"]["name"], "Mac Studio");
    assert_eq!(out["metadata"]["hasOpenRun"], false);
    assert_eq!(out["metadata"]["sawRunLifecycle"], true);
    assert_eq!(
        out["metadata"]["runBoundaries"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        out["metadata"]["slashCommands"].as_array().unwrap().len(),
        2
    );
    assert_eq!(out["metadata"]["slashCommands"][0]["name"], "review");

    let items = out["items"].as_array().unwrap();
    // Should contain: user_message (echo covering in-human), command_execution, assistant_message
    assert_eq!(items.len(), 3, "items: {items:?}");
    assert_eq!(items[0]["id"], "in-human");
    assert_eq!(items[0]["role"], "human");
    assert_eq!(items[0]["isHuman"], true);
    assert!(items[0]["readAtMs"].as_i64().is_some());
    assert_eq!(items[0]["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(items[0]["contextRecordMentionIds"], json!(["ctx-1"]));

    assert_eq!(items[1]["id"], "item-cmd");
    assert_eq!(items[1]["isWorkItem"], true);

    assert_eq!(items[2]["id"], "item-a1");
    assert_eq!(items[2]["role"], "assistant");
    // Finished run must clear stale streaming=true
    assert_eq!(items[2]["streaming"], false);

    // includeWorkItems=false + order=newest_first
    let filtered = project(
        page,
        Some(json!({ "includeWorkItems": false, "order": "newest_first" })),
    );
    let f_items = filtered["items"].as_array().unwrap();
    assert_eq!(f_items.len(), 2);
    assert_eq!(f_items[0]["id"], "item-a1");
    assert_eq!(f_items[1]["id"], "in-human");
}

#[test]
fn projects_requests_resolutions_codex_hooks_and_inherited_pagination() {
    let page = json!({
        "page": {
            "threadId": "thr_child",
            "hasMore": false,
            "inheritedHistory": {
                "status": "resolved",
                "segments": [
                    {
                        "lines": [
                            { "seq": 1, "type": "run.started", "runId": "parent-open-run" },
                            {
                                "seq": 2,
                                "type": "item.completed",
                                "runId": "parent-open-run",
                                "item": { "id": "p-1", "type": "assistant_message", "text": "From parent" }
                            }
                        ]
                    }
                ],
                "nextCursor": {
                    "v": 1,
                    "threadId": "thr_parent",
                    "epoch": "ep-1",
                    "lineageHash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "segment": 0,
                    "through": 1
                }
            },
            "lines": [
                {
                    "seq": 1,
                    "type": "request.opened",
                    "requestId": "req-appr-1",
                    "itemId": "item-appr-1",
                    "kind": "approval",
                    "summary": "Run cargo clippy",
                    "item": {
                        "requestKind": "command",
                        "options": [
                            { "decision": "accept", "label": "Allow" },
                            { "decision": "acceptAlways", "label": "Always" }
                        ]
                    }
                },
                {
                    "seq": 2,
                    "type": "request.opened",
                    "requestId": "req-hooks-1",
                    "kind": "approval",
                    "summary": "Codex hooks review",
                    "item": { "requestKind": "codex-hooks" }
                },
                {
                    "seq": 3,
                    "type": "request.opened",
                    "requestId": "req-q-1",
                    "kind": "question",
                    "summary": "Pick target",
                    "item": {
                        "questions": [
                            { "id": "q1", "question": "Platform?", "allowCustomAnswer": true }
                        ]
                    }
                },
                {
                    "seq": 4,
                    "type": "request.resolved",
                    "requestId": "req-appr-1",
                    "outcome": "acceptAlways"
                }
            ]
        }
    });

    let out = project(page, None);
    // Mid-run fork in inheritedHistory MUST NOT leave child thread with hasOpenRun=true!
    assert_eq!(out["metadata"]["hasOpenRun"], false);
    assert_eq!(out["status"], "idle");
    // P0-10: local hasMore is false, oldestSeq == 1, yet inheritedHistory.nextCursor keeps hasMore=true!
    assert_eq!(out["hasMore"], true);
    assert!(out["nextBefore"].is_null());
    assert_eq!(out["cursors"]["hasMoreLocal"], false);
    assert_eq!(out["cursors"]["hasMoreInherited"], true);
    assert_eq!(out["cursors"]["nextAction"], "read_inherited_cursor");
    assert_eq!(
        out["cursors"]["nextInheritedCursor"]["threadId"],
        "thr_parent"
    );

    // Only req-q-1 remains open and actionable; req-appr-1 was resolved and req-hooks-1 is notice-only!
    assert_eq!(out["metadata"]["pendingRequestIds"], json!(["req-q-1"]));
    let items = out["items"].as_array().unwrap();
    assert_eq!(items[0]["fromInheritedHistory"], true);
    assert_eq!(items[0]["text"], "From parent");

    let resolved_appr = items
        .iter()
        .find(|it| it["hostRequestId"] == "req-appr-1")
        .unwrap();
    assert_eq!(resolved_appr["resolution"]["state"], "approved");
    assert_eq!(resolved_appr["resolution"]["acceptAlways"], true);
    assert_eq!(resolved_appr["resolved"], true);
}

#[test]
fn handles_streaming_override_open_run_and_legacy_flat_lines() {
    let open_page = json!({
        "lines": [
            { "seq": 1, "type": "user", "text": "hello" },
            { "seq": 2, "type": "run.started", "runId": "r-live" }
        ]
    });
    let live = project(
        open_page,
        Some(json!({ "activeMarkdownOverride": "Streaming answer..." })),
    );
    assert_eq!(live["status"], "running");
    assert_eq!(live["metadata"]["hasOpenRun"], true);
    let items = live["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["role"], "human");
    assert_eq!(items[0]["text"], "hello");
    assert_eq!(items[1]["id"], "streaming-tail");
    assert_eq!(items[1]["streaming"], true);
    assert_eq!(items[1]["text"], "Streaming answer...");

    // Finished run must NOT synthesize a stale streaming tail.
    let done_page = json!({
        "lines": [
            { "seq": 1, "type": "run.started", "runId": "r-done" },
            { "seq": 2, "type": "run.finished", "runId": "r-done", "outcome": "completed" }
        ]
    });
    let done = project(
        done_page,
        Some(json!({ "activeMarkdownOverride": "Stale delta" })),
    );
    assert_eq!(done["status"], "idle");
    assert_eq!(done["items"].as_array().unwrap().len(), 0);
}
