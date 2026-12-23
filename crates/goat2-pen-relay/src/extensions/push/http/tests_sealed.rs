//! Handler tests for sealed notifies (pen-push/3), as `push_sealed_test.go`.

use serde_json::{Value, json};

use crate::extensions::push::http::PushNotifyRequest;
use crate::extensions::push::provider::{PUSH_PLATFORM_ANDROID, PUSH_PLATFORM_IOS};
use crate::extensions::push::sealed::{SealedEnvelope, push_notify_message_v3};
use crate::extensions::push::service::PushConfig;
use crate::extensions::push::service::testutil::{ACCT, Env, IOS_TOKEN, ident, sign_notify};

fn envelope(device: &str, seq: i64, op: &str) -> SealedEnvelope {
    SealedEnvelope {
        device_id: device.into(),
        v: 1,
        kid: "AAECAwQFBgcICQoLDA0ODw".into(),
        ep: 1,
        seq,
        op: op.into(),
        collapse_token: "0123456789abcdef0123456789abcdef".into(),
        ct: "A".repeat(200),
    }
}

fn sealed(env: &Env, event: &str, envelopes: Vec<SealedEnvelope>) -> PushNotifyRequest {
    PushNotifyRequest {
        account_id: ACCT.into(),
        event_id: event.into(),
        ttl_sec: Some(3600),
        sealed_envelopes: Some(envelopes),
        ts_ms: env.now_ms(),
        ..PushNotifyRequest::default()
    }
}

#[test]
fn sealed_push_message_matches_the_shared_vector() {
    let f: Value = serde_json::from_str(include_str!(
        "../../../../../goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json"
    ))
    .unwrap();
    let n = &f["notify"];
    let raw = json!({"sealedEnvelopes": n["sealedEnvelopes"], "withheldDeviceIds": n["withheldDeviceIds"]});
    let q = PushNotifyRequest::from_json(raw.to_string().as_bytes()).unwrap();
    let envelopes = q.sealed_envelopes.unwrap();
    assert!(envelopes.iter().all(SealedEnvelope::is_valid));
    let sign = |badge, withheld: &[String], envelopes: &[SealedEnvelope]| {
        hex::encode(push_notify_message_v3(
            n["accountId"].as_str().unwrap(),
            n["eventId"].as_str().unwrap(),
            n["ttlSec"].as_i64().unwrap(),
            badge,
            n["tsMs"].as_i64().unwrap(),
            withheld,
            envelopes,
        ))
    };
    let withheld = q.withheld_device_ids.unwrap();
    assert_eq!(
        sign(n["badgeHint"].as_i64(), &withheld, &envelopes),
        n["messageHex"]
    );
    assert_eq!(sign(None, &[], &[]), n["emptyMessageHex"]);
}

