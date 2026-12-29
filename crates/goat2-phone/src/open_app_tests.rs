use serde_json::json;

use crate::{
    ActionEffect, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand,
    test_sidecar::Fake,
};

const DEVICE: &str = "00008130-OPENAPP";
const BUNDLE: &str = "si.goat.goat2.mobile";

fn failed_launch(foreground: &'static str, locked: Option<bool>) -> Fake {
    Fake::new(move |method, _| match method {
        "status" => json!({"ok":true, "result":{"capabilities":{"probeForeground":true}}}),
        "probe_foreground" => json!({"ok":true, "result":{
            "foregroundBundle": foreground, "locked": locked,
            "secureScreenDetected": false, "privacyCurtainActive": false,
        }}),
        "act" => json!({"ok":false, "error":{
            "code": "launch_watchdog_expired", "message": "timed out after 10s"
        }}),
        _ => json!({"ok":true, "result":{}}),
    })
}

fn target() -> CommandTarget {
    CommandTarget::with_epoch(DEVICE, 3)
}

fn open_app() -> PhoneCommand {
    PhoneCommand::OpenApp {
        bundle_id: BUNDLE.to_owned(),
    }
}

/// Whether the session is tainted, seen the way an agent sees it: the next input refuses.
async fn next_input_refused_tainted(adapter: &Goat2PhoneAdapter) -> bool {
    let next = adapter
        .act(
            target(),
            PhoneCommand::PressKey {
                key: "enter".to_owned(),
            },
        )
        .await;
    next.error_code.as_deref() == Some("tainted_session")
}

#[tokio::test]
async fn open_app_transport_error_settles_done_when_the_app_is_in_front() {
    let fake = failed_launch(BUNDLE, Some(false));
    let adapter = &fake.adapter;
    let r = adapter.act(target(), open_app()).await;
    assert_eq!(r.verdict, CommandVerdict::Confirmed, "{r:?}");
    assert_eq!(r.effect, ActionEffect::Done);
    assert_eq!(r.detail["foregroundBundle"], json!(BUNDLE));
    assert_eq!(r.detail["recoveredFrom"], json!("transport_error"));
    assert!(r.detail["activationMs"].is_u64(), "{r:?}");
    assert!(
        !next_input_refused_tainted(adapter).await,
        "a launch proven by the foreground must not taint the session"
    );
}

#[tokio::test]
async fn unproven_launch_after_transport_error_taints_the_session() {
    for (foreground, locked) in [("com.apple.springboard", Some(false)), (BUNDLE, None)] {
        let fake = failed_launch(foreground, locked);
        let r = fake.adapter.act(target(), open_app()).await;
        assert_eq!(r.effect, ActionEffect::Unknown, "{r:?}");
        assert!(next_input_refused_tainted(&fake.adapter).await);
    }
}

/// A display name matches no protected-app entry, so it must never reach the sidecar, which
/// might resolve it to the protected app.
#[tokio::test]
async fn open_app_refuses_anything_but_a_bundle_id_before_the_sidecar() {
    let fake = Fake::new(|method, _| match method {
        "status" => json!({"ok":true, "result":{"capabilities":{"probeForeground":true}}}),
        "probe_foreground" => json!({"ok":true, "result":{
            "foregroundBundle": BUNDLE, "locked":false, "secureScreenDetected":false,
            "privacyCurtainActive":false
        }}),
        "act" => json!({"ok":true, "result":{
            "verdict":"confirmed", "effect":"done", "snapshotId":null,
            "errorCode":null, "nothingSent":false, "detail":{"method":"phone.openApp"}
        }}),
        _ => json!({"ok":true, "result":{}}),
    });
    let adapter = &fake.adapter;
    adapter.guard_toggles().set_block_sensitive_apps(true);
    let open = |name: &str| PhoneCommand::OpenApp {
        bundle_id: name.to_owned(),
    };
    for name in [
        "Passwords",
        "1Password 8",
        "Google Authenticator",
        "비밀번호",
        "com.1password.android/.MainActivity",
        " com.example.notes",
        "com.example.*",
        "",
    ] {
        let r = adapter.act(target(), open(name)).await;
        assert_eq!(r.verdict, CommandVerdict::Refused, "{name:?}: {r:?}");
        assert_eq!(r.effect, ActionEffect::NotSent, "{name:?}");
        assert!(r.nothing_sent, "{name:?}");
        assert_eq!(
            r.error_code.as_deref(),
            Some("invalid_argument"),
            "{name:?}"
        );
        let batch = adapter
            .act_batch(
                target(),
                crate::BatchActionRequest::new(vec![open(BUNDLE), open(name)]),
            )
            .await;
        assert_eq!(batch.final_verdict, CommandVerdict::Refused, "{name:?}");
        assert_eq!(batch.completed_steps, 0, "{name:?}");
    }
    // The bundle ID of a protected app is still refused by the denylist.
    let denied = adapter.act(target(), open("com.1password.android")).await;
    assert_eq!(denied.error_code.as_deref(), Some("hard_denied_app"));
    assert_eq!(fake.count("act"), 0);
    assert_eq!(fake.count("batch"), 0);
    let ok = adapter.act(target(), open(BUNDLE)).await;
    assert_eq!(ok.verdict, CommandVerdict::Confirmed, "{ok:?}");
    assert!(ok.detail["activationMs"].is_u64(), "{ok:?}");
}

/// The in-process engine applies the same rule as the sidecar path.
#[tokio::test]
async fn the_in_process_engine_refuses_a_display_name_too() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let device = adapter.default_device_id().await.unwrap();
    let lease = adapter.claim_control(&device, "op").await.unwrap();
    for command in [
        PhoneCommand::OpenApp {
            bundle_id: "1Password 8".to_owned(),
        },
        PhoneCommand::OpenUrl {
            url: "https://example.com/docs".to_owned(),
            target_bundle_id: Some("1Password 8".to_owned()),
        },
    ] {
        let r = adapter
            .act(
                CommandTarget::with_epoch(&device, lease.control_epoch),
                command,
            )
            .await;
        assert_eq!(r.verdict, CommandVerdict::Refused, "{r:?}");
        assert_eq!(r.error_code.as_deref(), Some("invalid_argument"), "{r:?}");
        assert!(r.nothing_sent);
    }
}
