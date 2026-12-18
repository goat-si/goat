//! Tests for the paired-phone frame authorization policy (phone_policy.rs).

use goat2_contracts::{ProactiveAction, ProactiveBotSettings, ProactiveSourceKind};

use super::*;

fn proactive_frame(action: ProactiveAction) -> ClientFrame {
    ClientFrame::ProactiveAction {
        req_id: "req-1".into(),
        client_request_id: "cid-1".into(),
        action: Box::new(action),
    }
}

#[test]
fn proactive_read_actions_require_orchestration_read() {
    let frames = [
        proactive_frame(ProactiveAction::GetStatus),
        proactive_frame(ProactiveAction::ListBriefings { limit: Some(10) }),
        proactive_frame(ProactiveAction::ListAudit { limit: Some(20) }),
    ];
    for frame in &frames {
        assert_eq!(
            phone_frame_policy(frame),
            PhoneFramePolicy::Scope("orchestration:read")
        );
        assert!(phone_frame_allowed_for_scopes(
            frame,
            &["orchestration:read"]
        ));
        assert!(!phone_frame_allowed_for_scopes(frame, &["settings:write"]));
        assert!(phone_frame_allowed(frame));
    }
}

#[test]
fn proactive_operational_actions_require_orchestration_operate() {
    let frames = [
        proactive_frame(ProactiveAction::RunNow {
            force_include_recent: Some(false),
        }),
        proactive_frame(ProactiveAction::DismissBriefing {
            briefing_id: "brf_1".into(),
        }),
        proactive_frame(ProactiveAction::MarkBriefingRead {
            briefing_id: "brf_1".into(),
        }),
        proactive_frame(ProactiveAction::SnoozeItem {
            cause_key: "thread_needs_you:t1:abc".into(),
            until_ms: 1_900_000_000_000,
        }),
        proactive_frame(ProactiveAction::MuteSource {
            kind: ProactiveSourceKind::Github,
            source_id: "goat-si/goat".into(),
            muted: true,
        }),
        proactive_frame(ProactiveAction::DiscardDraft {
            draft_id: "drf_1".into(),
        }),
    ];
    for frame in &frames {
        assert_eq!(
            phone_frame_policy(frame),
            PhoneFramePolicy::Scope("orchestration:operate")
        );
        assert!(phone_frame_allowed_for_scopes(
            frame,
            &["orchestration:operate"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            frame,
            &["orchestration:read"]
        ));
        assert!(phone_frame_allowed(frame));
    }
}

#[test]
fn proactive_privileged_actions_and_settings_require_settings_write() {
    let privileged = [
        proactive_frame(ProactiveAction::PrepareDraftSend {
            draft_id: "drf_1".into(),
        }),
        proactive_frame(ProactiveAction::SendDraft {
            draft_id: "drf_1".into(),
            approval_nonce: "nonce".into(),
            expected_channel_id: "C123".into(),
            expected_thread_ts: Some("1700.1".into()),
            text: "Confirmed reply".into(),
            approved_text_sha256: "abc".into(),
        }),
        proactive_frame(ProactiveAction::UpdateDiscordToken {
            token: Some("secret".into()),
        }),
    ];
    let without_settings_write = ["orchestration:read", "orchestration:operate"];
    for frame in &privileged {
        assert_eq!(
            phone_frame_policy(frame),
            PhoneFramePolicy::Scope("settings:write")
        );
        assert!(!phone_frame_allowed_for_scopes(
            frame,
            &without_settings_write
        ));
        assert!(phone_frame_allowed_for_scopes(frame, &["settings:write"]));
        assert!(phone_frame_allowed(frame));
    }

    // Local `UpdateSettings { proactive_bot: Some(_) }` requires `settings:write`.
    let local_update: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "req-s1",
        "clientRequestId": "cid-s1",
        "proactiveBot": ProactiveBotSettings::default(),
    }))
    .expect("decode local proactiveBot update_settings");
    assert_eq!(
        phone_frame_policy(&local_update),
        PhoneFramePolicy::Scope("settings:write")
    );
    assert!(!phone_frame_allowed_for_scopes(
        &local_update,
        &without_settings_write
    ));
    assert!(phone_frame_allowed_for_scopes(
        &local_update,
        &["settings:write"]
    ));
    assert!(phone_frame_allowed(&local_update));

    // Remote-machine `UpdateSettings { proactive_bot: Some(_), machine: Some(_) }` is desktop-only.
    let remote_update: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "req-s2",
        "clientRequestId": "cid-s2",
        "proactiveBot": ProactiveBotSettings::default(),
        "machine": { "nodeId": "peer-device-1", "name": "Peer Mac" },
    }))
    .expect("decode remote proactiveBot update_settings");
    assert_eq!(
        phone_frame_policy(&remote_update),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed(&remote_update));
}

