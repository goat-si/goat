use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn client_settings_commands_accept_the_agreed_patch() {
    for frame in [
        json!({"type":"client_settings_get","reqId":"1","clientRequestId":"1"}),
        json!({"type":"client_settings_update","reqId":"2","clientRequestId":"2","patch":{"onboardingCompletedAt":"2026-12-05T00:00:00Z","defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}}}),
        json!({"type":"client_settings_update","reqId":"3","clientRequestId":"3","patch":{"defaultModelSelection":null}}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_ok(),
            "{frame}"
        );
    }
}

#[test]
fn client_settings_patch_rejects_invalid_shapes() {
    for patch in [
        json!({"onboardingStartedAt": null}),
        json!({"onboardingCompletedAt": null}),
        json!({"defaultModelSelection":{"instanceId":"codex","model":""}}),
        json!({"defaultModelSelection":{"instanceId":"codex","model":"gpt-5","unexpected":true}}),
        json!({"unexpected":true}),
    ] {
        let frame = json!({"type":"client_settings_update","reqId":"1","clientRequestId":"1","patch":patch});
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_err(),
            "{frame}"
        );
    }
}

#[test]
fn onboarding_started_at_round_trips_without_completion() {
    let frame = json!({"type":"client_settings_update","reqId":"1","clientRequestId":"1","patch":{"onboardingStartedAt":"2026-12-05T00:00:00Z"}});
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
}
