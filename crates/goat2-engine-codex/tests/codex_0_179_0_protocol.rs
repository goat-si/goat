//! Schema-conformance and deserialization regression tests for Codex `0.179.0` protocol additions
//! and changes (`0.167.0 -> 0.179.0`). Every wire sample is validated against the pinned
//! `codex-0.179.0` JSON Schema before being decoded through the driver's parsers.

mod support;

use goat2_contracts::{ThreadId, TurnItemBody, TurnItemStatus};
use goat2_engine_codex::items::{ItemContext, completed_item};
use goat2_engine_codex::protocol::client::{
    ThreadMetadataListResponse, TurnStatusWire, TurnsListResponse,
};
use goat2_engine_codex::protocol::server::{
    Notification, ParsedRequest, ServerRequest, ThreadItem, parse_notification,
    parse_server_request,
};
use goat2_engine_codex::realtime::RealtimeNotification;
use goat2_engine_codex::usage;
use serde_json::json;
use support::schema::SchemaBook;

#[test]
fn codex_0_179_0_schema_version_constant_matches_pinned_bundle() {
    assert_eq!(goat2_engine_codex::CODEX_SCHEMA_VERSION, "0.179.0");
    assert!(
        support::schema::bundle_path().is_file(),
        "pinned schema bundle must exist at {}",
        support::schema::bundle_path().display()
    );
}

#[test]
fn codex_0_179_0_error_codes_and_new_notifications_decode_without_drops_or_panics() {
    let mut book = SchemaBook::load();

    // New 0.179.0 CodexErrorInfo variant: `gatewaySpendLimitExceeded`.
    let gateway_spend_err = json!({
        "method": "error",
        "params": {
            "threadId": "thr_1",
            "turnId": "turn_1",
            "willRetry": true,
            "error": {
                "message": "Gateway spend limit exceeded",
                "codexErrorInfo": "gatewaySpendLimitExceeded",
                "additionalDetails": null
            }
        }
    });
    book.validate("ServerNotification", &gateway_spend_err)
        .expect("gatewaySpendLimitExceeded error notification is schema-valid");
    let parsed = parse_notification("error", gateway_spend_err["params"].clone());
    match parsed {
        Notification::Error(err) => {
            assert!(err.will_retry);
            assert_eq!(
                err.error.codex_error_info,
                Some(json!("gatewaySpendLimitExceeded"))
            );
        }
        other => panic!("expected Notification::Error, got {other:?}"),
    }

    // New 0.179.0 ServerNotification methods decode cleanly to Notification::Unknown.
    let sample_delta = json!({
        "method": "thread/sample/textDelta",
        "params": {
            "requestId": 7,
            "delta": "provisional text"
        }
    });
    book.validate("ServerNotification", &sample_delta)
        .expect("thread/sample/textDelta is schema-valid");
    assert_eq!(
        parse_notification("thread/sample/textDelta", sample_delta["params"].clone()),
        Notification::Unknown {
            method: "thread/sample/textDelta".into()
        }
    );

    let search_partial = json!({
        "method": "thread/search/partial",
        "params": {
            "requestId": "req-search-1",
            "data": []
        }
    });
    book.validate("ServerNotification", &search_partial)
        .expect("thread/search/partial is schema-valid");
    assert_eq!(
        parse_notification("thread/search/partial", search_partial["params"].clone()),
        Notification::Unknown {
            method: "thread/search/partial".into()
        }
    );
}

