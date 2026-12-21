use crate::core_platform_ffi::{FfiDeepLinkTarget, FfiNotificationPrivacyMode};

use super::{
    FfiDismissDirective, FfiIncomingNotification, FfiLiveActivityInput, FfiNotificationActionKind,
    FfiNotificationCategory, FfiNotificationSource, FfiNotificationTap, FfiPushPlatform,
    FfiRegisterPushInput, FfiTapRouteOutcome, NotificationCoordinatorHandle,
};

#[test]
fn notification_handle_enforces_bundle_isolation_safe_generic_and_tap_routing() {
    let handle = NotificationCoordinatorHandle::new();

    let prod_input = FfiRegisterPushInput {
        device_id: "dev-1".into(),
        bundle_id: "ai.trygoat.mobile".into(),
        platform: FfiPushPlatform::Apns,
        push_token: "tok_prod_secret_99".into(),
        aps_environment: Some("production".into()),
        app_version: Some("2.4.0".into()),
        notifications_enabled: true,
        updated_at_ms: 100,
    };
    // P2-6: FFI Debug representation never exposes raw push tokens.
    assert!(!format!("{prod_input:?}").contains("tok_prod_secret_99"));

    let prod = handle
        .register_push_token(prod_input)
        .expect("register prod");
    assert!(prod.changed);
    assert!(!format!("{:?}", prod.record).contains("tok_prod_secret_99"));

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

    // Round 2 P1-1 & P1-2: Unicode URLs/headers and JSON arrays/escapes in FullPreview never
    // panic, never poison the handle, and never retain credentials.
    for (idx, body) in [
        "https://host/서울?token=CANARY",
        "note Cookie: café=CANARY",
        "https://a:CANARY@host/é",
        "https://a:CANARY)xyz@host/",
        "https://a:CANARY'xyz@host/",
        "https://[::1]/?%74oken=CANARY",
        "https://x/,https://user:CANARY@host/",
        "{\"token\":[\"CANARY\"]}",
        "{\"to\\u006ben\":\"CANARY\"}",
        "reported \"password=CANARY\"",
        "{\"message\":\"retry with access_token=CANARY\"}",
        "{\"message\":\"retry with password=\\\"CANARY\\\"\"}",
        "{\"message\":\"password=\\\"a\\\\\\\"CANARY\\\"\"}",
        "{\"message\":\"password=\\\"a\\\\\\\\\\\" token=\\\"CANARY\\\"\"}",
        "goat2://pair?relay=wss://user:CANARY@relay.trygoat.ai/ws",
        "goat2://pair?relay=wss://a%2fb:CANARY@relay.trygoat.ai/ws",
        "goat2://pair?relay=wss://user:CANARY%40relay.trygoat.ai/ws",
        "goat2://pair?relay=https://relay.trygoat.ai/%3Ftoken%3DCANARY",
        "goat2://pair?relay=wss%3A%2F%2Fuser%3ACANARY%40relay.trygoat.ai%2Fws",
        "{\"msg\":\"goat2://pair?relay=https://relay.trygoat.ai/%22%3Ftoken%3DCANARY\",\"password\":\"CANARY\"}",
        "headers Cookie: theme=dark); sid=CANARY",
        "headers Cookie: theme={dark}; sid=CANARY",
        "token eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ1c2VyXzEifQ.CANARY_SIG_1234.",
        "prefix-ghp_CANARY_TOKEN_9876543210",
    ]
    .iter()
    .enumerate()
    {
        let res = handle
            .evaluate_incoming(
                FfiIncomingNotification {
                    event_id: format!("evt-utf8-{idx}"),
                    source: FfiNotificationSource::LocalSocket,
                    category: FfiNotificationCategory::NeedsApproval,
                    environment_id: Some("env-1".into()),
                    thread_id: Some("thr-1".into()),
                    bot_id: None,
                    request_id: Some(format!("req-u-{idx}")),
                    raw_title: Some("Alert".into()),
                    raw_subtitle: None,
                    raw_body: Some((*body).into()),
                    badge_count: None,
                },
                FfiNotificationPrivacyMode::FullPreview,
                2000 + idx as u64,
            )
            .expect("must not panic or poison");
        let projected_body = res.projected.expect("projected").body;
        assert!(
            !projected_body.contains("CANARY"),
            "FullPreview leaked CANARY for {body:?}: {projected_body:?}"
        );
    }

    // Subsequent unrelated SafeGeneric call still succeeds cleanly (handle is never poisoned).
    assert_eq!(
        handle
            .evaluate_incoming(
                FfiIncomingNotification {
                    event_id: "evt-after-utf8".into(),
                    source: FfiNotificationSource::RemotePush,
                    category: FfiNotificationCategory::NeedsApproval,
                    environment_id: Some("env-1".into()),
                    thread_id: Some("thr-1".into()),
                    bot_id: None,
                    request_id: Some("req-after".into()),
                    raw_title: None,
                    raw_subtitle: None,
                    raw_body: None,
                    badge_count: None,
                },
                FfiNotificationPrivacyMode::SafeGeneric,
                3000,
            )
            .expect("handle healthy")
            .action,
        FfiNotificationActionKind::Display
    );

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

    // P1-4: Independent request/thread dismissals are preserved across FFI.
    assert_eq!(
        handle
            .evaluate_dismiss(FfiDismissDirective {
                event_id: "d-1".into(),
                environment_id: "env-1".into(),
                thread_id: "thr-a".into(),
                request_id: Some("req-42".into()),
                sequence: 5,
                badge_count: Some(0),
            })
            .expect("dismiss req-42"),
        FfiNotificationActionKind::DismissExisting
    );
    assert_eq!(
        handle
            .evaluate_dismiss(FfiDismissDirective {
                event_id: "d-2".into(),
                environment_id: "env-1".into(),
                thread_id: "thr-b".into(),
                request_id: None,
                sequence: 4,
                badge_count: Some(0),
            })
            .expect("dismiss thr-b"),
        FfiNotificationActionKind::DismissExisting
    );

    // P2-4: Cold-start tap defers when catalog is not ready, then routes once catalog loads.
    let tap = FfiNotificationTap {
        notification_id: "n-1".into(),
        category: FfiNotificationCategory::NeedsApproval,
        environment_id: Some("env-1".into()),
        thread_id: Some("thr-1".into()),
        bot_id: None,
        request_id: Some("req-42".into()),
    };
    assert_eq!(
        handle
            .route_tap_with_catalog(tap.clone(), vec![], false)
            .expect("defer"),
        FfiTapRouteOutcome::DeferredCatalogNotReady
    );
    assert_eq!(
        handle
            .route_tap_with_catalog(tap.clone(), vec!["env-1".into()], true)
            .expect("route"),
        FfiTapRouteOutcome::Routed {
            target: FfiDeepLinkTarget::Approval {
                environment_id: "env-1".into(),
                request_id: "req-42".into(),
                thread_id: Some("thr-1".into()),
            }
        }
    );
    assert_eq!(
        handle
            .route_tap_with_catalog(tap, vec!["env-1".into()], true)
            .expect("dup tap"),
        FfiTapRouteOutcome::Duplicate
    );
}

