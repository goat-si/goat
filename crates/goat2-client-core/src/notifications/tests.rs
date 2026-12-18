use std::collections::BTreeSet;

use crate::links::DeepLinkTarget;
use crate::preferences::NotificationPrivacyMode;

use super::{
    DismissDirective, IncomingNotification, LiveActivityInput, NotificationActionKind,
    NotificationCategory, NotificationCoordinator, NotificationDecisionReason, NotificationError,
    NotificationSource, NotificationTap, PushPlatform, RegisterPushInput, TapRouteOutcome,
    project_live_activity, project_notification,
};

#[test]
fn push_token_registry_isolates_side_by_side_bundles_on_same_device() {
    let mut coord = NotificationCoordinator::new();

    let (prod, changed_prod) = coord
        .register_push_token(RegisterPushInput {
            device_id: "dev-iphone-1".into(),
            bundle_id: "ai.trygoat.mobile".into(),
            platform: PushPlatform::Apns,
            push_token: "apns_prod_token_aaa".into(),
            aps_environment: Some("production".into()),
            app_version: Some("2.4.0".into()),
            notifications_enabled: true,
            updated_at_ms: 100,
        })
        .expect("register prod");
    assert!(changed_prod);
    assert_eq!(prod.generation, 1);

    let (native_dev, changed_dev) = coord
        .register_push_token(RegisterPushInput {
            device_id: "dev-iphone-1".into(),
            bundle_id: "ai.trygoat.native.dev".into(),
            platform: PushPlatform::Apns,
            push_token: "apns_dev_token_bbb".into(),
            aps_environment: Some("sandbox".into()),
            app_version: Some("2.5.0-dev".into()),
            notifications_enabled: true,
            updated_at_ms: 101,
        })
        .expect("register native dev");
    assert!(changed_dev);
    assert_eq!(native_dev.generation, 1);
    assert_eq!(coord.registry().list_for_device("dev-iphone-1").len(), 2);

    let (_, changed_again) = coord
        .register_push_token(RegisterPushInput {
            device_id: "dev-iphone-1".into(),
            bundle_id: "ai.trygoat.mobile".into(),
            platform: PushPlatform::Apns,
            push_token: "apns_prod_token_aaa".into(),
            aps_environment: Some("production".into()),
            app_version: Some("2.4.0".into()),
            notifications_enabled: true,
            updated_at_ms: 105,
        })
        .expect("re-register idempotent");
    assert!(!changed_again);

    let rotated = coord
        .rotate_push_token(
            "dev-iphone-1",
            "ai.trygoat.native.dev",
            "apns_dev_token_ccc",
            200,
        )
        .expect("rotate dev");
    assert_eq!(rotated.generation, 2);
    assert_eq!(
        coord
            .registry()
            .get("dev-iphone-1", "ai.trygoat.mobile")
            .expect("prod still intact")
            .push_token,
        "apns_prod_token_aaa"
    );

    assert!(coord.unregister_push_token("dev-iphone-1", "ai.trygoat.native.dev"));
    assert_eq!(coord.registry().list_for_device("dev-iphone-1").len(), 1);
    assert!(
        coord
            .registry()
            .get("dev-iphone-1", "ai.trygoat.mobile")
            .is_some()
    );

    let debug_str = format!("{rotated:?}");
    assert!(!debug_str.contains("apns_dev_token_ccc"));
}