#[test]
fn codex_0_179_0_spend_control_unlimited_and_unit_fields_validate_and_decode() {
    let mut book = SchemaBook::load();

    let unlimited_notif = json!({
        "method": "account/rateLimits/updated",
        "params": {
            "rateLimits": {
                "limitId": "codex",
                "planType": "finserv",
                "primary": {
                    "usedPercent": 15,
                    "windowDurationMins": 300,
                    "resetsAt": 1_900_003_600
                },
                "individualLimit": {
                    "limit": "unlimited",
                    "used": "42.10",
                    "remainingPercent": 100,
                    "resetsAt": 1_900_090_000,
                    "unit": "usd"
                }
            }
        }
    });
    book.validate("ServerNotification", &unlimited_notif)
        .expect("unlimited SpendControlLimitSnapshot is schema-valid");
    let Notification::RateLimitsUpdated(snapshot) = parse_notification(
        "account/rateLimits/updated",
        unlimited_notif["params"].clone(),
    ) else {
        panic!("expected RateLimitsUpdated");
    };
    let windows = usage::windows(&snapshot);
    assert_eq!(
        windows.len(),
        1,
        "unlimited individualLimit must be omitted"
    );
    assert_eq!(windows[0].id, "primary");

    let finite_notif = json!({
        "method": "account/rateLimits/updated",
        "params": {
            "rateLimits": {
                "limitId": "codex",
                "planType": "law",
                "individualLimit": {
                    "limit": "200.00",
                    "used": "50.00",
                    "remainingPercent": 75,
                    "resetsAt": 1_900_090_000,
                    "unit": "usd"
                }
            }
        }
    });
    book.validate("ServerNotification", &finite_notif)
        .expect("finite SpendControlLimitSnapshot with unit is schema-valid");
    let Notification::RateLimitsUpdated(finite_snapshot) =
        parse_notification("account/rateLimits/updated", finite_notif["params"].clone())
    else {
        panic!("expected RateLimitsUpdated");
    };
    let finite_windows = usage::windows(&finite_snapshot);
    assert_eq!(finite_windows.len(), 1);
    assert_eq!(finite_windows[0].id, "individual");
    assert_eq!(finite_windows[0].used_percent, 25.0);
}

