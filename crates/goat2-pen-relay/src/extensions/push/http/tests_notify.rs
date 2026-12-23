//! Handler tests for notify (`push_test.go`): authorization, coalescing, rate limits, pruning, targets, dedupe
//! capacity, the delivery queue and the pre-auth source limit.

use std::sync::Arc;
use std::time::Duration;

use crate::extensions::push::http::PushNotifyRequest;
use crate::extensions::push::provider::{
    PUSH_KIND_BOT_REPLY, PUSH_KIND_DISMISS, PUSH_KIND_NEEDS_YOU, PUSH_PLATFORM_ANDROID,
    PUSH_PLATFORM_IOS, PushOutcome, PushProvider,
};
use crate::extensions::push::service::testutil::{
    ACCT, BlockingProvider, Env, IOS_TOKEN, ident, sign_notify, signed_notify, signed_reg, wait_for,
};
use crate::extensions::push::service::{DEFAULT_PUSH_HOST_BURST, PushConfig, PushNotifyResult};

fn ids(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("d{i}")).collect()
}

#[tokio::test]
async fn p3d_notify_authorization() {
    let e = Env::new(PushConfig::default(), true); // multi-tenant: explicit scopes enforced
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink", "control"]);
    let q = signed_notify(
        &host,
        ACCT,
        "ev-1",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );

    assert_eq!(e.notify(&q, "").await.0, 401, "no entitlement");
    // A phone-scoped token cannot ring the doorbell, even signed by the phone.
    let pq = signed_notify(
        &phone,
        ACCT,
        "ev-1",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );
    let phone_ent = e.gate.ent(ACCT, &phone.node_id(), &["client", "control"]);
    assert_eq!(
        e.notify_raw(pq.to_json(), &phone_ent).await,
        (403, "entitlement scope denied\n".into())
    );
    // A host entitlement for another node: the signer is not the entitled host.
    let other_node = e.gate.ent(ACCT, &ident().node_id(), &["uplink"]);
    assert_eq!(
        e.notify_raw(q.to_json(), &other_node).await,
        (403, "entitlement node mismatch\n".into())
    );
    // A host entitlement without nodeId.
    assert_eq!(
        e.notify(&q, &e.gate.ent(ACCT, "", &["uplink"])).await.0,
        403,
        "no node id"
    );
    // Another account's host cannot ring this account.
    let else_ent = e.gate.ent("acct_else", &host.node_id(), &["uplink"]);
    assert_eq!(
        e.notify_raw(q.to_json(), &else_ent).await,
        (403, "entitlement account mismatch\n".into())
    );
    // Tampered fields break the signature.
    let mut tampered = q.clone();
    tampered.kind = PUSH_KIND_BOT_REPLY.into();
    assert_eq!(
        e.notify_raw(tampered.to_json(), &host_ent).await,
        (401, "bad signature\n".into())
    );
    let stale = signed_notify(
        &host,
        ACCT,
        "ev-1",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms() - 6 * 60 * 1000,
    );
    assert_eq!(
        e.notify_raw(stale.to_json(), &host_ent).await,
        (401, "timestamp outside allowed skew\n".into())
    );
    e.ios.none();

    // Content fields are refused outright: the relay never accepts chat text, bot names or args.
    let b = String::from_utf8(q.to_json()).unwrap();
    for extra in [
        r#""body":"secret reply""#,
        r#""botName":"x""#,
        r#""title":"x""#,
        r#""args":{}"#,
        r#""data":{}"#,
    ] {
        let raw = b.replacen(r#"{"accountId""#, &format!(r#"{{{extra},"accountId""#), 1);
        assert_eq!(
            e.notify_raw(raw.into_bytes(), &host_ent).await,
            (400, "malformed body\n".into()),
            "{extra}"
        );
    }
    assert_eq!(
        e.notify_raw(vec![b' '; 65 << 10], &host_ent).await,
        (413, "body too large\n".into())
    );

    let bad = |f: &dyn Fn(&mut PushNotifyRequest)| {
        let mut r = PushNotifyRequest {
            account_id: ACCT.into(),
            event_id: "ev-2".into(),
            kind: PUSH_KIND_NEEDS_YOU.into(),
            ts_ms: e.now_ms(),
            ..PushNotifyRequest::default()
        };
        f(&mut r);
        sign_notify(&host, r)
    };
    let cases: Vec<(&str, PushNotifyRequest, &str)> = vec![
        (
            "kind",
            bad(&|r| r.kind = "chat".into()),
            "bad notify request",
        ),
        (
            "event id",
            bad(&|r| r.event_id = "e".repeat(129)),
            "bad notify request",
        ),
        (
            "account",
            bad(&|r| r.account_id = ".acct".into()),
            "bad notify request",
        ),
        (
            "badge high",
            bad(&|r| r.badge_hint = Some(2_000_000)),
            "bad badgeHint",
        ),
        (
            "badge neg",
            bad(&|r| r.badge_hint = Some(-1)),
            "bad badgeHint",
        ),
        ("ttl zero", bad(&|r| r.ttl_sec = Some(0)), "bad ttlSec"),
        ("needs ttl", bad(&|r| r.ttl_sec = Some(7200)), "bad ttlSec"),
        (
            "reply ttl",
            bad(&|r| {
                r.kind = PUSH_KIND_BOT_REPLY.into();
                r.ttl_sec = Some(86_401)
            }),
            "bad ttlSec",
        ),
        (
            "dup targets",
            bad(&|r| r.target_device_ids = Some(vec!["a".into(), "a".into()])),
            "bad targetDeviceIds",
        ),
        (
            "many targets",
            bad(&|r| r.target_device_ids = Some(ids(17))),
            "bad targetDeviceIds",
        ),
        (
            "bad target",
            bad(&|r| r.target_device_ids = Some(vec!["a b".into()])),
            "bad targetDeviceIds",
        ),
        (
            "thread",
            bad(&|r| r.thread_id = ".thr".into()),
            "bad threadId",
        ),
        ("bot", bad(&|r| r.bot_id = "a..b".into()), "bad botId"),
        (
            "environment",
            bad(&|r| r.environment_id = "x y".into()),
            "bad environmentId",
        ),
        (
            "dismiss",
            bad(&|r| {
                r.kind = PUSH_KIND_DISMISS.into();
                r.badge_hint = Some(0)
            }),
            "dismiss needs threadId and badgeHint",
        ),
    ];
    for (name, r, text) in cases {
        assert_eq!(
            e.notify_raw(r.to_json(), &host_ent).await,
            (400, format!("{text}\n")),
            "{name}"
        );
    }
    // An empty (non-nil) target list, which Go's own encoder never writes.
    let raw = String::from_utf8(bad(&|_| {}).to_json()).unwrap().replacen(
        r#""kind""#,
        r#""targetDeviceIds":[],"kind""#,
        1,
    );
    assert_eq!(
        e.notify_raw(raw.into_bytes(), &host_ent).await,
        (400, "bad targetDeviceIds\n".into())
    );
    let mut bad_key = q.clone();
    bad_key.pub_key = "A".repeat(10);
    assert_eq!(
        e.notify_raw(bad_key.to_json(), &host_ent).await,
        (400, "bad key or signature\n".into())
    );

    let (code, res) = e.notify(&q, &host_ent).await;
    assert!(
        code == 202 && res.accepted == 1,
        "authorized notify: {code} {res:?}"
    );
    let s = e.ios.next().await;
    assert_eq!(s.target.token, IOS_TOKEN);
    assert_eq!(
        (
            s.msg.title.as_str(),
            s.msg.body.as_str(),
            s.msg.event_id.as_str(),
            s.msg.kind.as_str()
        ),
        ("GOAT", "Needs your attention", "ev-1", PUSH_KIND_NEEDS_YOU)
    );
    assert_eq!(
        (s.msg.ttl, s.msg.collapse_id.as_str()),
        (Duration::from_secs(300), "")
    );
    // The same signed request replayed: deduped, nothing sent.
    let (code, res) = e.notify(&q, &host_ent).await;
    assert!(
        code == 202 && res.duplicate == 1 && res.accepted == 0,
        "replayed notify: {code} {res:?}"
    );
    e.ios.none();
}

#[tokio::test]
async fn p3d_notify_answer_is_gos_json() {
    let e = Env::new(PushConfig::default(), false);
    let host = ident();
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let q = signed_notify(
        &host,
        ACCT,
        "ev-1",
        PUSH_KIND_NEEDS_YOU,
        Some(vec!["nope".into()]),
        Some(60),
        Some(3),
        e.now_ms(),
    );
    let (code, body) = e.notify_raw(q.to_json(), &host_ent).await;
    assert_eq!(code, 202);
    assert_eq!(
        body,
        "{\"accepted\":0,\"coalesced\":0,\"duplicate\":0,\"rateLimited\":0,\"unavailable\":1}\n"
    );
}

#[tokio::test(start_paused = true)]
async fn p3d_needs_you_is_never_coalesced() {
    let e = Env::new(
        PushConfig {
            coalesce_window: Duration::from_secs(3600),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "android", "fcm:token-1")
        .await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    // A bot_reply opens an hour-long coalescing window...
    let (code, res) = e
        .notify(
            &signed_notify(
                &host,
                ACCT,
                "r-1",
                PUSH_KIND_BOT_REPLY,
                None,
                None,
                None,
                e.now_ms(),
            ),
            &host_ent,
        )
        .await;
    assert!(
        code == 202 && res.accepted == 1,
        "bot_reply: {code} {res:?}"
    );
    let s = e.android.next().await;
    assert_eq!(
        (s.msg.body.as_str(), s.msg.collapse_id.as_str()),
        ("New bot reply", "goat-bot-reply")
    );
    // ...yet every distinct needs_you inside it rings at once.
    for i in 0..5 {
        let ev = format!("ny-{i}");
        let (code, res) = e
            .notify(
                &signed_notify(
                    &host,
                    ACCT,
                    &ev,
                    PUSH_KIND_NEEDS_YOU,
                    None,
                    None,
                    None,
                    e.now_ms(),
                ),
                &host_ent,
            )
            .await;
        assert!(
            code == 202 && res.accepted == 1 && res.coalesced == 0,
            "needs_you {i}: {code} {res:?}"
        );
        let s = e.android.next().await;
        assert_eq!(
            (s.msg.event_id.as_str(), s.msg.kind.as_str()),
            (ev.as_str(), PUSH_KIND_NEEDS_YOU)
        );
    }
    assert_eq!(e.push.stats().coalesced, 0);
}

#[tokio::test(start_paused = true)]
async fn p3d_bot_reply_burst_is_coalesced() {
    let e = Env::new(
        PushConfig {
            coalesce_window: Duration::from_millis(300),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    for i in 0..6 {
        let q = signed_notify(
            &host,
            ACCT,
            &format!("r-{i}"),
            PUSH_KIND_BOT_REPLY,
            None,
            None,
            None,
            e.now_ms(),
        );
        let (code, res) = e.notify(&q, &host_ent).await;
        assert_eq!(code, 202, "bot_reply {i}");
        let want = if i == 0 {
            PushNotifyResult {
                accepted: 1,
                ..Default::default()
            }
        } else {
            PushNotifyResult {
                coalesced: 1,
                ..Default::default()
            }
        };
        assert_eq!(res, want, "bot_reply {i}");
    }
    assert_eq!(e.ios.next().await.msg.event_id, "r-0", "first send");
    // When the window ends, one notification carries the latest event.
    let s = e.ios.next().await;
    assert_eq!(
        (s.msg.event_id.as_str(), s.msg.body.as_str()),
        ("r-5", "New bot reply"),
        "trailing send"
    );
    let push = e.push.clone();
    wait_for("deliveries counted", || push.stats().delivered >= 2).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    e.ios.none();
    let st = e.push.stats();
    assert_eq!((st.coalesced, st.delivered), (5, 2), "{st:?}");
}

#[tokio::test]
async fn p3d_rate_limits_host_and_device() {
    let cfg = PushConfig {
        host_rate: 0.001,
        host_burst: 3.0,
        device_rate: 0.001,
        device_burst: 2.0,
        ..PushConfig::default()
    };
    let e = Env::new(cfg, false);
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let mut got = Vec::new();
    for i in 0..4 {
        let (code, res) = e
            .notify(
                &signed_notify(
                    &host,
                    ACCT,
                    &format!("n-{i}"),
                    PUSH_KIND_NEEDS_YOU,
                    None,
                    None,
                    None,
                    e.now_ms(),
                ),
                &host_ent,
            )
            .await;
        got.push(format!("{code}/{}/{}", res.accepted, res.rate_limited));
    }
    // Device burst 2: two delivered, the third rate limited; host burst 3: the fourth is 429.
    assert_eq!(got.join(" "), "202/1/0 202/1/0 202/0/1 429/0/0");
    let st = e.push.stats();
    assert_eq!((st.rate_limited, st.host_limited), (1, 1));
}

#[tokio::test]
async fn p3d_token_gone_is_pruned() {
    let e = Env::new(PushConfig::default(), false);
    e.ios.set_outcome(PushOutcome::TokenGone);
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let (code, res) = e
        .notify(
            &signed_notify(
                &host,
                ACCT,
                "n-1",
                PUSH_KIND_NEEDS_YOU,
                None,
                None,
                None,
                e.now_ms(),
            ),
            &host_ent,
        )
        .await;
    assert!(code == 202 && res.accepted == 1, "notify: {code} {res:?}");
    e.ios.next().await;
    let push = e.push.clone();
    wait_for("token pruned", || push.stats().registered == 0).await;
    let q = signed_notify(
        &host,
        ACCT,
        "n-2",
        PUSH_KIND_NEEDS_YOU,
        Some(vec!["dev-1".into()]),
        None,
        None,
        e.now_ms(),
    );
    let (code, res) = e.notify(&q, &host_ent).await;
    assert!(
        code == 202 && res.unavailable == 1,
        "notify after prune: {code} {res:?}"
    );
    assert_eq!(e.push.stats().pruned, 1);
    // The prune left a tombstone: the old register stays refused.
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let old = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    assert_eq!(e.put(&old, &ent).await.0, 409);
}

#[tokio::test]
async fn p3d_targets_and_unconfigured_platform() {
    let e = {
        let mut e = Env::new(PushConfig::default(), false);
        // Only iOS is configured; Android registrations are kept but not delivered.
        e.restart(None);
        e
    };
    let (phone, host) = (ident(), ident());
    assert!(e.push.enabled(PUSH_PLATFORM_IOS) && !e.push.enabled(PUSH_PLATFORM_ANDROID));
    e.register_device(&phone, "dev-ios", "ios", IOS_TOKEN).await;
    e.register_device(&phone, "dev-and", "android", "fcm-token")
        .await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let (code, res) = e
        .notify(
            &signed_notify(
                &host,
                ACCT,
                "n-1",
                PUSH_KIND_NEEDS_YOU,
                None,
                None,
                None,
                e.now_ms(),
            ),
            &host_ent,
        )
        .await;
    assert!(
        code == 202 && res.accepted == 1 && res.unavailable == 1,
        "all devices: {code} {res:?}"
    );
    e.ios.next().await;
    let q = signed_notify(
        &host,
        ACCT,
        "n-2",
        PUSH_KIND_NEEDS_YOU,
        Some(vec!["dev-and".into(), "nope".into()]),
        None,
        None,
        e.now_ms(),
    );
    let (code, res) = e.notify(&q, &host_ent).await;
    assert!(
        code == 202 && res.accepted == 0 && res.unavailable == 2,
        "targets: {code} {res:?}"
    );
    e.ios.none();
    assert_eq!(e.push.stats().disabled, 2);
}

#[tokio::test]
async fn p3d_dedupe_full_refuses_instead_of_evicting() {
    let e = Env::new(
        PushConfig {
            dedupe_entries: 2,
            ..PushConfig::default()
        },
        false,
    );
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let first = signed_notify(
        &host,
        ACCT,
        "ev-1",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );
    let second = signed_notify(
        &host,
        ACCT,
        "ev-2",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );
    for (i, q) in [&first, &second].into_iter().enumerate() {
        let (code, res) = e.notify(q, &host_ent).await;
        assert!(
            code == 202 && res.accepted == 1,
            "notify {i}: {code} {res:?}"
        );
        e.ios.next().await;
    }
    let third = signed_notify(
        &host,
        ACCT,
        "ev-3",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );
    assert_eq!(
        e.notify_raw(third.to_json(), &host_ent).await,
        (503, "push unavailable\n".into())
    );
    let (code, res) = e.notify(&first, &host_ent).await;
    assert!(
        code == 202 && res.duplicate == 1,
        "replay of first event: {code} {res:?}"
    );
    e.ios.none();
    // Entries expire after 2*skew+1m; then the table has room again.
    e.clock.advance(Duration::from_secs(11 * 60 + 1));
    let fourth = signed_notify(
        &host,
        ACCT,
        "ev-4",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );
    assert_eq!(e.notify(&fourth, &host_ent).await.1.accepted, 1);
}

#[tokio::test]
async fn p3d_queue_full_does_not_poison_retry() {
    let bp = BlockingProvider::new();
    let mut cfg = PushConfig {
        workers: 1,
        queue_size: 1,
        ..PushConfig::default()
    };
    cfg.providers.insert(
        PUSH_PLATFORM_IOS.into(),
        bp.clone() as Arc<dyn PushProvider>,
    );
    let e = Env::new(cfg, false);
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let send = |ev: &'static str| {
        let q = signed_notify(
            &host,
            ACCT,
            ev,
            PUSH_KIND_NEEDS_YOU,
            None,
            None,
            None,
            e.now_ms(),
        );
        let e = &e;
        let host_ent = host_ent.clone();
        async move {
            let (code, res) = e.notify(&q, &host_ent).await;
            assert_eq!(code, 202, "{ev}");
            res
        }
    };
    assert_eq!(send("n-1").await.accepted, 1);
    assert_eq!(bp.started().await, "n-1", "the worker holds n-1");
    assert_eq!(send("n-2").await.accepted, 1);
    let res = send("n-3").await;
    assert_eq!(res.unavailable, 1, "n-3 with the queue full: {res:?}");
    bp.release_one(); // n-1 done; the worker takes n-2
    assert_eq!(bp.started().await, "n-2");
    let res = send("n-3").await;
    assert!(
        res.accepted == 1 && res.duplicate == 0,
        "retry of n-3: {res:?}"
    );
    assert_eq!(e.push.stats().dropped, 1);
    bp.release_one();
    bp.release_one();
}

#[tokio::test]
async fn p3d_prune_keeps_device_when_tombstones_full() {
    let e = Env::new(
        PushConfig {
            max_devices: 1,
            ..PushConfig::default()
        },
        false,
    );
    e.ios.set_outcome(PushOutcome::TokenGone);
    let (phone, host) = (ident(), ident());
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let ts = e.now_ms();
    let r = signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "production", ts);
    assert_eq!(e.put(&r, &ent).await.0, 200);
    assert_eq!(e.del(&phone, ACCT, "dev-1", ts + 1, &ent).await.0, 204);
    e.register_device(&phone, "dev-2", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let (code, res) = e
        .notify(
            &signed_notify(
                &host,
                ACCT,
                "n-1",
                PUSH_KIND_NEEDS_YOU,
                None,
                None,
                None,
                e.now_ms(),
            ),
            &host_ent,
        )
        .await;
    assert!(code == 202 && res.accepted == 1, "notify: {code} {res:?}");
    e.ios.next().await;
    let push = e.push.clone();
    wait_for("delivery outcome counted", || {
        let s = push.stats();
        s.failed > 0 || s.pruned > 0
    })
    .await;
    let st = e.push.stats();
    assert!(
        st.registered == 1 && st.pruned == 0,
        "pruned without a tombstone: {st:?}"
    );
}

#[tokio::test]
async fn p3d_notify_pre_auth_source_rate_limit() {
    let e = Env::new(PushConfig::default(), false);
    let body = br#"{"accountId":"acct_push_1","eventId":"ev-flood","kind":"needs_you","tsMs":1,"pubKey":"bad","signature":"bad"}"#;
    let mut got429 = None;
    for i in 0..150 {
        let (code, _, h) = e
            .request(hyper::Method::POST, "/v1/push/notify", body.to_vec(), &[])
            .await;
        if code == 429 {
            assert_eq!(h["retry-after"], "1");
            got429 = Some(i);
            break;
        }
        assert_eq!(code, 400, "request {i}");
    }
    // Burst max(100, HostBurst): the 101st request is refused.
    assert_eq!(got429, Some(100));

    // A legitimate host firing a full default host burst on a fresh relay is never blocked by the source limiter.
    let e2 = Env::new(
        PushConfig {
            device_burst: 100.0,
            ..PushConfig::default()
        },
        false,
    );
    let (phone, host) = (ident(), ident());
    e2.register_device(&phone, "dev-burst", "ios", IOS_TOKEN)
        .await;
    let host_ent = e2.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    for i in 0..DEFAULT_PUSH_HOST_BURST as usize {
        let q = signed_notify(
            &host,
            ACCT,
            &format!("burst-ev-{i}"),
            PUSH_KIND_NEEDS_YOU,
            None,
            None,
            None,
            e2.now_ms(),
        );
        let (code, res) = e2.notify(&q, &host_ent).await;
        assert!(
            code == 202 && res.accepted == 1,
            "legitimate burst notify {i}: {code} {res:?}"
        );
    }
}