#[test]
fn safe_generic_and_full_preview_never_leak_secrets_including_tab_bearer() {
    let secret_prompt = "Deploy prod DB with Bearer\tSUPER_SECRET_TOKEN_999";
    let secret_code = "fn leak() { const API_KEY = \"sk-proj-SECRET_KEY_123456\"; }";
    let secret_title = "Confidential Acquisition Repo";

    let incoming = IncomingNotification {
        event_id: "evt-b18-1".into(),
        source: NotificationSource::RemotePush,
        category: NotificationCategory::NeedsApproval,
        environment_id: Some("env-mac-1".into()),
        thread_id: Some("thr-secret-1".into()),
        bot_id: None,
        request_id: Some("req-77".into()),
        raw_title: Some(secret_title.into()),
        raw_subtitle: Some(secret_prompt.into()),
        raw_body: Some(secret_code.into()),
        badge_count: Some(3),
    };

    let projected = project_notification(&incoming, NotificationPrivacyMode::SafeGeneric)
        .expect("safe_generic projection");

    assert_eq!(projected.title, "GOAT");
    assert_eq!(projected.subtitle, None);
    assert_eq!(projected.body, "An agent needs your decision");
    assert_eq!(projected.privacy_mode, NotificationPrivacyMode::SafeGeneric);
    assert_eq!(projected.environment_id.as_deref(), Some("env-mac-1"));
    assert_eq!(projected.request_id.as_deref(), Some("req-77"));
    assert_eq!(projected.badge_count, Some(3));

    let serialized = serde_json::to_string(&projected).expect("json");
    for forbidden in [
        secret_prompt,
        secret_code,
        secret_title,
        "SUPER_SECRET_TOKEN_999",
        "sk-proj-SECRET_KEY_123456",
        "Deploy prod DB",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "safe_generic leaked {forbidden:?}: {serialized}"
        );
    }

    // Even in FullPreview mode, tab-separated Bearer/DPoP and embedded secrets are scrubbed.
    let full = project_notification(&incoming, NotificationPrivacyMode::FullPreview)
        .expect("full_preview projection");
    assert!(!full.body.contains("sk-proj-SECRET_KEY_123456"));
    assert!(
        !full
            .subtitle
            .as_deref()
            .unwrap_or("")
            .contains("SUPER_SECRET_TOKEN_999")
    );
    assert!(full.title.contains("Confidential"));

    let la = project_live_activity(
        &LiveActivityInput {
            active_count: 2,
            phase: "working".into(),
            raw_project_title: Some("TopSecretProject".into()),
            raw_thread_title: Some("Rotate prod password=hunter2".into()),
            raw_status_detail: Some("Running Bearer\tTOP_SECRET_JWT".into()),
        },
        NotificationPrivacyMode::SafeGeneric,
    );
    assert_eq!(la.title, "GOAT");
    assert_eq!(la.subtitle, "2 agents active");
    assert!(!la.title.contains("TopSecretProject"));
    assert!(!la.subtitle.contains("hunter2"));
    assert!(!la.subtitle.contains("TOP_SECRET_JWT"));
}

