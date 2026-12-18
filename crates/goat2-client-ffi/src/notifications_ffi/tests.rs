use crate::core_platform_ffi::{FfiDeepLinkTarget, FfiNotificationPrivacyMode};

use super::{
    FfiDismissDirective, FfiIncomingNotification, FfiLiveActivityInput, FfiNotificationActionKind,
    FfiNotificationCategory, FfiNotificationSource, FfiNotificationTap, FfiPushPlatform,
    FfiRegisterPushInput, NotificationCoordinatorHandle,
};

#[test]
fn notification_handle_enforces_bundle_isolation_safe_generic_and_tap_routing() {
    let handle = NotificationCoordinatorHandle::new();

    let prod = handle
        .register_push_token(FfiRegisterPushInput {
            device_id: "dev-1".into(),
            bundle_id: "ai.trygoat.mobile".into(),
            platform: FfiPushPlatform::Apns,
            push_token: "tok_prod".into(),
            aps_environment: Some("production".into()),
            app_version: Some("2.4.0".into()),
            notifications_enabled: true,
            updated_at_ms: 100,
        })
        .expect("register prod");
    assert!(prod.changed);

    let dev = handle
        .register_push_token(FfiRegisterPushInput {
            device_id: "dev-1".into(),
            bundle_id: "ai.trygoat.native.dev".into(),
            platform: FfiPushPlatform::Apns,
            push_token: "tok_dev".into(),
            aps_environment: Some("sandbox".into()),
            app_version: Some("2.5.0".into()),
            notifications_enabled: true,
            updated_at_ms: 101,
        })
        .expect("register dev");
    assert!(dev.changed);
    assert_eq!(
        handle
            .list_push_registrations_for_device("dev-1".into())
            .expect("list")
            .len(),
        2
    );

    let decision = handle
        .evaluate_incoming(
            FfiIncomingNotification {
                event_id: "evt-ffi-1".into(),
                source: FfiNotificationSource::RemotePush,
                category: FfiNotificationCategory::NeedsApproval,
                environment_id: Some("env-1".into()),
                thread_id: Some("thr-1".into()),
                bot_id: None,
                request_id: Some("req-42".into()),
                raw_title: Some("Secret Repo".into()),
                raw_subtitle: Some("Bearer SECRET_XYZ".into()),
                raw_body: Some("DROP TABLE users;".into()),
                badge_count: Some(1),
            },
            FfiNotificationPrivacyMode::SafeGeneric,
            1000,
        )
        .expect("evaluate");

    assert_eq!(decision.action, FfiNotificationActionKind::Display);
    let projected = decision.projected.expect("projected");
    assert_eq!(projected.title, "GOAT");
    assert_eq!(projected.subtitle, None);
    assert_eq!(projected.body, "An agent needs your decision");

    // Duplicate from local socket is ignored.
    let dup = handle
        .evaluate_incoming(
            FfiIncomingNotification {
                event_id: "evt-ffi-1".into(),
                source: FfiNotificationSource::LocalSocket,
                category: FfiNotificationCategory::NeedsApproval,
                environment_id: Some("env-1".into()),
                thread_id: Some("thr-1".into()),
                bot_id: None,
                request_id: Some("req-42".into()),
                raw_title: None,
                raw_subtitle: None,
                raw_body: None,
                badge_count: Some(1),
            },
            FfiNotificationPrivacyMode::SafeGeneric,
            1050,
        )
        .expect("dup");
    assert_eq!(dup.action, FfiNotificationActionKind::Ignore);

    // Live Activity respects SafeGeneric.
    let la = handle
        .evaluate_live_activity(
            FfiLiveActivityInput {
                active_count: 1,
                phase: "working".into(),
                raw_project_title: Some("PrivateProject".into()),
                raw_thread_title: Some("Secret prompt".into()),
                raw_status_detail: None,
            },
            FfiNotificationPrivacyMode::SafeGeneric,
        )
        .expect("live activity");
    assert_eq!(la.action, FfiNotificationActionKind::UpdateLiveActivity);
    assert_eq!(la.projected.title, "GOAT");
    assert_eq!(la.projected.subtitle, "1 agent active");

    // Dismiss fencing works across FFI.
    let dismiss = handle
        .evaluate_dismiss(FfiDismissDirective {
            event_id: "d-1".into(),
            environment_id: "env-1".into(),
            thread_id: "thr-1".into(),
            request_id: Some("req-42".into()),
            sequence: 1,
            badge_count: Some(0),
        })
        .expect("dismiss");
    assert_eq!(dismiss, FfiNotificationActionKind::DismissExisting);

    // Tap routing resolves to Approval and deduplicates.
    let tap = FfiNotificationTap {
        notification_id: "n-1".into(),
        category: FfiNotificationCategory::NeedsApproval,
        environment_id: Some("env-1".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: Some("req-42".into()),
    };
    let target = handle
        .route_tap(tap.clone(), vec!["env-1".into()])
        .expect("route");
    assert_eq!(
        target,
        Some(FfiDeepLinkTarget::Approval {
            environment_id: "env-1".into(),
            request_id: "req-42".into(),
            thread_id: Some("thr-1".into()),
        })
    );
    assert_eq!(
        handle
            .route_tap(tap, vec!["env-1".into()])
            .expect("dup tap"),
        None
    );
}
