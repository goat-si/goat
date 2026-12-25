//! The sealed route through the doorbell: what reaches the relay, and what the phone reads out of it.

use super::*;
use crate::push::seal_store::{SealPhone, SealRequest, SealStore};
use goat2_client_core::notifications::sealed_push::PushSealKey;
use goat2_contracts::sealed_push::{SealedPushEnvelope, SealedPushPayload, sealed_notify_message};
use goat2_host_mesh::phones::Phones;

const TITLE: &str = "Quarterly numbers";
const PREVIEW: &str = "Deploy build 42 to production?";

struct Titled;
impl OutputGate for Titled {
    fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
        Box::pin(async { true })
    }
    fn badge_hint(&self, _: PushKind) -> Option<u32> {
        Some(3)
    }
    fn alert_names(&self, _: &ThreadId) -> AlertNames {
        AlertNames {
            title: Some(TITLE.into()),
            subtitle: None,
        }
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    store: Arc<SealStore>,
    key: PushSealKey,
}

fn sealed_host() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test("phone", "noise");
    let store = Arc::new(SealStore::open(dir.path(), phones));
    let key = provision(&store);
    Fx {
        _dir: dir,
        store,
        key,
    }
}

fn provision(store: &SealStore) -> PushSealKey {
    let phone = SealPhone {
        id: "phone",
        noise_pub: "noise",
    };
    let ask = |known_kid| SealRequest {
        environment_id: "env_1",
        account_id: "account",
        device_id: "dev-1",
        known_kid,
        disable: false,
    };
    let given = store.provision(phone, ask(None)).unwrap();
    store.provision(phone, ask(Some(&given.kid))).unwrap();
    let root = given.push_seal_key.unwrap();
    PushSealKey::new("account", "dev-1", "env_1", given.key_epoch, root.expose()).unwrap()
}

fn doorbell(url: String, fx: &Fx, enabled: bool) -> Doorbell {
    let hub = PhoneAlertHub::with_seal_store(fx.store.clone());
    Doorbell::spawn_routes(
        Some(Relay {
            cfg: PushRelayConfig {
                base_url: url,
                account_override: None,
                suppress_window: Duration::from_secs(60),
                seal_v1_enabled: enabled,
            },
            creds: Arc::new(Credentials),
        }),
        Arc::new(Titled),
        Arc::new(FixedProbe(None)),
        Timeouts {
            connect: Duration::from_millis(500),
            total: Duration::from_secs(2),
            backoff_base: Duration::from_millis(1),
        },
        Some(hub),
    )
    .unwrap()
}

fn ask(request: &str) -> DoorbellEvent {
    let mut ev = event(PushKind::NeedsYou);
    ev.request_id = Some(request.into());
    ev.content.body = Some(PREVIEW.into());
    ev
}

fn roster(accepted: u32, unsealed: &str) -> String {
    super::accepted(&format!(
        r#"{{"accepted":{accepted},"coalesced":0,"duplicate":0,"rateLimited":0,"unavailable":0{unsealed}}}"#
    ))
}