#[test]
fn deduplicates_without_delimiter_collision_and_exempts_approvals_from_fatigue() {
    let mut coord = NotificationCoordinator::with_coalesce_window_ms(5_000);

    // P2-3: `(env="a::b", event="c")` must NOT collide with `(env="a", event="b::c")`.
    let first_pair = IncomingNotification {
        event_id: "c".into(),
        source: NotificationSource::LocalSocket,
        category: NotificationCategory::TurnCompleted,
        environment_id: Some("a::b".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: None,
        raw_title: None,
        raw_subtitle: None,
        raw_body: None,
        badge_count: None,
    };
    let second_pair = IncomingNotification {
        event_id: "b::c".into(),
        source: NotificationSource::RemotePush,
        category: NotificationCategory::NeedsApproval,
        environment_id: Some("a".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: Some("req-distinct".into()),
        raw_title: None,
        raw_subtitle: None,
        raw_body: None,
        badge_count: None,
    };
    assert_eq!(
        coord
            .evaluate_incoming(&first_pair, NotificationPrivacyMode::SafeGeneric, 1_000)
            .expect("first pair")
            .action,
        NotificationActionKind::Display
    );
    assert_eq!(
        coord
            .evaluate_incoming(&second_pair, NotificationPrivacyMode::SafeGeneric, 1_010)
            .expect("second pair must not collide")
            .action,
        NotificationActionKind::Display
    );

    let local = IncomingNotification {
        event_id: "evt-100".into(),
        source: NotificationSource::LocalSocket,
        category: NotificationCategory::TurnCompleted,
        environment_id: Some("env-1".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: None,
        raw_title: Some("Done".into()),
        raw_subtitle: None,
        raw_body: Some("Finished".into()),
        badge_count: Some(1),
    };

    let d1 = coord
        .evaluate_incoming(&local, NotificationPrivacyMode::SafeGeneric, 10_000)
        .expect("first local");
    assert_eq!(d1.action, NotificationActionKind::Display);
    assert_eq!(d1.reason, NotificationDecisionReason::DeliverNormal);

    let mut remote_dup = local.clone();
    remote_dup.source = NotificationSource::RemotePush;
    let d2 = coord
        .evaluate_incoming(&remote_dup, NotificationPrivacyMode::SafeGeneric, 10_200)
        .expect("remote dup");
    assert_eq!(d2.action, NotificationActionKind::Ignore);
    assert_eq!(d2.reason, NotificationDecisionReason::DuplicateEvent);
    assert!(d2.projected.is_none());

    let mut rapid = local.clone();
    rapid.event_id = "evt-101".into();
    let d3 = coord
        .evaluate_incoming(&rapid, NotificationPrivacyMode::SafeGeneric, 11_000)
        .expect("rapid");
    assert_eq!(d3.action, NotificationActionKind::SuppressFatigue);
    assert_eq!(d3.reason, NotificationDecisionReason::CoalesceWindow);

    let approval = IncomingNotification {
        event_id: "evt-102".into(),
        source: NotificationSource::RemotePush,
        category: NotificationCategory::NeedsApproval,
        environment_id: Some("env-1".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: Some("req-urgent".into()),
        raw_title: None,
        raw_subtitle: None,
        raw_body: None,
        badge_count: Some(2),
    };
    let d4 = coord
        .evaluate_incoming(&approval, NotificationPrivacyMode::SafeGeneric, 11_100)
        .expect("urgent approval");
    assert_eq!(d4.action, NotificationActionKind::Display);
    assert_eq!(d4.reason, NotificationDecisionReason::UrgentApprovalExempt);
}

#[test]
fn dismiss_fencing_preserves_independent_threads_and_requests_while_fencing_stale_sweeps() {
    let mut coord = NotificationCoordinator::new();

    // P1-4 exact scenario: (E, A, R1, 5) -> (E, B, None, 4) -> (E, A, R2, 3) -> (E, A, None, 2)
    // must ALL return DismissExisting because none supersedes another.
    for (event_id, thread_id, request_id, seq) in [
        ("dis-1", "thr-a", Some("req-1"), 5u64),
        ("dis-2", "thr-b", None, 4),
        ("dis-3", "thr-a", Some("req-2"), 3),
        ("dis-4", "thr-a", None, 2),
    ] {
        let action = coord
            .evaluate_dismiss(&DismissDirective {
                event_id: event_id.into(),
                environment_id: "env-e".into(),
                thread_id: thread_id.into(),
                request_id: request_id.map(str::to_owned),
                sequence: seq,
                badge_count: Some(0),
            })
            .expect(event_id);
        assert_eq!(
            action,
            NotificationActionKind::DismissExisting,
            "independent dismissal {event_id} must not be suppressed"
        );
    }

    // Earlier request on thr-a (seq 1 <= sweep seq 2) IS fenced.
    assert_eq!(
        coord
            .evaluate_dismiss(&DismissDirective {
                event_id: "dis-5".into(),
                environment_id: "env-e".into(),
                thread_id: "thr-a".into(),
                request_id: Some("req-old".into()),
                sequence: 1,
                badge_count: None,
            })
            .expect("covered by sweep"),
        NotificationActionKind::Ignore
    );

    // P2-7: whitespace-padded env `" env-e "` canonicalizes to `"env-e"` and is fenced by sweep 4!
    assert_eq!(
        coord
            .evaluate_dismiss(&DismissDirective {
                event_id: "dis-6".into(),
                environment_id: " env-e ".into(),
                thread_id: " thr-b ".into(),
                request_id: None,
                sequence: 3,
                badge_count: None,
            })
            .expect("padded stale sweep"),
        NotificationActionKind::Ignore
    );
}

#[test]
fn tap_routing_defers_while_catalog_loading_and_deduplicates_once_routed() {
    let mut coord = NotificationCoordinator::new();
    let empty_catalog: BTreeSet<String> = BTreeSet::new();
    let loaded_catalog: BTreeSet<String> = ["env-1".to_owned()].into_iter().collect();

    let bot_tap = NotificationTap {
        notification_id: "notif-cold-1".into(),
        category: NotificationCategory::BotReply,
        environment_id: Some("env-1".into()),
        thread_id: Some("thr-bot-1".into()),
        bot_id: Some("bot-main".into()),
        request_id: None,
    };

    // P2-4: Before catalog loads, tap defers WITHOUT consuming notification_id.
    assert_eq!(
        coord
            .route_tap_with_catalog(&bot_tap, &empty_catalog, false)
            .expect("defer"),
        TapRouteOutcome::DeferredCatalogNotReady
    );

    // Once catalog loads, retrying the SAME tap routes directly to the intended bot conversation.
    assert_eq!(
        coord
            .route_tap_with_catalog(&bot_tap, &loaded_catalog, true)
            .expect("routed"),
        TapRouteOutcome::Routed {
            target: DeepLinkTarget::Bot {
                environment_id: Some("env-1".into()),
                bot_id: Some("bot-main".into()),
                task_id: Some("thr-bot-1".into()),
            }
        }
    );

    // Second delivery after routing is deduplicated.
    assert_eq!(
        coord
            .route_tap_with_catalog(&bot_tap, &loaded_catalog, true)
            .expect("duplicate"),
        TapRouteOutcome::Duplicate
    );

    // Unknown environment with loaded catalog falls back safely to Inbox approvals queue.
    let unknown_env_tap = NotificationTap {
        notification_id: "notif-tap-2".into(),
        category: NotificationCategory::NeedsApproval,
        environment_id: Some("env-unknown".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: Some("req-2".into()),
    };
    assert_eq!(
        coord
            .route_tap(&unknown_env_tap, &loaded_catalog)
            .expect("fallback"),
        Some(DeepLinkTarget::Inbox {
            environment_id: None,
            filter: Some("approvals".into()),
        })
    );

    // Round 2 P2-1: Residual encoded traversal (`%2e%2e`) is rejected BEFORE consuming
    // `notification_id`, so retrying with a valid thread_id succeeds.
    let encoded_bad_tap = NotificationTap {
        notification_id: "notif-tap-encoded".into(),
        category: NotificationCategory::BotReply,
        environment_id: Some("env-1".into()),
        thread_id: Some("%2e%2e".into()),
        bot_id: Some("bot-1".into()),
        request_id: None,
    };
    assert!(matches!(
        coord.route_tap_with_catalog(&encoded_bad_tap, &loaded_catalog, true),
        Err(NotificationError::InvalidPayload { .. })
    ));
    let repaired_tap = NotificationTap {
        thread_id: Some("thr-clean".into()),
        ..encoded_bad_tap
    };
    assert_eq!(
        coord
            .route_tap_with_catalog(&repaired_tap, &loaded_catalog, true)
            .expect("repaired tap must not be consumed as duplicate"),
        TapRouteOutcome::Routed {
            target: DeepLinkTarget::Bot {
                environment_id: Some("env-1".into()),
                bot_id: Some("bot-1".into()),
                task_id: Some("thr-clean".into()),
            }
        }
    );

    // Malformed path traversal in tap ID is rejected.
    let bad_tap = NotificationTap {
        notification_id: "notif-tap-3".into(),
        category: NotificationCategory::TurnCompleted,
        environment_id: Some("env-1".into()),
        thread_id: Some("../etc/passwd".into()),
        bot_id: None,
        request_id: None,
    };
    assert!(matches!(
        coord.route_tap(&bad_tap, &loaded_catalog),
        Err(NotificationError::InvalidPayload { .. })
    ));
}
