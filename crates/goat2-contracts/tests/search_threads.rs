//! search_threads (P5-S): the frame's and the answer's bounds, refused by serde and the schema
//! alike (lane C review P2s), and a worst-case answer far under the host frame cap.

use goat2_contracts::limits::HOST_FRAME_MAX_BYTES;
use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::{Value, json};

fn frame(extra: Value) -> Value {
    let mut f = json!({"type":"search_threads","reqId":"r","clientRequestId":"k","query":"plover"});
    for (k, v) in extra.as_object().unwrap() {
        f[k] = v.clone();
    }
    f
}

fn hit(title: &str, snippet: &str) -> Value {
    json!({"threadId":"t","title":title,"status":"idle","updatedAt":"2026-12-01T00:00:00Z",
        "archived":false,"source":"assistant","snippet":snippet})
}

fn answer(matches: Vec<Value>) -> Value {
    json!({"type":"command_result","reqId":"r","ok":true,"value":{"searchThreads":{
        "matches":matches,"total":1,"hasMore":false,"nextOffset":null,"truncated":false,
        "indexComplete":true}}})
}

#[test]
fn optional_search_hit_metadata_is_nonnull_and_backward_compatible() {
    let validator =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    let old = answer(vec![hit("thread", "snippet")]);
    assert!(validator.is_valid(&old));
    assert!(serde_json::from_value::<HostFrame>(old).is_ok());
    for field in ["kind", "sideChat", "hostName"] {
        let mut item = hit("thread", "snippet");
        item[field] = Value::Null;
        let bad = answer(vec![item]);
        assert!(!validator.is_valid(&bad), "schema accepted null {field}");
        assert!(
            serde_json::from_value::<HostFrame>(bad).is_err(),
            "serde accepted null {field}"
        );
    }
    for kind in ["bot", "worker", "user"] {
        let mut item = hit("thread", "snippet");
        item["kind"] = json!(kind);
        item["sideChat"] = json!(true);
        item["hostName"] = json!("Mac Studio");
        let value = answer(vec![item]);
        assert!(validator.is_valid(&value));
        let parsed: HostFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    }
}

#[test]
fn bad_search_frames_and_answers_are_refused_by_serde_and_schema() {
    let client =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    let host =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    let ids: Vec<String> = (0..201).map(|n| format!("p{n}")).collect();
    for bad in [
        frame(json!({"limit": null})),
        frame(json!({"projectIds": null})),
        frame(json!({"includeArchived": null})),
        frame(json!({"titlesOnly": null})),
        frame(json!({"kinds": null})),
        frame(json!({"kinds": ["unknown"]})),
        frame(json!({"kinds": vec!["user"; 11]})),
        frame(json!({"excludeSideChats": null})),
        frame(json!({"offset": null})),
        frame(json!({"hosts": null})),
        frame(json!({"hosts": []})),
        frame(json!({"hosts": [""]})),
        frame(json!({"hosts": ["   "]})),
        frame(json!({"hosts": ["x".repeat(129)]})),
        frame(json!({"hosts": vec!["peer"; 33]})),
        frame(json!({"query": ""})),
        frame(json!({"query": "   "})),
        frame(json!({"query": "x".repeat(201)})),
        frame(json!({"projectIds": ids})),
        frame(json!({"limit": 0})),
        frame(json!({"limit": 51})),
    ] {
        assert!(!client.is_valid(&bad), "schema accepted {bad}");
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "serde accepted {bad}"
        );
    }
    // The documented residual, shared with MCP thread.search (SearchQuery): the schema cannot say
    // "2 UTF-16 units after trimming", so one character passes it while serde refuses it.
    let one = frame(json!({"query": "a"}));
    assert!(client.is_valid(&one));
    assert!(serde_json::from_value::<ClientFrame>(one).is_err());
    // The bounds themselves pass both.
    let ids: Vec<String> = (0..200).map(|n| format!("p{n}")).collect();
    for good in [
        frame(json!({"query": "ab", "limit": 1})),
        frame(json!({"query": "ab", "kinds": ["user"], "excludeSideChats": true})),
        frame(json!({"query": "ab", "kinds": [], "excludeSideChats": false})),
        frame(json!({"query": "ab", "hosts": ["dev-mac-studio", "dev-linux"]})),
        frame(json!({"query": "x".repeat(200), "limit": 50, "projectIds": ids})),
    ] {
        assert!(client.is_valid(&good), "schema refused {good}");
        assert!(
            serde_json::from_value::<ClientFrame>(good.clone()).is_ok(),
            "serde refused {good}"
        );
    }
    let ok = hit("t", "s");
    for bad in [
        answer(vec![ok.clone(); 51]),
        answer(vec![hit(&"x".repeat(201), "s")]),
        answer(vec![hit("t", &"x".repeat(241))]),
    ] {
        assert!(
            !host.is_valid(&bad),
            "schema accepted an answer out of bounds"
        );
        assert!(
            serde_json::from_value::<HostFrame>(bad).is_err(),
            "serde accepted an answer out of bounds"
        );
    }
    let edge = answer(vec![hit(&"x".repeat(200), &"x".repeat(240)); 50]);
    assert!(host.is_valid(&edge));
    assert!(serde_json::from_value::<HostFrame>(edge).is_ok());

    // unavailableHosts: absent-only, bounded, round-trips offline & timed_out.
    let mut with_unavailable = answer(vec![hit("t", "s")]);
    with_unavailable["value"]["searchThreads"]["unavailableHosts"] = json!([
        {"host": "dev-1", "name": "Mac Studio", "reason": "offline"},
        {"host": "dev-2", "name": "Linux Box", "reason": "timed_out"}
    ]);
    assert!(host.is_valid(&with_unavailable));
    let parsed_unavail: HostFrame = serde_json::from_value(with_unavailable.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(parsed_unavail).unwrap(),
        with_unavailable
    );

    let mut bad_null_unavail = answer(vec![hit("t", "s")]);
    bad_null_unavail["value"]["searchThreads"]["unavailableHosts"] = Value::Null;
    assert!(!host.is_valid(&bad_null_unavail));
    assert!(serde_json::from_value::<HostFrame>(bad_null_unavail).is_err());

    let mut bad_reason_unavail = answer(vec![hit("t", "s")]);
    bad_reason_unavail["value"]["searchThreads"]["unavailableHosts"] =
        json!([{"host": "dev-1", "name": "Mac Studio", "reason": "unknown"}]);
    assert!(!host.is_valid(&bad_reason_unavail));
    assert!(serde_json::from_value::<HostFrame>(bad_reason_unavail).is_err());

    let mut bad_blank_host_unavail = answer(vec![hit("t", "s")]);
    bad_blank_host_unavail["value"]["searchThreads"]["unavailableHosts"] =
        json!([{"host": "   ", "name": "Mac Studio", "reason": "offline"}]);
    assert!(!host.is_valid(&bad_blank_host_unavail));
    assert!(serde_json::from_value::<HostFrame>(bad_blank_host_unavail).is_err());
}