#[tokio::test]
async fn sealed_push_goes_to_its_device_and_names_the_others() {
    let env = Env::new(PushConfig::default(), false);
    let (phone, two, old, host) = (ident(), ident(), ident(), ident());
    env.register_device(&phone, "ios-1", PUSH_PLATFORM_IOS, IOS_TOKEN)
        .await;
    // One Android phone registered under two ids, as it does for two computers.
    env.register_device(&two, "and-a", PUSH_PLATFORM_ANDROID, "fcm-1")
        .await;
    env.register_device(&two, "and-b", PUSH_PLATFORM_ANDROID, "fcm-1")
        .await;
    env.register_device(&old, "old", PUSH_PLATFORM_ANDROID, "fcm-2")
        .await;
    let ent = env.gate.ent(ACCT, &host.node_id(), &["push:notify"]);
    let mut q = sealed(
        &env,
        "ev-1",
        vec![
            envelope("ios-1", 1, "alert"),
            envelope("and-a", 9, "alert"),
            envelope("unknown", 1, "alert"),
        ],
    );
    let (code, body) = env
        .notify_raw(sign_notify(&host, q.clone()).to_json(), &ent)
        .await;
    assert_eq!(
        (code, body.trim_end()),
        (
            202,
            r#"{"accepted":2,"coalesced":0,"duplicate":0,"rateLimited":0,"unavailable":0,"unsealedDeviceIds":["old"],"goneDeviceIds":["unknown"]}"#
        )
    );
    let (ios, android) = (env.ios.next().await, env.android.next().await);
    assert_eq!(ios.msg.sealed.as_ref().unwrap().device_id, "ios-1");
    assert_eq!(android.msg.sealed.as_ref().unwrap().seq, 9);
    for m in [&ios.msg, &android.msg] {
        assert_eq!(
            (
                m.kind.as_str(),
                m.title.as_str(),
                m.thread_id.as_str(),
                m.badge
            ),
            ("", "", "", None)
        );
        assert_eq!(m.collapse_id, "0123456789abcdef0123456789abcdef");
    }
    env.android.none();
    // The same event again is a duplicate.
    let (_, body) = env
        .notify_raw(sign_notify(&host, q.clone()).to_json(), &ent)
        .await;
    assert!(
        body.contains(r#""accepted":0"#) && body.contains(r#""duplicate":2"#),
        "{body}"
    );
    // Without envelopes nothing is sent; a withheld id hides every registration with its token.
    q = sealed(&env, "ev-2", vec![]);
    q.withheld_device_ids = Some(vec!["and-b".into(), "never-seen".into()]);
    let (code, body) = env.notify_raw(sign_notify(&host, q).to_json(), &ent).await;
    assert_eq!(
        (code, body.trim_end()),
        (
            202,
            r#"{"accepted":0,"coalesced":0,"duplicate":0,"rateLimited":0,"unavailable":0,"unsealedDeviceIds":["ios-1","old"]}"#
        )
    );
    env.ios.none();
    env.android.none();
}

#[tokio::test]
async fn sealed_push_refuses_readable_fields_and_bad_envelopes() {
    let env = Env::new(PushConfig::default(), false);
    let (phone, host) = (ident(), ident());
    env.register_device(&phone, "ios-1", PUSH_PLATFORM_IOS, IOS_TOKEN)
        .await;
    let ent = env.gate.ent(ACCT, &host.node_id(), &["push:notify"]);
    let good = || sealed(&env, "ev-1", vec![envelope("ios-1", 1, "alert")]);
    type Change = fn(&mut PushNotifyRequest);
    fn first(q: &mut PushNotifyRequest) -> &mut SealedEnvelope {
        &mut q.sealed_envelopes.as_mut().unwrap()[0]
    }
    let cases: [(&str, Change); 24] = [
        ("kind", |q| q.kind = "needs_you".into()),
        ("thread", |q| q.thread_id = "thr_1".into()),
        ("bot", |q| q.bot_id = "main".into()),
        ("environment", |q| q.environment_id = "node".into()),
        ("targets", |q| {
            q.target_device_ids = Some(vec!["ios-1".into()])
        }),
        ("alert badge", |q| q.badge_hint = Some(1)),
        ("no ttl", |q| q.ttl_sec = None),
        ("ttl 0", |q| q.ttl_sec = Some(0)),
        ("ttl long", |q| q.ttl_sec = Some(3601)),
        ("no envelopes", |q| {
            q.sealed_envelopes = None;
            q.withheld_device_ids = Some(vec!["x".into()]);
        }),
        ("withheld id", |q| {
            q.withheld_device_ids = Some(vec!["a/b".into()])
        }),
        ("withheld count", |q| {
            q.withheld_device_ids = Some(vec!["a".into(); 65])
        }),
        ("twice", |q| {
            let e = envelope("ios-1", 2, "alert");
            q.sealed_envelopes.as_mut().unwrap().push(e);
        }),
        ("too many", |q| {
            q.sealed_envelopes = Some(
                (0..17)
                    .map(|i| envelope(&format!("d{i}"), 1, "alert"))
                    .collect(),
            );
        }),
        ("version", |q| first(q).v = 2),
        ("kid", |q| first(q).kid = "thread one".into()),
        ("epoch", |q| first(q).ep = 0),
        ("seq 0", |q| first(q).seq = 0),
        ("seq large", |q| first(q).seq = 1 << 53),
        ("op", |q| first(q).op = "needs_you".into()),
        ("collapse", |q| {
            first(q).collapse_token = "goat-turn:thr_1".into()
        }),
        ("ct text", |q| {
            first(q).ct = "Deploy build 42 to production?".into()
        }),
        ("ct long", |q| first(q).ct = "A".repeat(2753)),
        ("ct short", |q| first(q).ct = "A".repeat(22)),
    ];
    for (name, change) in cases {
        let mut q = good();
        change(&mut q);
        let (code, body) = env.notify_raw(sign_notify(&host, q).to_json(), &ent).await;
        assert_eq!(code, 400, "{name}: {body}");
    }
    // Members an envelope does not have, or lacks.
    let raw = String::from_utf8(sign_notify(&host, good()).to_json()).unwrap();
    for (from, to) in [
        (r#""v":1,"#, r#""v":1,"title":"x","#),
        (r#""v":1,"#, ""),
        (r#""seq":1"#, r#""seq":"1""#),
    ] {
        let (code, body) = env
            .notify_raw(raw.replacen(from, to, 1).into_bytes(), &ent)
            .await;
        assert_eq!((code, body.as_str()), (400, "malformed body\n"), "{to}");
    }
    // A changed envelope no longer matches the signature.
    let mut q = sign_notify(&host, good());
    first(&mut q).seq = 2;
    assert_eq!(
        env.notify_raw(q.to_json(), &ent).await,
        (401, "bad signature\n".into())
    );
    let other = ident();
    let (code, _) = env
        .notify_raw(sign_notify(&other, good()).to_json(), &ent)
        .await;
    assert_eq!(code, 403, "another host's key");
    env.ios.none();
    // A clear may carry the badge.
    let mut q = sealed(&env, "ev-c", vec![envelope("ios-1", 3, "clear")]);
    q.badge_hint = Some(2);
    let (code, body) = env.notify_raw(sign_notify(&host, q).to_json(), &ent).await;
    assert_eq!(code, 202, "{body}");
    assert_eq!(env.ios.next().await.msg.badge, Some(2));
}

#[tokio::test]
async fn sealed_push_sixteen_of_the_largest_fit_one_request() {
    let env = Env::new(PushConfig::default(), false);
    let host = ident();
    let ent = env.gate.ent(ACCT, &host.node_id(), &["push:notify"]);
    let all = (0..16)
        .map(|i| {
            let mut e = envelope(&format!("{i:0>128}"), (1 << 53) - 1, "alert");
            e.ct = "A".repeat(2752);
            e.ep = i64::from(u32::MAX);
            e
        })
        .collect();
    let mut q = sealed(&env, "ev-1", all);
    q.withheld_device_ids = Some((0..64).map(|i| format!("w{i:0>127}")).collect());
    let (code, body) = env.notify_raw(sign_notify(&host, q).to_json(), &ent).await;
    assert_eq!(code, 202, "{body}");
}
