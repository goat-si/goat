//! Handler tests for v2 routing identifiers and dismiss (`push_routing_test.go`, `push_dismiss_routing_test.go`) and
//! the signed message vectors.

use std::time::Duration;

use crate::extensions::push::http::{
    PushNotifyRequest, push_notify_message, push_notify_message_v2,
};
use crate::extensions::push::provider::{
    PUSH_KIND_BOT_REPLY, PUSH_KIND_DISMISS, PUSH_KIND_NEEDS_YOU, PUSH_KIND_TURN_COMPLETED,
    PUSH_KIND_TURN_FAILED, PUSH_PLATFORM_ANDROID, PUSH_PLATFORM_IOS,
};
use crate::extensions::push::service::PushConfig;
use crate::extensions::push::service::testutil::{Env, ident, sign_notify, signed_reg};

#[test]
fn p3d_notify_message_vectors_match_go() {
    let got = push_notify_message_v2(
        "a",
        "e",
        "bot_reply",
        &[],
        None,
        Some(2),
        12,
        "thr_1",
        "main",
        "node1",
    );
    assert_eq!(
        got,
        b"pen-push/2 notify\x00a\x00e\x00bot_reply\x00\x00\x002\x0012\x00thr_1\x00main\x00node1"
    );
    let got = push_notify_message(
        "acct",
        "ev",
        "needs_you",
        &["d1".into(), "d2".into()],
        Some(60),
        None,
        -5,
    );
    assert_eq!(
        got,
        b"pen-push/1 notify\x00acct\x00ev\x00needs_you\x00d1,d2\x0060\x00\x00-5"
    );
    let reg = crate::extensions::push::http::push_register_message(
        "dev", "acct", "ios", "tok", "sandbox", 7,
    );
    assert_eq!(
        reg,
        b"pen-push/1 register\x00dev\x00acct\x00ios\x00tok\x00sandbox\x007"
    );
    let unreg = crate::extensions::push::http::push_unregister_message("dev", "acct", 9);
    assert_eq!(unreg, b"pen-push/1 unregister\x00dev\x00acct\x009");
}