#[test]
fn codex_0_179_0_item_completed_and_thread_list_shapes_validate_and_decode() {
    let mut book = SchemaBook::load();
    let tid = ThreadId::new("thr_0179");
    let ctx = ItemContext {
        thread_id: &tid,
        codex_thread_id: "codex-thr-0179",
        turn_id: "turn_1",
        ordinal: 1,
        started_at_ms: Some(1_700_000_000_000),
        completed_at_ms: 1_700_000_001_000,
        root: Some("/workspace"),
    };

    // 1. AgentMessage with 0.179.0 `moderation` + ItemCompletedNotification `contentTokenCount`.
    let agent_completed = json!({
        "method": "item/completed",
        "params": {
            "threadId": "codex-thr-0179",
            "turnId": "turn_1",
            "completedAtMs": 1_700_000_001_000i64,
            "contentTokenCount": 42,
            "item": {
                "type": "agentMessage",
                "id": "msg_0179",
                "text": "Hello from 0.179.0",
                "phase": "final_answer",
                "moderation": {
                    "moderated": false,
                    "display": null,
                    "promptWellbeingResults": null
                }
            }
        }
    });
    book.validate("ServerNotification", &agent_completed)
        .expect("agentMessage with moderation + contentTokenCount is schema-valid");
    let Notification::ItemCompleted(notif) =
        parse_notification("item/completed", agent_completed["params"].clone())
    else {
        panic!("expected ItemCompleted");
    };
    let projected = completed_item(&notif.item, &ctx).expect("project agentMessage");
    assert!(matches!(
        projected.body,
        TurnItemBody::AssistantMessage { ref text, .. } if text == "Hello from 0.179.0"
    ));

    // 2. McpToolCall with 0.179.0 `environmentId`.
    let mcp_completed = json!({
        "method": "item/completed",
        "params": {
            "threadId": "codex-thr-0179",
            "turnId": "turn_1",
            "completedAtMs": 1_700_000_001_000i64,
            "item": {
                "type": "mcpToolCall",
                "id": "mcp_0179",
                "server": "goat",
                "tool": "goat_call",
                "status": "completed",
                "arguments": {"path": "thread.list", "args": {}},
                "environmentId": "env_remote_1",
                "result": {"content": [{"type": "text", "text": "ok"}]}
            }
        }
    });
    book.validate("ServerNotification", &mcp_completed)
        .expect("mcpToolCall with environmentId is schema-valid");
    let Notification::ItemCompleted(notif) =
        parse_notification("item/completed", mcp_completed["params"].clone())
    else {
        panic!("expected ItemCompleted");
    };
    let projected = completed_item(&notif.item, &ctx).expect("project mcpToolCall");
    assert_eq!(projected.status, TurnItemStatus::Completed);

    // 3. ImageGeneration with 0.179.0 `imageMetadata` (and required `result`/`fileId`).
    let img_completed = json!({
        "method": "item/completed",
        "params": {
            "threadId": "codex-thr-0179",
            "turnId": "turn_1",
            "completedAtMs": 1_700_000_001_000i64,
            "item": {
                "type": "imageGeneration",
                "id": "img_0179",
                "status": "completed",
                "result": "",
                "savedPath": "/tmp/out.png",
                "imageMetadata": {"width": 1024, "height": 1024}
            }
        }
    });
    book.validate("ServerNotification", &img_completed)
        .expect("imageGeneration with imageMetadata is schema-valid");
    let Notification::ItemCompleted(notif) =
        parse_notification("item/completed", img_completed["params"].clone())
    else {
        panic!("expected ItemCompleted");
    };
    let projected = completed_item(&notif.item, &ctx).expect("project imageGeneration");
    assert_eq!(projected.status, TurnItemStatus::Completed);

    // 4. ThreadTurnsListResponse (`v2/ThreadListTurn` + `itemsRevision` + `clientTurnId` + `metadata`).
    let turns_resp = json!({
        "data": [{
            "id": "turn_1",
            "clientTurnId": "run_0179",
            "rootTurnId": "turn_1",
            "status": "completed",
            "items": [],
            "itemsView": "summary",
            "error": null,
            "startedAt": 1_700_000_000,
            "completedAt": 1_700_000_005,
            "durationMs": 5000,
            "metadata": {
                "data": [{
                    "turnId": "turn_1",
                    "firstSeenOrdinal": 1,
                    "sourceItemId": "msg_0179",
                    "record": {
                        "type": "fileEdits",
                        "cwd": "/workspace",
                        "files": [{
                            "path": "src/lib.rs",
                            "added": 4,
                            "removed": 1,
                            "renamedTo": null
                        }]
                    }
                }],
                "nextCursor": "cur_meta_2"
            }
        }],
        "nextCursor": null,
        "backwardsCursor": null,
        "itemsRevision": "rev_0179_a"
    });
    book.validate("v2/ThreadTurnsListResponse", &turns_resp)
        .expect("ThreadTurnsListResponse with ThreadListTurn + itemsRevision is schema-valid");
    let decoded_turns: TurnsListResponse = serde_json::from_value(turns_resp).unwrap();
    assert_eq!(decoded_turns.data.len(), 1);
    assert_eq!(
        decoded_turns.data[0].client_turn_id.as_deref(),
        Some("run_0179")
    );
    assert_eq!(
        decoded_turns.data[0].status,
        Some(TurnStatusWire::Completed)
    );
    assert_eq!(
        decoded_turns.data[0]
            .metadata
            .as_ref()
            .and_then(|m| m.next_cursor.as_deref()),
        Some("cur_meta_2")
    );

    // 5. ThreadMetadataListResponse validates against 0.179.0 schema and decodes cleanly.
    let metadata_resp = json!({
        "data": [{
            "turnId": "turn_1",
            "firstSeenOrdinal": 2,
            "sourceItemId": null,
            "record": {
                "type": "fileEdits",
                "cwd": "/workspace",
                "files": [{
                    "path": "src/lib.rs",
                    "added": 4,
                    "removed": 1,
                    "renamedTo": null
                }]
            }
        }],
        "nextCursor": null,
        "unavailableTurnIds": []
    });
    book.validate("v2/ThreadMetadataListResponse", &metadata_resp)
        .expect("ThreadMetadataListResponse is schema-valid");
    let decoded_meta: ThreadMetadataListResponse = serde_json::from_value(metadata_resp).unwrap();
    assert_eq!(decoded_meta.data.len(), 1);
    assert!(decoded_meta.unavailable_turn_ids.is_empty());

    // 6. ThreadItemsReadResponse (`v2/ThreadListEntry` with `outputDeferred` + `ThreadListItem`).
    let items_read_resp = json!({
        "data": [{
            "turnId": "turn_1",
            "startedAtMs": 1_700_000_000_000i64,
            "completedAtMs": 1_700_000_001_000i64,
            "outputDeferred": false,
            "item": {
                "type": "imageGeneration",
                "id": "img_deferred_1",
                "status": "completed",
                "imageRef": {
                    "turnId": "turn_1",
                    "itemId": "img_deferred_1",
                    "index": 0,
                    "width": 512,
                    "height": 512,
                    "sourceKey": null
                },
                "imageMetadata": {"format": "png"}
            }
        }]
    });
    book.validate("v2/ThreadItemsReadResponse", &items_read_resp)
        .expect("ThreadItemsReadResponse with ThreadListEntry is schema-valid");
    let raw_item = items_read_resp["data"][0]["item"].clone();
    let native: ThreadItem = serde_json::from_value(raw_item).expect("decode ThreadListItem");
    assert_eq!(native.id(), Some("img_deferred_1"));
}

