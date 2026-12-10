use super::*;
use serde_json::json;

fn parse(value: Value) -> WireEvent {
    match parse_line(&value.to_string()) {
        Ok(event) => event,
        Err(error) => panic!("{value} did not parse: {error}"),
    }
}

#[test]
fn init_carries_the_chat_id_and_model() {
    let event = parse(
        json!({"type":"system","subtype":"init","apiKeySource":"login","cwd":"/w","session_id":"chat-1","model":"Claude 4 Sonnet","permissionMode":"default"}),
    );
    assert_eq!(
        event,
        WireEvent::SystemInit(SystemInit {
            session_id: Some("chat-1".into()),
            model: Some("Claude 4 Sonnet".into()),
            cwd: Some("/w".into()),
            permission_mode: Some("default".into()),
            api_key_source: Some("login".into()),
        })
    );
}

#[test]
fn only_timestamped_assistant_records_without_a_model_call_are_deltas() {
    let delta = parse(
        json!({"type":"assistant","timestamp_ms":1,"message":{"role":"assistant","content":[{"type":"text","text":"Hel"}]},"session_id":"c"}),
    );
    assert_eq!(delta, WireEvent::AssistantDelta { text: "Hel".into() });
    let buffered = parse(
        json!({"type":"assistant","timestamp_ms":2,"model_call_id":"m1","message":{"content":[{"type":"text","text":"Hello"}]}}),
    );
    assert_eq!(
        buffered,
        WireEvent::AssistantBuffered {
            text: "Hello".into()
        }
    );
    let final_message = parse(
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"Hello"},{"type":"image","text":"x"}]}}),
    );
    assert_eq!(
        final_message,
        WireEvent::AssistantBuffered {
            text: "Hello".into()
        }
    );
}

#[test]
fn thinking_deltas_and_completion() {
    assert_eq!(
        parse(json!({"type":"thinking","subtype":"delta","text":"hmm"})),
        WireEvent::ThinkingDelta { text: "hmm".into() }
    );
    assert_eq!(
        parse(json!({"type":"thinking","subtype":"completed"})),
        WireEvent::ThinkingCompleted
    );
}

#[test]
fn tool_results_inside_the_tool_body() {
    let started = parse(
        json!({"type":"tool_call","subtype":"started","call_id":"t1","tool_call":{"readToolCall":{"args":{"path":"a.txt"}}}}),
    );
    let WireEvent::ToolStarted(call) = started else {
        panic!("not started")
    };
    assert_eq!(
        (
            call.call_id.as_str(),
            call.name.as_str(),
            call.wire_kind.as_str()
        ),
        ("t1", "read", "readToolCall")
    );
    assert_eq!(call.args, json!({"path":"a.txt"}));
    assert_eq!(call.result, None);

    let completed = parse(
        json!({"type":"tool_call","subtype":"completed","call_id":"t1","tool_call":{"readToolCall":{"args":{"path":"a.txt"},"result":{"success":{"content":"hi","totalLines":1}}}}}),
    );
    let WireEvent::ToolCompleted(call) = completed else {
        panic!("not completed")
    };
    assert_eq!(
        call.result,
        Some(ToolResult::Success(json!({"content":"hi","totalLines":1})))
    );

    let failed = parse(
        json!({"type":"tool_call","subtype":"completed","call_id":"t2","tool_call":{"shellToolCall":{"args":{"command":"false"},"result":{"error":{"message":"denied"}}}}}),
    );
    let WireEvent::ToolCompleted(call) = failed else {
        panic!("not completed")
    };
    assert_eq!(
        call.result,
        Some(ToolResult::Failure {
            message: Some("denied".into()),
            value: json!({"message":"denied"})
        })
    );
}