#[tokio::test]
async fn p3d_notify_routing_and_anti_spoofing() {
    let env = Env::new(
        PushConfig {
            coalesce_window: Duration::from_nanos(1),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, phone2, host) = (ident(), ident(), ident());
    let now = env.now_ms();
    // Register one iOS and one Android device.
    let ios = signed_reg(
        &phone,
        "acct-1",
        "dev-ios",
        PUSH_PLATFORM_IOS,
        "aabbccdd",
        "sandbox",
        now,
    );
    let (code, msg) = env
        .put(
            &ios,
            &env.gate.ent("acct-1", &phone.node_id(), &["push:register"]),
        )
        .await;
    assert_eq!(code, 200, "ios register failed: {msg}");
    let and = signed_reg(
        &phone2,
        "acct-1",
        "dev-and",
        PUSH_PLATFORM_ANDROID,
        "fcm-tok-1",
        "production",
        now,
    );
    let (code, msg) = env
        .put(
            &and,
            &env.gate
                .ent("acct-1", &phone2.node_id(), &["push:register"]),
        )
        .await;
    assert_eq!(code, 200, "android register failed: {msg}");
    let host_ent = env.gate.ent("acct-1", &host.node_id(), &["push:notify"]);
    let base = |event: &str, kind: &str| PushNotifyRequest {
        account_id: "acct-1".into(),
        event_id: event.into(),
        kind: kind.into(),
        ts_ms: now,
        ..PushNotifyRequest::default()
    };

    // 1. A valid v2 notify carries threadId, botId, environmentId and badgeHint to both platforms.
    let mut q = base("ev-v2-1", PUSH_KIND_BOT_REPLY);
    q.badge_hint = Some(3);
    q.thread_id = "thr_abc".into();
    q.bot_id = "main".into();
    q.environment_id = host.node_id();
    let (code, body) = env
        .notify_raw(sign_notify(&host, q).to_json(), &host_ent)
        .await;
    assert_eq!(code, 202, "{body}");
    for sent in [env.ios.next().await, env.android.next().await] {
        assert_eq!(
            (sent.msg.thread_id.as_str(), sent.msg.bot_id.as_str()),
            ("thr_abc", "main")
        );
        assert_eq!(
            (sent.msg.environment_id.clone(), sent.msg.badge),
            (host.node_id(), Some(3))
        );
    }

    // 2. A spoofed environmentId (not the signing host's node id) is refused 403.
    let mut q = base("ev-spoof", PUSH_KIND_NEEDS_YOU);
    q.thread_id = "thr_abc".into();
    q.environment_id = ident().node_id();
    assert_eq!(
        env.notify_raw(sign_notify(&host, q).to_json(), &host_ent)
            .await,
        (403, "environmentId mismatch\n".into())
    );

    // 3. A threadId that is not an opaque id (spaces) is refused 400.
    let mut q = base("ev-bad-id", PUSH_KIND_NEEDS_YOU);
    q.thread_id = "chat text with spaces".into();
    q.environment_id = host.node_id();
    assert_eq!(
        env.notify_raw(sign_notify(&host, q).to_json(), &host_ent)
            .await
            .0,
        400
    );

    // 4. A v1 signature paired with routing fields is refused 401.
    let mut q = base("ev-downgrade", PUSH_KIND_NEEDS_YOU);
    let v1 = push_notify_message(
        "acct-1",
        "ev-downgrade",
        PUSH_KIND_NEEDS_YOU,
        &[],
        None,
        None,
        now,
    );
    q.thread_id = "thr_abc".into();
    q.environment_id = host.node_id();
    q.pub_key = host.sign_pub_b64();
    q.signature = crate::extensions::push::service::testutil::b64(&host.sign_ed25519(&v1).unwrap());
    assert_eq!(env.notify_raw(q.to_json(), &host_ent).await.0, 401);

    // 5. turn_completed and turn_failed carry their own copy and per-thread collapse ids of at most 64 bytes, even
    // for a 128-byte threadId.
    let long_thread = format!("thr_{}", "a".repeat(124));
    let mut q = base("ev-turn-1", PUSH_KIND_TURN_COMPLETED);
    q.thread_id = long_thread;
    q.environment_id = host.node_id();
    assert_eq!(
        env.notify_raw(sign_notify(&host, q).to_json(), &host_ent)
            .await
            .0,
        202
    );
    let turn = env.ios.next().await;
    assert_eq!(turn.msg.body, "Turn finished");
    assert!(
        turn.msg.collapse_id.starts_with("goat-turn:") && turn.msg.collapse_id.len() == 42,
        "{}",
        turn.msg.collapse_id
    );
    env.android.next().await;
    let mut q = base("ev-turn-2", PUSH_KIND_TURN_FAILED);
    q.thread_id = "thr_short".into();
    q.environment_id = host.node_id();
    assert_eq!(
        env.notify_raw(sign_notify(&host, q).to_json(), &host_ent)
            .await
            .0,
        202
    );
    let fail = env.ios.next().await;
    assert_eq!(
        (fail.msg.body.as_str(), fail.msg.collapse_id.as_str()),
        ("Turn failed", "goat-turn:thr_short")
    );
}

#[tokio::test]
async fn p3d_notify_dismiss_needs_thread_and_reaches_devices() {
    let env = Env::new(
        PushConfig {
            coalesce_window: Duration::from_nanos(1),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, host) = (ident(), ident());
    let now = env.now_ms();
    let reg = signed_reg(
        &phone,
        "acct-1",
        "dev-ios",
        PUSH_PLATFORM_IOS,
        "aabbccdd",
        "sandbox",
        now,
    );
    assert_eq!(
        env.put(
            &reg,
            &env.gate.ent("acct-1", &phone.node_id(), &["push:register"])
        )
        .await
        .0,
        200
    );
    let host_ent = env.gate.ent("acct-1", &host.node_id(), &["push:notify"]);
    let post = |event: &str, thread: &str| {
        let mut q = PushNotifyRequest {
            account_id: "acct-1".into(),
            event_id: event.into(),
            kind: PUSH_KIND_DISMISS.into(),
            badge_hint: Some(0),
            thread_id: thread.into(),
            ts_ms: now,
            ..PushNotifyRequest::default()
        };
        if !thread.is_empty() {
            q.environment_id = host.node_id();
        }
        sign_notify(&host, q).to_json()
    };
    assert_eq!(
        env.notify_raw(post("ev-dismiss-0", ""), &host_ent).await.0,
        400,
        "dismiss without threadId"
    );
    let (code, body) = env
        .notify_raw(post("ev-dismiss-1", "thr_abc"), &host_ent)
        .await;
    assert_eq!(code, 202, "dismiss: {body}");
    let sent = env.ios.next().await;
    assert_eq!(
        (
            sent.msg.kind.as_str(),
            sent.msg.thread_id.as_str(),
            sent.msg.title.as_str()
        ),
        (PUSH_KIND_DISMISS, "thr_abc", "")
    );
    assert_eq!(sent.msg.badge, Some(0));
}