#[test]
fn codex_0_179_0_realtime_items_and_elicitation_environment_id_validate_and_decode() {
    let mut book = SchemaBook::load();

    // 1. ThreadRealtimeItem::frame with `observedAtMs` and `channels.voice_transcript`.
    let rt_frame = json!({
        "method": "thread/realtime/item/completed",
        "params": {
            "threadId": "thr_rt_1",
            "item": {
                "id": "rt_item_1",
                "realtimeSessionId": "rt_sess_1",
                "observedAtMs": 1_700_000_002_000i64,
                "type": "frame",
                "channels": {
                    "voice_transcript": {
                        "role": "assistant",
                        "text": "Spoken reply from 0.179.0"
                    }
                }
            }
        }
    });
    book.validate("ServerNotification", &rt_frame)
        .expect("ThreadRealtimeItem frame with observedAtMs is schema-valid");
    let parsed_frame =
        parse_notification("thread/realtime/item/completed", rt_frame["params"].clone());
    assert_eq!(
        parsed_frame,
        Notification::Realtime(RealtimeNotification::ItemTranscript {
            thread_id: "thr_rt_1".into(),
            item_id: "rt_item_1".into(),
            role: "assistant".into(),
            text: "Spoken reply from 0.179.0".into(),
            done: true,
        })
    );

    // 2. ThreadRealtimeItem::turnInputAccepted and sessionInputSaved skip cleanly without errors.
    let rt_handoff = json!({
        "method": "thread/realtime/item/completed",
        "params": {
            "threadId": "thr_rt_1",
            "item": {
                "id": "rt_item_2",
                "realtimeSessionId": "rt_sess_1",
                "observedAtMs": 1_700_000_003_000i64,
                "type": "turnInputAccepted",
                "handoff_id": "ho_1",
                "input": "run tests",
                "input_item_id": "in_1",
                "mode": "start",
                "source_event_ids": ["ev_1"],
                "turn_id": "turn_2"
            }
        }
    });
    book.validate("ServerNotification", &rt_handoff)
        .expect("ThreadRealtimeItem turnInputAccepted is schema-valid");
    assert_eq!(
        parse_notification(
            "thread/realtime/item/completed",
            rt_handoff["params"].clone()
        ),
        Notification::Unknown {
            method: "thread/realtime/item/completed".into()
        }
    );

    let rt_saved = json!({
        "method": "thread/realtime/item/completed",
        "params": {
            "threadId": "thr_rt_1",
            "item": {
                "id": "rt_item_3",
                "realtimeSessionId": "rt_sess_1",
                "type": "sessionInputSaved",
                "input": "saved tail",
                "input_item_id": "in_2",
                "reason": "sessionEnd",
                "source_event_ids": ["ev_2"]
            }
        }
    });
    book.validate("ServerNotification", &rt_saved)
        .expect("ThreadRealtimeItem sessionInputSaved is schema-valid");
    assert_eq!(
        parse_notification("thread/realtime/item/completed", rt_saved["params"].clone()),
        Notification::Unknown {
            method: "thread/realtime/item/completed".into()
        }
    );

    // 3. McpServerElicitationRequestParams with 0.179.0 `environmentId`.
    let elicitation = json!({
        "id": 42,
        "method": "mcpServer/elicitation/request",
        "params": {
            "threadId": "thr_1",
            "turnId": "turn_1",
            "serverName": "goat",
            "environmentId": "env_remote_1",
            "mode": "form",
            "message": "Confirm tool action",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "approval": {
                        "type": "string",
                        "enum": ["once", "always"]
                    }
                },
                "required": ["approval"]
            }
        }
    });
    book.validate("ServerRequest", &elicitation)
        .expect("McpServerElicitationRequestParams with environmentId is schema-valid");
    let parsed_req = parse_server_request(
        "mcpServer/elicitation/request",
        elicitation["params"].clone(),
    );
    assert!(matches!(
        parsed_req,
        ParsedRequest::Known(ref req) if matches!(req.as_ref(), ServerRequest::Elicitation(p) if p.server_name == "goat")
    ));
}