#[test]
fn tool_results_at_the_top_level() {
    let ok = parse(
        json!({"type":"tool_call","subtype":"completed","call_id":"c2","tool_call":{"shellToolCall":{"args":{"command":"npm test"}}},"result":{"success":true,"shellToolCall":{"output":"All tests passed","exitCode":0}}}),
    );
    let WireEvent::ToolCompleted(call) = ok else {
        panic!("not completed")
    };
    assert_eq!(call.name, "shell");
    assert_eq!(
        call.result,
        Some(ToolResult::Success(
            json!({"output":"All tests passed","exitCode":0})
        ))
    );

    let bad = parse(
        json!({"type":"tool_call","subtype":"completed","call_id":"c3","tool_call":{"editToolCall":{"args":{"path":"x"}}},"result":{"success":false,"error":"file is read-only"}}),
    );
    let WireEvent::ToolCompleted(call) = bad else {
        panic!("not completed")
    };
    assert_eq!(
        call.result,
        Some(ToolResult::Failure {
            message: Some("file is read-only".into()),
            value: json!({})
        })
    );
}

#[test]
fn function_tools_take_their_name_and_parse_string_arguments() {
    let event = parse(
        json!({"type":"tool_call","subtype":"started","call_id":"f1","tool_call":{"function":{"name":"web_search","arguments":"{\"q\":\"rust\"}"}}}),
    );
    let WireEvent::ToolStarted(call) = event else {
        panic!("not started")
    };
    assert_eq!(
        (call.name.as_str(), call.wire_kind.as_str()),
        ("web_search", "function")
    );
    assert_eq!(call.args, json!({"q":"rust"}));
    let raw = parse(
        json!({"type":"tool_call","subtype":"started","call_id":"f2","tool_call":{"function":{"name":"x","arguments":"not json"}}}),
    );
    let WireEvent::ToolStarted(call) = raw else {
        panic!("not started")
    };
    assert_eq!(call.args, json!("not json"));
}

#[test]
fn result_carries_answer_usage_and_errors() {
    let event = parse(
        json!({"type":"result","subtype":"success","duration_ms":1234,"duration_api_ms":1200,"is_error":false,"result":"Done.","session_id":"chat-1","request_id":"r1","usage":{"inputTokens":10,"outputTokens":5,"cacheReadTokens":3,"cache_write_tokens":2,"reasoningTokens":1}}),
    );
    assert_eq!(
        event,
        WireEvent::Result(ResultEvent {
            subtype: "success".into(),
            is_error: false,
            result: Some("Done.".into()),
            session_id: Some("chat-1".into()),
            request_id: Some("r1".into()),
            duration_ms: Some(1234),
            usage: Some(WireUsage {
                input_tokens: Some(10),
                output_tokens: Some(5),
                cache_read_tokens: Some(3),
                cache_write_tokens: Some(2),
                reasoning_tokens: Some(1),
            }),
            error: None,
        })
    );
    let WireEvent::Result(failed) = parse(
        json!({"type":"result","subtype":"error","is_error":true,"error":{"message":"rate limited"}}),
    ) else {
        panic!("not a result")
    };
    assert!(failed.is_error);
    assert_eq!(failed.error.as_deref(), Some("rate limited"));
}

#[test]
fn unknown_and_bad_lines() {
    assert_eq!(
        parse(json!({"type":"connection","subtype":"reconnecting"})),
        WireEvent::Unknown {
            kind: "connection".into()
        }
    );
    assert_eq!(
        parse(json!({"type":"system","subtype":"other"})),
        WireEvent::Unknown {
            kind: "system".into()
        }
    );
    assert_eq!(parse_line("   "), Err(WireError::Empty));
    assert_eq!(
        parse_line("Warning: update available"),
        Err(WireError::NotJson)
    );
    assert_eq!(parse_line("[1,2]"), Err(WireError::NotJson));
    assert_eq!(parse_line("{\"x\":1}"), Err(WireError::NoType));
    assert_eq!(
        parse_line(
            &json!({"type":"tool_call","subtype":"started","tool_call":{"readToolCall":{}}})
                .to_string()
        ),
        Err(WireError::Malformed("tool_call"))
    );
    assert_eq!(
        parse(json!({"type":"error","message":"not logged in"})),
        WireEvent::Error {
            message: "not logged in".into()
        }
    );
}