#[test]
fn ffi_push_normalizer_routes_apns_and_fcm_payloads_and_blocks_quishing() {
    use std::collections::HashMap;

    use crate::notifications_ffi::{
        FfiCanonicalPushRoute, FfiPushPlatform, NotificationCoordinatorHandle,
        normalize_push_payload_json, normalize_push_payload_map,
    };

    let fcm_map: HashMap<String, String> = [
        ("kind".into(), "bot_reply".into()),
        ("botId".into(), "main".into()),
        ("nodeId".into(), "node-mac-studio".into()),
    ]
    .into_iter()
    .collect();
    let res =
        normalize_push_payload_map(Some(FfiPushPlatform::Fcm), fcm_map).expect("normalize map");
    assert_eq!(
        res.route,
        FfiCanonicalPushRoute::Bot {
            environment_id: Some("node-mac-studio".into()),
            machine_id: Some("node-mac-studio".into()),
            bot_id: Some("main".into()),
            thread_id: None,
        }
    );

    let handle = NotificationCoordinatorHandle::new();
    let apns = handle
        .normalize_push_payload_json(
            Some(FfiPushPlatform::Apns),
            r#"{"aps":{"badge":2},"kind":"handoff","environmentId":"env-1","handoffId":"ho-77"}"#
                .into(),
        )
        .expect("normalize json");
    assert_eq!(apns.badge_count, Some(2));
    assert_eq!(
        apns.route,
        FfiCanonicalPushRoute::Handoff {
            environment_id: Some("env-1".into()),
            machine_id: None,
            handoff_id: Some("ho-77".into()),
            thread_id: None,
        }
    );
    assert_eq!(apns.canonical_path.as_deref(), Some("handoffs/env-1/ho-77"));

    assert!(
        normalize_push_payload_json(
            Some(FfiPushPlatform::Apns),
            r#"{"deepLink":"goat2://approve/evil"}"#.into(),
        )
        .is_err()
    );
}
