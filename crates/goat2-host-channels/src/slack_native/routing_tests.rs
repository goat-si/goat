use super::*;
use serde_json::json;
#[test]
fn routes_mentions_and_ignores_message_duplicate() {
    let config = RoutingConfig {
        team_id: "T123".into(),
        bot_user_id: "U999".into(),
        ..Default::default()
    };
    let mut payload = json!({"type":"event_callback","team_id":"T123","event_id":"Ev1234","event":{"type":"app_mention","channel":"C123","user":"U123","ts":"1.2","text":"<@U999> hello"}});
    let RoutingDecision::Route(route) = route_slack_event(&payload, &config, &HashSet::new())
    else {
        panic!("expected route")
    };
    assert_eq!(
        serde_json::to_value(route).ok(),
        Some(
            json!({"messageKey":"T123:C123:1.2","isDirectMessage":false,"surface":"mention","text":"hello","rawText":"<@U999> hello","replyAddress":{"channelId":"C123","teamId":"T123","threadTs":"1.2"},"dedup":{"eventId":"Ev1234","messageTs":"1.2","channelId":"C123","userId":"U123","teamId":"T123","messageKey":"T123:C123:1.2","dedupeKey":"T123:Ev1234","conversationKey":"T123:C123:1.2"},"attachments":[],"rejectedAttachments":[]})
        )
    );
    payload["event"]["type"] = json!("message");
    assert_eq!(
        route_slack_event(&payload, &config, &HashSet::new()),
        RoutingDecision::Ignore("handled_by_app_mention")
    );
    payload["event"]["bot_id"] = Value::Null;
    assert_eq!(
        route_slack_event(&payload, &config, &HashSet::new()),
        RoutingDecision::Ignore("bot_message")
    );
}

#[test]
fn rejects_bad_events_and_routes_tracked_thread() {
    let config = RoutingConfig {
        team_id: "T123".into(),
        bot_user_id: "U999".into(),
        ..Default::default()
    };
    let mut payload = json!({"type":"event_callback", "team_id":"T123", "event_id":"Ev1234", "event":{"type":"message","channel":"C123","user":"U123","ts":"2.0","thread_ts":"1.0","text":"hello"}});
    assert!(matches!(
        route_slack_event(&payload, &config, &HashSet::new()),
        RoutingDecision::AppEventOnly(RoutedMessage {
            surface: "channel",
            ..
        })
    ));
    let tracked = HashSet::from(["T123:C123:1.0".into()]);
    assert!(matches!(
        route_slack_event(&payload, &config, &tracked),
        RoutingDecision::Route(RoutedMessage {
            surface: "thread",
            ..
        })
    ));
    payload["event"]["source_team"] = json!("T999");
    assert_eq!(
        route_slack_event(&payload, &config, &tracked),
        RoutingDecision::Ignore("external_user")
    );
    payload["event"] = json!({"type":"tokens_revoked","tokens":{"bot":["U999"]}});
    payload["event_time"] = json!(1234);
    assert_eq!(
        route_slack_event(&payload, &config, &tracked),
        RoutingDecision::Revocation {
            kind: "tokens_revoked",
            event_time: Some(1234.into())
        }
    );
}

#[test]
fn reaction_events_require_workspace_user_and_channel_scope() {
    let config = RoutingConfig {
        team_id: "T123".into(),
        bot_user_id: "U999".into(),
        channel_scope_listed: true,
        allowed_channel_ids: HashSet::from(["C123".into()]),
        ..Default::default()
    };
    let mut payload = json!({"type":"event_callback","team_id":"T123","event_id":"EvReact1","event":{
        "type":"reaction_added","user":"U123","reaction":"thumbsup",
        "item":{"type":"message","channel":"C123","ts":"2.0"}
    }});
    assert_eq!(
        route_slack_event(&payload, &config, &HashSet::new()),
        RoutingDecision::ReactionAdded(RoutedReaction {
            team_id: "T123".into(),
            channel_id: "C123".into(),
            item_ts: "2.0".into(),
            user_id: "U123".into(),
            reaction: "thumbsup".into(),
        })
    );
    payload["event"]["user"] = json!("U999");
    assert_eq!(
        route_slack_event(&payload, &config, &HashSet::new()),
        RoutingDecision::Ignore("own_bot")
    );
    payload["event"]["user"] = json!("U123");
    payload["event"]["source_team"] = json!("T999");
    assert_eq!(
        route_slack_event(&payload, &config, &HashSet::new()),
        RoutingDecision::Ignore("external_user")
    );
    payload["event"]
        .as_object_mut()
        .unwrap()
        .remove("source_team");
    payload["event"]["item"]["channel"] = json!("C999");
    assert_eq!(
        route_slack_event(&payload, &config, &HashSet::new()),
        RoutingDecision::Ignore("channel_not_allowed")
    );
}