/// The envelopes of a sealed request, after checking its signature and that nothing in it is readable.
fn check_sealed(body: &serde_json::Value) -> Vec<SealedPushEnvelope> {
    let raw = body.to_string();
    for secret in [
        "thr_opaque_1",
        "main",
        "env_1",
        "req-",
        "needs_you",
        "bot_reply",
        "dismiss",
        "Quarterly",
        "Deploy",
        "kind",
        "threadId",
        "botId",
        "environmentId",
        "requestId",
    ] {
        assert!(!raw.contains(secret), "{secret} in {raw}");
    }
    let envelopes: Vec<SealedPushEnvelope> =
        serde_json::from_value(body["sealedEnvelopes"].clone()).unwrap();
    let withheld: Vec<String> =
        serde_json::from_value(body.get("withheldDeviceIds").cloned().unwrap_or_default())
            .unwrap_or_default();
    let message = sealed_notify_message(
        body["accountId"].as_str().unwrap(),
        body["eventId"].as_str().unwrap(),
        body["ttlSec"].as_u64().unwrap() as u32,
        body["badgeHint"].as_u64().map(|n| n as u32),
        body["tsMs"].as_i64().unwrap(),
        &withheld,
        &envelopes,
    );
    let key = SeedSigner::new(&[7; 32]).public_key();
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(
            &message,
            &URL_SAFE_NO_PAD
                .decode(body["signature"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
    envelopes
}

fn open(fx: &Fx, body: &serde_json::Value) -> SealedPushPayload {
    let envelopes = check_sealed(body);
    assert_eq!(envelopes.len(), 1);
    fx.key.open(&envelopes[0]).unwrap()
}

#[tokio::test]
async fn sealed_push_relay_reads_nothing_and_the_phone_reads_all() {
    let fx = sealed_host();
    let (url, mut rx, task) = relay(vec![roster(1, "")]).await;
    let d = doorbell(url, &fx, true);
    d.ring(ask("req-1"));
    let (_, body) = receive(&mut rx).await;
    assert!(body.get("badgeHint").is_none());
    let alert = open(&fx, &body);
    assert_eq!(alert.kind, "needs_you");
    assert_eq!(alert.structural_key, "env:env_1/thr:thr_opaque_1/req:req-1");
    assert_eq!(alert.request_id.as_deref(), Some("req-1"));
    assert_eq!(alert.title.as_deref(), Some(TITLE));
    assert_eq!(alert.body.as_deref(), Some(PREVIEW));
    assert_eq!(alert.badge_count, Some(3));
    wait_for(&d, |s| s.sent == 1).await;
    d.dismiss(&tid(), 0);
    let (_, body) = receive(&mut rx).await;
    assert_eq!(body["badgeHint"], 3, "iOS sets a clear's badge itself");
    let clear = open(&fx, &body);
    assert_eq!(clear.op, goat2_contracts::sealed_push::SealedPushOp::Clear);
    assert_eq!(clear.structural_key, "env:env_1/thr:thr_opaque_1");
    assert_eq!((clear.title, clear.body), (None, None));
    wait_for(&d, |s| s.sent == 2).await;
    assert!(rx.try_recv().is_err(), "no second, readable push");
    task.abort();
}

#[tokio::test]
async fn sealed_push_other_devices_get_the_generic_push_by_name() {
    let fx = sealed_host();
    let list = r#","unsealedDeviceIds":["old-phone","dev-1","bad id"]"#;
    let (url, mut rx, task) = relay(vec![roster(1, list), accepted(ALL_ACCEPTED)]).await;
    // The relay lists the sealed device too: it is not rung with ids, whatever the answer says.
    let d = doorbell(url, &fx, true);
    d.ring(ask("req-1"));
    check_sealed(&receive(&mut rx).await.1);
    let (_, plain) = receive(&mut rx).await;
    assert_eq!(plain["targetDeviceIds"], serde_json::json!(["old-phone"]));
    assert_eq!(plain["threadId"], "thr_opaque_1");
    assert!(!plain.to_string().contains("Deploy"));
    wait_for(&d, |s| s.sent == 1).await;
    task.abort();
}

#[tokio::test]
async fn sealed_push_waiting_for_a_new_key_rings_without_ids() {
    let fx = sealed_host();
    let phone = SealPhone {
        id: "phone",
        noise_pub: "noise",
    };
    let lost = SealRequest {
        environment_id: "env_1",
        account_id: "account",
        device_id: "dev-1",
        known_kid: None,
        disable: false,
    };
    fx.store.provision(phone, lost).unwrap();
    let (url, mut rx, task) = relay(vec![roster(0, ""), accepted(ALL_ACCEPTED)]).await;
    let d = doorbell(url, &fx, true);
    d.ring(ask("req-1"));
    let (_, question) = receive(&mut rx).await;
    assert!(
        check_sealed(&question).is_empty(),
        "it only asks who has no key"
    );
    assert_eq!(question["withheldDeviceIds"], serde_json::json!(["dev-1"]));
    let (_, plain) = receive(&mut rx).await;
    assert_eq!(plain["targetDeviceIds"], serde_json::json!(["dev-1"]));
    assert_eq!(plain["kind"], "needs_you");
    for id in ["threadId", "botId", "environmentId", "badgeHint"] {
        assert!(plain.get(id).is_none(), "{id}");
    }
    task.abort();
}

#[tokio::test]
async fn sealed_push_retry_uses_a_new_sequence() {
    let fx = sealed_host();
    let (url, mut rx, task) = relay(vec![response("500 Error", ""), roster(1, "")]).await;
    let d = doorbell(url, &fx, true);
    d.ring(ask("req-1"));
    let first = check_sealed(&receive(&mut rx).await.1);
    let (_, body) = receive(&mut rx).await;
    let second = check_sealed(&body);
    assert!(second[0].seq > first[0].seq);
    assert_ne!(second[0].ct, first[0].ct);
    fx.key.open(&second[0]).unwrap();
    task.abort();
}

#[tokio::test]
async fn sealed_push_older_relay_gets_the_generic_push_and_is_not_asked_again() {
    let fx = sealed_host();
    let (url, mut rx, task) = relay(vec![
        response("400 Bad Request", ""),
        accepted(ALL_ACCEPTED),
    ])
    .await;
    let d = doorbell(url, &fx, true);
    d.ring(ask("req-1"));
    check_sealed(&receive(&mut rx).await.1);
    let (_, plain) = receive(&mut rx).await;
    assert_eq!(plain["threadId"], "thr_opaque_1");
    assert!(plain.get("targetDeviceIds").is_none());
    wait_for(&d, |s| s.sent == 1).await;
    d.ring(ask("req-2"));
    let (_, next) = receive(&mut rx).await;
    assert_eq!(next["kind"], "needs_you", "no sealed try in between");
    task.abort();
}

#[tokio::test]
async fn sealed_push_relay_that_took_one_gets_no_ids_when_it_refuses() {
    let fx = sealed_host();
    let (url, mut rx, task) = relay(vec![
        roster(1, ""),
        response("400 Bad Request", ""),
        accepted(ALL_ACCEPTED),
        response("400 Bad Request", ""),
    ])
    .await;
    let d = doorbell(url, &fx, true);
    d.ring(ask("req-1"));
    check_sealed(&receive(&mut rx).await.1);
    wait_for(&d, |s| s.sent == 1).await;
    d.ring(ask("req-2"));
    check_sealed(&receive(&mut rx).await.1);
    let (_, plain) = receive(&mut rx).await;
    assert_eq!(plain["kind"], "needs_you");
    assert!(plain.get("threadId").is_none() && plain.get("environmentId").is_none());
    wait_for(&d, |s| s.sent == 2).await;
    // A dismiss without its thread says nothing, so none goes out.
    d.dismiss(&tid(), 0);
    check_sealed(&receive(&mut rx).await.1);
    wait_for(&d, |s| s.failed == 1).await;
    assert!(rx.try_recv().is_err());
    task.abort();
}

#[tokio::test]
async fn sealed_push_switched_off_is_the_old_push() {
    let fx = sealed_host();
    let (url, mut rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let d = doorbell(url, &fx, false);
    d.ring(ask("req-1"));
    let (_, plain) = receive(&mut rx).await;
    assert_eq!(plain["threadId"], "thr_opaque_1");
    assert!(plain.get("sealedEnvelopes").is_none());
    task.abort();
}

#[tokio::test]
async fn sealed_push_one_answered_ask_of_two_is_cleared_alone() {
    let fx = sealed_host();
    let (url, mut rx, task) = relay(vec![roster(1, r#","unsealedDeviceIds":["old-phone"]"#)]).await;
    let d = doorbell(url, &fx, true);
    for request in ["req-1", "req-2"] {
        d.ring(ask(request));
        check_sealed(&receive(&mut rx).await.1);
        assert_eq!(receive(&mut rx).await.1["kind"], "needs_you");
    }
    wait_for(&d, |s| s.sent == 2).await;
    // Never alerted: nothing to clear.
    d.clear_request(&tid(), "req-9");
    // As Settle::resolved does with one ask left.
    d.cancel_request(&tid(), "req-1");
    d.clear_request(&tid(), "req-1");
    d.cancel_request(&tid(), "req-1");
    let clear = open(&fx, &receive(&mut rx).await.1);
    assert_eq!(clear.structural_key, "env:env_1/thr:thr_opaque_1/req:req-1");
    // The old phone gets no thread-wide dismiss for it, and the last answer still clears the thread everywhere.
    d.dismiss(&tid(), 0);
    let clear = open(&fx, &receive(&mut rx).await.1);
    assert_eq!(clear.structural_key, "env:env_1/thr:thr_opaque_1");
    assert_eq!(receive(&mut rx).await.1["kind"], "dismiss");
    task.abort();
}

#[tokio::test]
async fn sealed_push_bot_replies_merge_before_they_are_sealed() {
    let fx = sealed_host();
    let (url, mut rx, task) = relay(vec![roster(1, "")]).await;
    let d = doorbell(url, &fx, true);
    let reply = |thread: &str, text: &str| {
        let mut ev = DoorbellEvent::new(
            PushKind::BotReply,
            ThreadId::new(thread),
            Some("main".into()),
        );
        ev.content.body = Some(text.into());
        ev
    };
    d.ring(reply("thr_a", "one"));
    assert_eq!(
        open(&fx, &receive(&mut rx).await.1).body.as_deref(),
        Some("one")
    );
    wait_for(&d, |s| s.sent == 1).await;
    d.ring(reply("thr_a", "two"));
    d.ring(reply("thr_a", "three"));
    d.ring(reply("thr_b", "another bot"));
    d.ring(ask("req-1"));
    // An ask never waits for the window, and one conversation never takes another's place.
    let mut now = vec![
        open(&fx, &receive(&mut rx).await.1).body.unwrap(),
        open(&fx, &receive(&mut rx).await.1).body.unwrap(),
    ];
    now.sort();
    assert_eq!(now, [PREVIEW, "another bot"]);
    let last = open(&fx, &receive(&mut rx).await.1);
    assert_eq!(last.body.as_deref(), Some("three"));
    assert_eq!(last.structural_key, "env:env_1/bot:main/thr:thr_a");
    task.abort();
}

#[tokio::test]
async fn sealed_push_waiting_reply_is_dropped_when_its_thread_is_read() {
    let fx = sealed_host();
    let (url, mut rx, task) = relay(vec![roster(1, "")]).await;
    let d = doorbell(url, &fx, true);
    let two = ThreadId::new("thr_two");
    let reply = || DoorbellEvent::new(PushKind::BotReply, two.clone(), None);
    d.ring(reply());
    check_sealed(&receive(&mut rx).await.1);
    wait_for(&d, |s| s.sent == 1).await;
    d.ring(reply());
    // The worker takes events in order: once the ask is out, the reply before it waits for its window.
    d.ring(ask("req-1"));
    assert_eq!(open(&fx, &receive(&mut rx).await.1).kind, "needs_you");
    d.cancel_thread_read(&two, 0);
    wait_for(&d, |s| s.held_cancelled == 1).await;
    assert!(rx.try_recv().is_err());
    task.abort();
}

#[tokio::test]
async fn sealed_push_without_a_working_store_sends_the_kind_alone() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("push-seal.json")).unwrap();
    let store = Arc::new(SealStore::open(dir.path(), Arc::new(Phones::in_memory())));
    let other = sealed_host();
    let fx = Fx {
        _dir: dir,
        store,
        key: other.key,
    };
    let (url, mut rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let d = doorbell(url, &fx, true);
    d.ring(ask("req-1"));
    let (_, plain) = receive(&mut rx).await;
    assert_eq!(plain["kind"], "needs_you");
    assert!(plain.get("threadId").is_none() && plain.get("sealedEnvelopes").is_none());
    task.abort();
}

#[tokio::test]
async fn sealed_push_lost_key_file_never_rings_anyone_with_ids() {
    let fx = sealed_host();
    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test("phone", "noise");
    for damage in [true, false] {
        let file = fx._dir.path().join("push-seal.json");
        if damage {
            std::fs::write(&file, b"{").unwrap();
        } else {
            std::fs::remove_file(&file).unwrap();
        }
        let lost = Fx {
            _dir: tempfile::tempdir().unwrap(),
            store: Arc::new(SealStore::open(fx._dir.path(), phones.clone())),
            key: provision(&sealed_host().store),
        };
        // The relay names the phone that held the key; then a relay that takes no sealed notify at all.
        for answers in [
            vec![
                roster(0, r#","unsealedDeviceIds":["dev-1"]"#),
                roster(1, ""),
            ],
            vec![response("400 Bad Request", ""), roster(1, "")],
        ] {
            let (url, mut rx, task) = relay(answers).await;
            let bell = doorbell(url, &lost, true);
            bell.ring(ask("req-1"));
            check_sealed(&receive(&mut rx).await.1);
            let (_, plain) = receive(&mut rx).await;
            assert_eq!(plain["kind"], "needs_you");
            for id in ["threadId", "botId", "environmentId", "badgeHint"] {
                assert!(plain.get(id).is_none(), "{id} in {plain}");
            }
            wait_for(&bell, |s| s.sent == 1).await;
            task.abort();
        }
    }
}
