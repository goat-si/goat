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
