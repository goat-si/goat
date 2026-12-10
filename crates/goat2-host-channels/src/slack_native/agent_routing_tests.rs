use super::*;
use serde_json::json;

#[test]
fn notices_serialize_and_filter_invalid_fields() {
    let event = json!({"channel":"C123", "user":"U123", "thread_ts":"1.2", "streaming_message_ts":["1.3", "bad", null]});
    let Some(event) = event.as_object() else {
        return;
    };
    let notice = parse_agent_session_stopped(event, "T123", "Ev1234");
    assert_eq!(
        serde_json::to_value(notice).ok(),
        Some(
            json!({"teamId":"T123", "channelId":"C123", "threadTs":"1.2", "userId":"U123", "eventId":"Ev1234", "streamingMessageTs":["1.3"]})
        )
    );
    let tab = parse_messages_tab_opened(event, "T123", "Ev1234");
    assert_eq!(
        serde_json::to_value(tab).ok(),
        Some(
            json!({"surface":"agent_messages_tab", "teamId":"T123", "channelId":"C123", "userId":"U123", "eventId":"Ev1234"})
        )
    );
    let thread = json!({"assistant_thread":{"channel_id":"C123","user_id":"U123","thread_ts":"1.2","context":{"channel_id":"bad"}}});
    let Some(thread) = thread.as_object() else {
        return;
    };
    assert_eq!(
        serde_json::to_value(parse_assistant_thread_started(thread, "T123", "Ev1234")).ok(),
        Some(
            json!({"surface":"assistant_thread","teamId":"T123","channelId":"C123","threadTs":"1.2","userId":"U123","eventId":"Ev1234"})
        )
    );
}

#[test]
fn interaction_validates_order_limits_and_external_users() {
    let mut payload = json!({"type":"block_actions", "team":{"id":"T123"}, "user":{"id":"U123", "team_id":"T123"}, "channel":{"id":"C123"}, "message":{"ts":"1.2"}, "actions":[{"action_id":"approve", "value":"yes", "action_ts":"1.3"}], "trigger_id":"trigger"});
    let InteractionDecision::Interaction(notice) =
        route_slack_interaction(&payload, " T123 ", false)
    else {
        panic!("expected interaction")
    };
    assert_eq!(
        serde_json::to_value(notice).ok(),
        Some(
            json!({"kind":"block_actions","teamId":"T123","userId":"U123","channelId":"C123","messageTs":"1.2","actionId":"approve","value":"yes","actionTs":"1.3","triggerId":"trigger"})
        )
    );
    assert_eq!(
        route_slack_interaction(&payload, "bad", false),
        InteractionDecision::Ignore("missing_expected_team")
    );
    payload["user"]["team_id"] = json!("T999");
    assert_eq!(
        route_slack_interaction(&payload, "T123", false),
        InteractionDecision::Ignore("external_user")
    );
    assert!(matches!(
        route_slack_interaction(&payload, "T123", true),
        InteractionDecision::Interaction(_)
    ));
    payload["actions"][0]["action_id"] = json!("😀".repeat(128));
    assert_eq!(
        route_slack_interaction(&payload, "T123", true),
        InteractionDecision::Ignore("malformed")
    );
}

#[test]
fn optional_timestamps_and_interaction_reason_precedence() {
    for value in [json!(null), json!("")] {
        let event = json!({"channel":"C123", "thread_ts":value});
        assert!(
            event
                .as_object()
                .and_then(|e| parse_agent_session_stopped(e, "T123", "Ev1234"))
                .is_some()
        );
    }
    let event = json!({"channel":"C123", "thread_ts":"not-a-ts"});
    assert!(
        event
            .as_object()
            .and_then(|e| parse_agent_session_stopped(e, "T123", "Ev1234"))
            .is_none()
    );
    assert_eq!(
        route_slack_interaction(&json!({"type":"other"}), "T123", false),
        InteractionDecision::Ignore("unsupported_interaction")
    );
    let malformed = json!({"type":"block_actions", "team":{"id":"T999"}});
    assert_eq!(
        route_slack_interaction(&malformed, "T123", false),
        InteractionDecision::Ignore("malformed")
    );
}
