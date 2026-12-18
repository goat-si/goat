use std::collections::BTreeSet;

use crate::links::DeepLinkTarget;
use crate::preferences::NotificationPrivacyMode;

use super::{
    DismissDirective, IncomingNotification, LiveActivityInput, NotificationActionKind,
    NotificationCategory, NotificationCoordinator, NotificationDecisionReason, NotificationError,
    NotificationSource, NotificationTap, PushPlatform, RegisterPushInput, project_live_activity,
    project_notification,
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

    // Re-registering identical state is idempotent (changed == false).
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

    // Rotating dev token NEVER touches prod token.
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

    // Unregistering dev bundle leaves prod bundle intact.
    assert!(coord.unregister_push_token("dev-iphone-1", "ai.trygoat.native.dev"));
    assert_eq!(coord.registry().list_for_device("dev-iphone-1").len(), 1);
    assert!(
        coord
            .registry()
            .get("dev-iphone-1", "ai.trygoat.mobile")
            .is_some()
    );

    // Debug representation never leaks raw push token.
    let debug_str = format!("{rotated:?}");
    assert!(!debug_str.contains("apns_dev_token_ccc"));
}

#[test]
fn safe_generic_projection_never_leaks_prompts_code_titles_or_secrets() {
    let secret_prompt = "Deploy prod DB with Bearer SUPER_SECRET_TOKEN_999";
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
    // Routing metadata preserved without leaking content.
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

    // Even in FullPreview mode, embedded secrets are scrubbed as defense in depth.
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

    // Live Activity also obeys B-18 safe_generic.
    let la = project_live_activity(
        &LiveActivityInput {
            active_count: 2,
            phase: "working".into(),
            raw_project_title: Some("TopSecretProject".into()),
            raw_thread_title: Some("Rotate prod password=hunter2".into()),
            raw_status_detail: Some("Running Bearer TOP_SECRET_JWT".into()),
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
fn deduplicates_local_and_remote_events_and_exempts_approvals_from_fatigue() {
    let mut coord = NotificationCoordinator::with_coalesce_window_ms(5_000);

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

    // Same event arriving via remote push is deduplicated.
    let mut remote_dup = local.clone();
    remote_dup.source = NotificationSource::RemotePush;
    let d2 = coord
        .evaluate_incoming(&remote_dup, NotificationPrivacyMode::SafeGeneric, 10_200)
        .expect("remote dup");
    assert_eq!(d2.action, NotificationActionKind::Ignore);
    assert_eq!(d2.reason, NotificationDecisionReason::DuplicateEvent);
    assert!(d2.projected.is_none());

    // Rapid second non-urgent event on the same thread within coalesce window is suppressed.
    let mut rapid = local.clone();
    rapid.event_id = "evt-101".into();
    let d3 = coord
        .evaluate_incoming(&rapid, NotificationPrivacyMode::SafeGeneric, 11_000)
        .expect("rapid");
    assert_eq!(d3.action, NotificationActionKind::SuppressFatigue);
    assert_eq!(d3.reason, NotificationDecisionReason::CoalesceWindow);

    // Urgent approval on the SAME thread inside coalesce window is NEVER suppressed.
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
fn dismiss_fencing_and_tap_routing_deduplicate_and_validate_known_envs() {
    let mut coord = NotificationCoordinator::new();

    let first = coord
        .evaluate_dismiss(&DismissDirective {
            event_id: "dis-1".into(),
            environment_id: "env-1".into(),
            thread_id: "thr-1".into(),
            request_id: Some("req-1".into()),
            sequence: 5,
            badge_count: Some(0),
        })
        .expect("dismiss seq 5");
    assert_eq!(first, NotificationActionKind::DismissExisting);

    // Older sequence is ignored.
    let stale = coord
        .evaluate_dismiss(&DismissDirective {
            event_id: "dis-2".into(),
            environment_id: "env-1".into(),
            thread_id: "thr-1".into(),
            request_id: None,
            sequence: 4,
            badge_count: Some(0),
        })
        .expect("dismiss seq 4");
    assert_eq!(stale, NotificationActionKind::Ignore);

    let known: BTreeSet<String> = ["env-1".to_owned()].into_iter().collect();
    let tap = NotificationTap {
        notification_id: "notif-tap-1".into(),
        category: NotificationCategory::NeedsApproval,
        environment_id: Some("env-1".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: Some("req-1".into()),
    };
    let routed = coord.route_tap(&tap, &known).expect("route tap");
    assert_eq!(
        routed,
        Some(DeepLinkTarget::Approval {
            environment_id: "env-1".into(),
            request_id: "req-1".into(),
            thread_id: Some("thr-1".into()),
        })
    );
    // Repeated tap with same notification_id is ignored.
    assert_eq!(coord.route_tap(&tap, &known).expect("dup tap"), None);

    // Unknown environment falls back safely to Inbox approvals queue.
    let unknown_env_tap = NotificationTap {
        notification_id: "notif-tap-2".into(),
        category: NotificationCategory::NeedsApproval,
        environment_id: Some("env-unknown".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: Some("req-2".into()),
    };
    assert_eq!(
        coord.route_tap(&unknown_env_tap, &known).expect("fallback"),
        Some(DeepLinkTarget::Inbox {
            environment_id: None,
            filter: Some("approvals".into()),
        })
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
        coord.route_tap(&bad_tap, &known),
        Err(NotificationError::InvalidPayload { .. })
    ));
}