/// goat-si/goat#6330: a paired phone stars models with settings:write; the stars never carry another
/// host setting along, and another machine's list stays desktop-only.
#[test]
fn model_favorites_are_a_phone_setting_under_settings_write() {
    let decode = |extra: serde_json::Value| -> ClientFrame {
        let mut frame = serde_json::json!({
            "type": "update_settings",
            "reqId": "req-f",
            "clientRequestId": "cid-f",
            "setModelFavorites": [{ "provider": "codex", "model": "gpt-6-luna", "favorite": true }],
        });
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(frame).expect("decode setModelFavorites update_settings")
    };
    let stars = decode(serde_json::json!({}));
    assert_eq!(
        phone_frame_policy(&stars),
        PhoneFramePolicy::Scope("settings:write")
    );
    assert!(phone_frame_allowed_for_scopes(&stars, &["settings:write"]));
    assert!(!phone_frame_allowed_for_scopes(
        &stars,
        &["orchestration:read", "orchestration:operate"]
    ));
    for extra in [
        serde_json::json!({ "providerOrder": ["codex"] }),
        serde_json::json!({ "computerUseEnabled": false }),
        serde_json::json!({ "machine": { "nodeId": "peer-device-1", "name": "Peer Mac" } }),
    ] {
        assert_eq!(
            phone_frame_policy(&decode(extra.clone())),
            PhoneFramePolicy::LocalUiOnly,
            "{extra}"
        );
    }
}

#[test]
fn codex_hooks_phone_policy_blocks_remote_pivot_and_mutations() {
    let local_list: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "codex_hooks",
        "reqId": "req-ch1",
        "clientRequestId": "cid-ch1",
        "request": { "op": "list", "instanceId": "codex" },
    }))
    .expect("decode local codex_hooks list");
    assert_eq!(
        phone_frame_policy(&local_list),
        PhoneFramePolicy::Scope("orchestration:read")
    );
    assert!(phone_frame_allowed_for_scopes(
        &local_list,
        &["orchestration:read"]
    ));
    assert!(!phone_frame_allowed_for_scopes::<&str>(&local_list, &[]));

    let remote_list: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "codex_hooks",
        "reqId": "req-ch2",
        "clientRequestId": "cid-ch2",
        "request": { "op": "list", "instanceId": "codex" },
        "machine": { "nodeId": "peer-device-1", "name": "Peer Mac" },
    }))
    .expect("decode remote codex_hooks list");
    assert_eq!(
        phone_frame_policy(&remote_list),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed(&remote_list));

    let local_update: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "codex_hooks",
        "reqId": "req-ch3",
        "clientRequestId": "cid-ch3",
        "request": {
            "op": "update",
            "instanceId": "codex",
            "updates": [{ "hookId": "codex_hook_0123456789abcdef0123456789abcdef", "trustedHash": "abc/def" }]
        },
    }))
    .expect("decode local codex_hooks update");
    assert_eq!(
        phone_frame_policy(&local_update),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed(&local_update));

    let local_cwd_list: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "codex_hooks",
        "reqId": "req-ch4",
        "clientRequestId": "cid-ch4",
        "request": { "op": "list", "cwd": "/Users/owner/secret-repo" },
    }))
    .expect("decode local codex_hooks list with cwd");
    assert_eq!(
        phone_frame_policy(&local_cwd_list),
        PhoneFramePolicy::LocalUiOnly
    );
    assert!(!phone_frame_allowed(&local_cwd_list));
}

#[test]
fn persistence_controls_require_operate_on_the_owning_host() {
    for action in ["pause", "resume"] {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "persistence_control", "reqId": "request", "clientRequestId": "key",
            "threadId": "thread", "expectedRunId": "run", "action": action,
        }))
        .unwrap();
        assert!(phone_frame_allowed_for_scopes(
            &frame,
            &["orchestration:operate"]
        ));
        assert!(!phone_frame_allowed_for_scopes(
            &frame,
            &["orchestration:read"]
        ));
        assert!(!temporary_web_frame_allowed(&frame));
    }
}