#[test]
fn a_worst_case_search_answer_stays_far_under_the_host_frame_cap() {
    // 50 hits; each title 200 four-byte characters, snippet 120 astral characters (240 UTF-16
    // units), and ids, times and project at sizes far past what the host writes.
    let long = "😀".repeat(200);
    let snippet = "😀".repeat(120);
    let id = "i".repeat(256);
    let one = json!({"threadId":id,"projectId":id,"title":long,"status":"needs_you",
        "updatedAt":"2026-12-01T00:00:00.123456789Z","archived":true,"source":"assistant",
        "snippet":snippet,"messageId":id,"messageCreatedAt":"2026-12-01T00:00:00.123456789Z",
        "runId":id});
    let frame: HostFrame = serde_json::from_value(answer(vec![one; 50])).unwrap();
    let bytes = serde_json::to_vec(&frame).unwrap().len();
    assert!(bytes < HOST_FRAME_MAX_BYTES / 64, "{bytes} bytes");
}

#[test]
fn w4_1_scope_filter_and_context_fields_are_bounded_by_serde_and_schema_alike() {
    let client =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    let host =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    let good = frame(json!({
        "scope": "subtree", "threadId": "t1", "since": "2026-12-01", "until": "2026-12-08T00:00:00Z",
        "roles": ["user", "assistant"], "hitsPerThread": 20, "contextMessages": 3,
    }));
    assert!(client.is_valid(&good), "{good}");
    assert!(serde_json::from_value::<ClientFrame>(good).is_ok());
    for bad in [
        frame(json!({"scope": null})),
        frame(json!({"scope": "everything"})),
        frame(json!({"threadId": null})),
        frame(json!({"hitsPerThread": 0})),
        frame(json!({"hitsPerThread": 21})),
        frame(json!({"contextMessages": 4})),
        frame(json!({"roles": []})),
        frame(json!({"roles": ["tool"]})),
        frame(json!({"since": "   "})),
        frame(json!({"until": "x".repeat(65)})),
    ] {
        assert!(!client.is_valid(&bad), "schema accepted {bad}");
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "serde accepted {bad}"
        );
    }
    let line = |text: &str| json!({"messageId":"m","role":"user","createdAt":"2026-12-01T00:00:00Z","text":text});
    let mut with_context = hit("thread", "snippet");
    with_context["context"] = json!({"before": [line("before")], "after": [line("after")]});
    let mut value = answer(vec![with_context]);
    value["value"]["searchThreads"]["localOnly"] = json!(true);
    assert!(host.is_valid(&value), "{value}");
    let parsed: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    for context in [
        json!({"before": [line(&"x".repeat(161))], "after": []}),
        json!({"before": [line("a"), line("b"), line("c"), line("d")], "after": []}),
        json!(null),
    ] {
        let mut item = hit("thread", "snippet");
        item["context"] = context;
        let bad = answer(vec![item]);
        assert!(!host.is_valid(&bad), "schema accepted {bad}");
        assert!(
            serde_json::from_value::<HostFrame>(bad.clone()).is_err(),
            "serde accepted {bad}"
        );
    }
}
