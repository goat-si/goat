use super::*;
use crate::push::dismiss::ThreadRead;
use crate::push::phone_alerts::{PhoneAlert, PhoneAlertHub};
use crate::push::send::retry_after;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_host_kit::presence::FixedProbe;
use goat2_host_kit::push::sign::{
    NotifyOptions, NotifyRouting, PushSigner, SeedSigner, node_id, notify_message,
    notify_message_v2,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};
#[test]
fn retry_after_is_capped_at_five_seconds() {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::RETRY_AFTER, "30".parse().unwrap());
    assert_eq!(retry_after(&headers), Duration::from_secs(5));
    headers.insert(reqwest::header::RETRY_AFTER, "2".parse().unwrap());
    assert_eq!(retry_after(&headers), Duration::from_secs(2));
}
struct Credentials;

#[test]
fn owned_lineage_rejects_archived_foreign_missing_and_channel_ancestors() {
    use goat2_contracts::{BotProfile, BotTrustOrigin, ThreadCard, ThreadKind};
    let mut root: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let mut bot: BotProfile = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/bot_profile/example.json"
    ))
    .unwrap();
    let id = ThreadId::new("root");
    root.id = id.clone();
    root.kind = ThreadKind::Bot;
    root.bot_id = Some(bot.bot_id.clone());
    root.parent = None;
    root.launched_by = None;
    root.forked_from = None;
    root.side_chat_of = None;
    bot.trust_origin = BotTrustOrigin::LocalOwner;
    bot.archived_at = None;
    let mut child = root.clone();
    child.id = ThreadId::new("child");
    child.kind = ThreadKind::Worker;
    child.bot_id = None;
    child.forked_from = Some(
        serde_json::from_value(serde_json::json!({"threadId": "root", "seq": 1, "runId": null}))
            .unwrap(),
    );
    let check_child = |bot: BotProfile| {
        owned_lineage(
            &child.id,
            |id| {
                if id == &child.id {
                    Some(child.clone())
                } else if id == &root.id {
                    Some(root.clone())
                } else {
                    None
                }
            },
            |card| (card.id == root.id).then(|| bot.clone()),
        )
    };
    assert!(check_child(bot.clone()));
    let mut archived = bot.clone();
    archived.archived_at = Some("2026-01-01T00:00:00Z".into());
    assert!(!check_child(archived));
    let check = |id: &ThreadId, bot: Option<BotProfile>| {
        owned_lineage(
            id,
            |x| (x == &root.id).then(|| root.clone()),
            |_| bot.clone(),
        )
    };
    assert!(check(&id, Some(bot.clone())));
    assert!(!check(&id, None));
    bot.archived_at = Some("2026-01-01T00:00:00Z".into());
    assert!(!check(&id, Some(bot.clone())));
    bot.archived_at = None;
    bot.trust_origin = BotTrustOrigin::Organization;
    assert!(!check(&id, Some(bot)));
    assert!(!check(&ThreadId::new("missing"), None));
    assert!(!check(&ThreadId::new("thr_slack_example"), None));
}
impl CredentialSource for Credentials {
    fn load(&self) -> Result<PushCredentials, CredError> {
        Ok(PushCredentials {
            signer: SeedSigner::new(&[7; 32]),
            token: "fake-token".into(),
            account_id: "account".into(),
        })
    }
}
struct Gate {
    allowed: bool,
    badge: Option<u32>,
}
impl Gate {
    fn allow(allowed: bool) -> Self {
        Self {
            allowed,
            badge: None,
        }
    }
    fn with_badge(badge: u32) -> Self {
        Self {
            allowed: true,
            badge: Some(badge),
        }
    }
}
impl OutputGate for Gate {
    fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
        Box::pin(async move { self.allowed })
    }
    fn badge_hint(&self, _: PushKind) -> Option<u32> {
        self.badge
    }
}
struct BlockingGate {
    entered: Arc<Notify>,
    release: Arc<Notify>,
    first: std::sync::atomic::AtomicBool,
}
impl OutputGate for BlockingGate {
    fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            if self.first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                self.entered.notify_one();
                self.release.notified().await;
            }
            true
        })
    }
}
fn event(kind: PushKind) -> DoorbellEvent {
    DoorbellEvent::new(kind, ThreadId::new("thr_opaque_1"), Some("main".into()))
}
fn setup(url: String, gate: Arc<dyn OutputGate>, idle: Option<Duration>) -> Doorbell {
    Doorbell::spawn_with(
        PushRelayConfig {
            base_url: url,
            account_override: None,
            suppress_window: Duration::from_secs(60),
            seal_v1_enabled: true,
        },
        Arc::new(Credentials),
        gate,
        Arc::new(FixedProbe(idle)),
        Timeouts {
            connect: Duration::from_millis(200),
            total: Duration::from_millis(200),
            backoff_base: Duration::from_millis(1),
        },
    )
    .expect("push HTTP client")
}
async fn relay(
    responses: Vec<String>,
) -> (
    String,
    mpsc::UnboundedReceiver<(String, serde_json::Value)>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let mut n = 0;
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end;
            loop {
                let Ok(count) = stream.read(&mut tmp).await else {
                    return;
                };
                if count == 0 {
                    return;
                }
                buf.extend_from_slice(&tmp[..count]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
            }
            let headers = String::from_utf8(buf[..header_end].to_vec()).unwrap();
            let len: usize = headers
                .lines()
                .find_map(|l| {
                    l.split_once(':')
                        .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .map(|(_, v)| v.trim().parse().unwrap())
                })
                .unwrap();
            while buf.len() < header_end + len {
                let count = stream.read(&mut tmp).await.unwrap();
                if count == 0 {
                    return;
                }
                buf.extend_from_slice(&tmp[..count]);
            }
            let body = serde_json::from_slice(&buf[header_end..header_end + len]).unwrap();
            let _ = tx.send((headers, body));
            let response = responses.get(n).or_else(|| responses.last()).unwrap();
            n += 1;
            // "wait:<response>" holds the answer until the test calls RELAY_RELEASE.notify_one().
            let response = match response.strip_prefix("wait:") {
                Some(rest) => {
                    RELAY_RELEASE.notified().await;
                    rest
                }
                None => response.as_str(),
            };
            if response == "hang" {
                tokio::spawn(async move {
                    let mut b = [0; 1];
                    let _ = stream.read(&mut b).await;
                });
                continue;
            }
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    (url, rx, task)
}
static RELAY_RELEASE: Notify = Notify::const_new();
fn response(code: &str, extra: &str) -> String {
    format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n{extra}\r\n")
}
fn accepted(body: &str) -> String {
    format!(
        "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
const ALL_ACCEPTED: &str =
    r#"{"accepted":1,"coalesced":0,"duplicate":0,"rateLimited":0,"unavailable":0}"#;
const RATE_LIMITED: &str =
    r#"{"accepted":0,"coalesced":0,"duplicate":0,"rateLimited":1,"unavailable":0}"#;
async fn receive(
    rx: &mut mpsc::UnboundedReceiver<(String, serde_json::Value)>,
) -> (String, serde_json::Value) {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn wait_for(d: &Doorbell, f: impl Fn(DoorbellStats) -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !f(d.stats()) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
fn verify(body: &serde_json::Value) {
    let s = |key: &str| body[key].as_str().unwrap();
    let opt = |key: &str| body.get(key).and_then(|v| v.as_str());
    let badge = body
        .get("badgeHint")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok());
    let key = URL_SAFE_NO_PAD.decode(s("pubKey")).unwrap();
    let sig = URL_SAFE_NO_PAD.decode(s("signature")).unwrap();
    let thread_id = opt("threadId");
    let bot_id = opt("botId");
    let environment_id = opt("environmentId");
    let msg = if thread_id.is_some() || bot_id.is_some() || environment_id.is_some() {
        notify_message_v2(
            s("accountId"),
            s("eventId"),
            s("kind"),
            &[],
            NotifyOptions {
                ttl_sec: None,
                badge_hint: badge,
                ts_ms: body["tsMs"].as_i64().unwrap(),
            },
            &NotifyRouting {
                thread_id: thread_id.map(str::to_owned),
                bot_id: bot_id.map(str::to_owned),
                environment_id: environment_id.map(str::to_owned),
            },
        )
    } else {
        notify_message(
            s("accountId"),
            s("eventId"),
            s("kind"),
            &[],
            None,
            badge,
            body["tsMs"].as_i64().unwrap(),
        )
    };
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&msg, &sig)
        .unwrap();
}
#[tokio::test]
async fn zero_knowledge_body_with_opaque_routing_and_badge() {
    let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
    let d = setup(url, Arc::new(Gate::with_badge(4)), None);
    d.ring(DoorbellEvent::new(
        PushKind::BotReply,
        ThreadId::new("thr_opaque_1"),
        Some("main".into()),
    ));
    let (headers, body) = receive(&mut rx).await;
    assert!(headers.starts_with("POST /v1/push/notify HTTP/1.1\r\n"));
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("authorization: bearer fake-token")
    );
    let mut keys: Vec<_> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "accountId",
            "badgeHint",
            "botId",
            "environmentId",
            "eventId",
            "kind",
            "pubKey",
            "signature",
            "threadId",
            "tsMs"
        ]
    );
    let expected_env = node_id(&SeedSigner::new(&[7; 32]).public_key());
    assert_eq!(body["threadId"], "thr_opaque_1");
    assert_eq!(body["botId"], "main");
    assert_eq!(body["environmentId"], expected_env);
    assert_eq!(body["badgeHint"], 4);
    verify(&body);

    // Non-opaque values (e.g. text containing spaces) are dropped fail-closed.
    d.ring(DoorbellEvent::new(
        PushKind::NeedsYou,
        ThreadId::new("SECRET CHAT TEXT"),
        Some("Bot Display Name".into()),
    ));
    let (_, sanitized) = receive(&mut rx).await;
    assert!(!sanitized.to_string().contains("SECRET CHAT TEXT"));
    assert!(!sanitized.to_string().contains("Bot Display Name"));
    assert!(sanitized.get("threadId").is_none());
    assert!(sanitized.get("botId").is_none());
    assert_eq!(sanitized["environmentId"], expected_env);
    verify(&sanitized);
    task.abort();
}
/// The person asked for alerts only while away from this computer.
struct WhenAway {
    desktop: bool,
    hold_asks_secs: u32,
}
impl OutputGate for WhenAway {
    fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
        Box::pin(async { true })
    }
    fn notification_settings(&self) -> HostNotificationSettings {
        HostNotificationSettings {
            phone_delivery: Some(PhoneDelivery::WhenAway),
            phone_only_when_away: Some(true),
            held_escalation_secs: self.hold_asks_secs,
            ..HostNotificationSettings::default()
        }
    }
    fn has_active_desktop(&self) -> bool {
        self.desktop
    }
}
async fn wait_held(d: &Doorbell, n: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            {
                let state = lock(&d.shared.as_ref().unwrap().state);
                if state.queue.is_empty() && state.held.len() == n {
                    break;
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn alerts_reach_the_phone_while_the_computer_is_in_use() {
    struct Busy;
    impl OutputGate for Busy {
        fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
            Box::pin(async { true })
        }
        fn has_active_desktop(&self) -> bool {
            true
        }
    }
    let (url, mut rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let d = setup(url, Arc::new(Busy), Some(Duration::ZERO));
    for kind in [
        PushKind::BotReply,
        PushKind::TurnCompleted,
        PushKind::TurnFailed,
        PushKind::NeedsYou,
    ] {
        d.ring(event(kind));
        assert_eq!(receive(&mut rx).await.1["kind"], kind.as_str());
    }
    assert!(lock(&d.shared.as_ref().unwrap().state).held.is_empty());
    task.abort();
}
#[tokio::test]
async fn when_away_an_alert_waits_until_the_person_leaves_and_is_never_dropped() {
    let (url, mut rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let gate = || {
        Arc::new(WhenAway {
            desktop: false,
            hold_asks_secs: 0,
        })
    };
    let d = setup(url.clone(), gate(), Some(Duration::from_secs(10)));
    let on = |thread: &str| DoorbellEvent::new(PushKind::BotReply, ThreadId::new(thread), None);
    d.ring(on("thr_read"));
    d.ring(on("thr_open"));
    wait_held(&d, 2).await;
    assert!(rx.try_recv().is_err());
    // One is read at the computer; the other goes out when the person leaves.
    d.cancel_thread_read(&ThreadId::new("thr_read"), 0);
    d.flush_held_on_away();
    assert_eq!(receive(&mut rx).await.1["threadId"], "thr_open");
    // Away already, and an ask that is not held: at once.
    let d = setup(url.clone(), gate(), Some(Duration::from_secs(120)));
    d.ring(on("thr_away"));
    assert_eq!(receive(&mut rx).await.1["threadId"], "thr_away");
    let d = setup(url, gate(), Some(Duration::ZERO));
    d.ring(event(PushKind::NeedsYou));
    assert_eq!(receive(&mut rx).await.1["kind"], "needs_you");
    assert!(rx.try_recv().is_err());
    task.abort();
}
#[tokio::test]
async fn when_away_a_reply_is_checked_again_when_the_away_time_is_over() {
    struct Leaving(std::sync::atomic::AtomicUsize);
    impl PresenceProbe for Leaving {
        fn idle_for(&self) -> Option<Duration> {
            // At the computer twice, then gone.
            let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(Duration::from_secs(if n < 2 { 59 } else { 61 }))
        }
    }
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let probe = Arc::new(Leaving(std::sync::atomic::AtomicUsize::new(0)));
    let d = Doorbell::spawn_routes(
        None,
        Arc::new(WhenAway {
            desktop: false,
            hold_asks_secs: 0,
        }),
        probe.clone(),
        Timeouts::default(),
        Some(hub.clone()),
    )
    .unwrap();
    d.ring(event(PushKind::BotReply));
    next_alert(&mut rx).await;
    assert_eq!(probe.0.load(std::sync::atomic::Ordering::SeqCst), 3);
}
#[tokio::test]
async fn a_read_clears_only_what_it_covers() {
    let (url, mut rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let d = setup(url, Arc::new(Gate::allow(true)), None);
    let mut reply = event(PushKind::BotReply);
    reply.seq = 7;
    d.ring(reply);
    receive(&mut rx).await;
    wait_for(&d, |s| s.sent == 1).await;
    let hub = goat2_host_kit::notification_dismiss::DismissHub::default();
    let mut dismissed = hub.subscribe();
    let (gate, thread) = (Gate::allow(true), tid());
    let settle = crate::push::dismiss::Settle {
        hub: &hub,
        doorbell: Some(&d),
        gate: &gate,
        thread: &thread,
        open_asks: 0,
    };
    // An open window marks it read by itself; a read from before the reply; both leave the phone alone.
    settle.read(&ThreadRead::new(7, false, true), &mut None);
    settle.read(&ThreadRead::new(6, true, true), &mut None);
    assert!(dismissed.try_recv().is_err());
    // The person touches the conversation: the mark does not move any more, and the phone is cleared.
    settle.read(&ThreadRead::new(7, true, false), &mut None);
    assert!(dismissed.try_recv().is_ok());
    assert_eq!(receive(&mut rx).await.1["kind"], "dismiss");
    settle.read(&ThreadRead::new(7, true, false), &mut None);
    assert!(dismissed.try_recv().is_err(), "once");
    task.abort();
}
#[tokio::test]
async fn an_answered_ask_leaves_an_unread_reply_on_the_phone() {
    let (url, mut rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let d = setup(url, Arc::new(Gate::allow(true)), None);
    let mut ask = event(PushKind::NeedsYou);
    ask.request_id = Some("example".into());
    d.ring(ask);
    receive(&mut rx).await;
    d.ring(event(PushKind::BotReply));
    receive(&mut rx).await;
    wait_for(&d, |s| s.sent == 2).await;
    let hub = goat2_host_kit::notification_dismiss::DismissHub::default();
    let (gate, thread) = (Gate::allow(true), tid());
    let settle = crate::push::dismiss::Settle {
        hub: &hub,
        doorbell: Some(&d),
        gate: &gate,
        thread: &thread,
        open_asks: 0,
    };
    settle.resolved(&[serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/log_line/request_resolved_saved.json"
    ))
    .unwrap()]);
    // This phone has no key and knows only whole threads, so nothing goes out until the reply is read.
    d.ring(DoorbellEvent::new(
        PushKind::TurnFailed,
        ThreadId::new("thr_next"),
        None,
    ));
    assert_eq!(receive(&mut rx).await.1["threadId"], "thr_next");
    settle.read(&ThreadRead::new(0, true, true), &mut None);
    assert_eq!(receive(&mut rx).await.1["kind"], "dismiss");
    task.abort();
}
#[tokio::test]
async fn gate_fenced() {
    let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
    let d = setup(url, Arc::new(Gate::allow(false)), None);
    d.ring(event(PushKind::NeedsYou));
    wait_for(&d, |s| s.skipped_gate == 1).await;
    assert!(rx.try_recv().is_err());
    task.abort();
}
#[tokio::test]
async fn redirect_not_followed() {
    let (second, mut rx2, task2) = relay(vec![response("202 Accepted", "")]).await;
    let (url, mut rx, task) = relay(vec![response(
        "302 Found",
        &format!("Location: {second}/steal\r\n"),
    )])
    .await;
    let d = setup(url, Arc::new(Gate::allow(true)), None);
    d.ring(event(PushKind::NeedsYou));
    receive(&mut rx).await;
    wait_for(&d, |s| s.failed == 1).await;
    assert!(rx2.try_recv().is_err());
    task.abort();
    task2.abort();
}
#[tokio::test]
async fn slow_relay_never_blocks_ring() {
    let (url, mut rx, task) = relay(vec!["hang".into()]).await;
    let d = setup(url, Arc::new(Gate::allow(true)), None);
    let start = std::time::Instant::now();
    for _ in 0..300 {
        d.ring(event(PushKind::BotReply));
    }
    assert!(start.elapsed() < Duration::from_millis(250));
    receive(&mut rx).await;
    wait_for(&d, |s| s.failed >= 1).await;
    task.abort();
}
#[tokio::test]
async fn overflow_keeps_needs_you() {
    let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let d = setup(
        url,
        Arc::new(BlockingGate {
            entered: entered.clone(),
            release: release.clone(),
            first: std::sync::atomic::AtomicBool::new(true),
        }),
        None,
    );
    d.ring(event(PushKind::BotReply));
    entered.notified().await;
    for _ in 0..256 {
        d.ring(event(PushKind::BotReply));
    }
    for i in 0..3 {
        let mut ask = event(PushKind::NeedsYou);
        ask.request_id = Some(format!("req_{i}"));
        d.ring(ask);
    }
    assert_eq!(d.stats().dropped_overflow, 3);
    release.notify_one();
    let mut needs = 0;
    while needs < 3 {
        if receive(&mut rx).await.1["kind"] == "needs_you" {
            needs += 1;
        }
    }
    task.abort();
}
#[tokio::test]
async fn needs_you_precedes_queued_bot_replies() {
    let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
    let d = setup(url, Arc::new(Gate::allow(true)), None);
    for _ in 0..5 {
        d.ring(event(PushKind::BotReply));
    }
    d.ring(event(PushKind::NeedsYou));
    let (_, body) = receive(&mut rx).await;
    assert_eq!(body["kind"], "needs_you");
    task.abort();
}
#[tokio::test]
async fn retry_429_reuses_event_id() {
    let (url, mut rx, task) = relay(vec![
        response("429 Too Many Requests", "Retry-After: 0\r\n"),
        response("202 Accepted", ""),
    ])
    .await;
    let d = setup(url, Arc::new(Gate::allow(true)), None);
    d.ring(event(PushKind::NeedsYou));
    let (_, a) = receive(&mut rx).await;
    let (_, b) = receive(&mut rx).await;
    assert_eq!(a["eventId"], b["eventId"]);
    verify(&a);
    verify(&b);
    wait_for(&d, |s| s.sent == 1).await;
    task.abort();
}
#[tokio::test]
async fn disabled() {
    let d = Doorbell::disabled();
    d.ring(event(PushKind::NeedsYou));
    assert_eq!(d.stats().sent, 0);
}
#[tokio::test]
async fn n1_hold_cancel_lock_override_and_turn_complete() {
    use goat2_contracts::{HostNotificationSettings, TurnCompleteNotificationMode};
    struct PolicyGate(HostNotificationSettings, bool);
    impl OutputGate for PolicyGate {
        fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
            Box::pin(async { true })
        }
        fn notification_settings(&self) -> HostNotificationSettings {
            self.0.clone()
        }
        fn has_active_desktop(&self) -> bool {
            self.1
        }
    }
    let policy = HostNotificationSettings {
        phone_delivery: Some(PhoneDelivery::WhenAway),
        phone_only_when_away: Some(true),
        held_escalation_secs: 1,
        turn_complete_mode: TurnCompleteNotificationMode::LongOnly,
        ..HostNotificationSettings::default()
    };
    let gate = Arc::new(PolicyGate(policy, true));
    let (url, mut rx, task) = relay(vec![response("202 Accepted", "")]).await;
    let tid = ThreadId::new("thr_opaque_1");
    // Same-batch cancel drops req_1 even before worker drains; uncancelled req_live flushes after 1s hold.
    let d = setup(url.clone(), gate.clone(), Some(Duration::ZERO));
    let mut held_ny = event(PushKind::NeedsYou);
    held_ny.request_id = Some("req_1".into());
    d.ring(held_ny);
    d.cancel_request(&tid, "req_1");
    let mut live_ny = event(PushKind::NeedsYou);
    live_ny.request_id = Some("req_live".into());
    d.ring(live_ny);
    let (_, flushed) = receive(&mut rx).await;
    assert_eq!(flushed["kind"], "needs_you");
    wait_for(&d, |s| s.sent == 1).await;
    assert!(d.stats().held_cancelled >= 1);
    assert_eq!(d.stats().sent, 1);
    // Short TurnCompleted suppressed under LongOnly; 90s TurnCompleted sends when OS locked/away.
    let d_away = setup(url, gate, None);
    let mut short_tc = event(PushKind::TurnCompleted);
    short_tc.turn_duration_ms = Some(30_000);
    let mut long_tc = event(PushKind::TurnCompleted);
    long_tc.turn_duration_ms = Some(90_000);
    d_away.ring(short_tc);
    d_away.ring(long_tc);
    let (_, body) = receive(&mut rx).await;
    assert_eq!(body["kind"], "turn_completed");
    // OS locked (idle=None) overrides focused desktop and delivers NeedsYou immediately.
    let mut locked_ny = event(PushKind::NeedsYou);
    locked_ny.request_id = Some("req_2".into());
    d_away.ring(locked_ny);
    let (_, ny) = receive(&mut rx).await;
    assert_eq!(ny["kind"], "needs_you");
    task.abort();
}

// N-2: silent dismiss after a phone alert went stale.
fn tid() -> ThreadId {
    ThreadId::new("thr_opaque_1")
}
#[tokio::test]
async fn dismiss_follows_only_a_delivered_phone_alert_once() {
    let (url, mut rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let d = setup(url, Arc::new(Gate::with_badge(0)), None);
    // No phone alert yet: a settle sends nothing (the next request the relay sees is the alert).
    d.dismiss(&tid(), 0);
    d.ring(event(PushKind::BotReply));
    let (_, alert) = receive(&mut rx).await;
    assert_eq!(alert["kind"], "bot_reply");
    wait_for(&d, |s| s.sent == 1).await;
    // Open asks remain: still nothing.
    d.dismiss(&tid(), 1);
    d.dismiss(&tid(), 0);
    let (_, dismiss) = receive(&mut rx).await;
    assert_eq!(dismiss["kind"], "dismiss");
    assert_eq!(dismiss["threadId"], "thr_opaque_1");
    assert_eq!(dismiss["badgeHint"], 0);
    assert!(dismiss.get("botId").is_none());
    verify(&dismiss);
    wait_for(&d, |s| s.sent == 2).await;
    // One dismiss per delivered alert: a later settle sends nothing before the next alert.
    d.dismiss(&tid(), 0);
    d.ring(event(PushKind::TurnFailed));
    let (_, next) = receive(&mut rx).await;
    assert_eq!(next["kind"], "turn_failed");
    task.abort();
}
#[tokio::test]
async fn settle_during_the_in_flight_alert_dismisses_after_delivery() {
    let (url, mut rx, task) = relay(vec![
        format!("wait:{}", accepted(ALL_ACCEPTED)),
        accepted(ALL_ACCEPTED),
    ])
    .await;
    let d = setup(url, Arc::new(Gate::with_badge(2)), None);
    d.ring(event(PushKind::BotReply));
    let (_, alert) = receive(&mut rx).await;
    assert_eq!(alert["kind"], "bot_reply");
    // The relay holds its answer until released: the alert is in flight while the thread settles.
    d.dismiss(&tid(), 0);
    assert_eq!(d.stats().sent, 0);
    RELAY_RELEASE.notify_one();
    let (_, dismiss) = receive(&mut rx).await;
    assert_eq!(dismiss["kind"], "dismiss");
    assert_eq!(dismiss["badgeHint"], 2);
    task.abort();
}
#[tokio::test]
async fn dismiss_partial_acceptance_retries_with_a_new_event_id() {
    let (url, mut rx, task) = relay(vec![
        accepted(ALL_ACCEPTED),
        accepted(RATE_LIMITED),
        accepted(ALL_ACCEPTED),
    ])
    .await;
    let d = setup(url, Arc::new(Gate::with_badge(1)), None);
    d.ring(event(PushKind::NeedsYou));
    let (_, alert) = receive(&mut rx).await;
    assert_eq!(alert["kind"], "needs_you");
    wait_for(&d, |s| s.sent == 1).await;
    d.dismiss(&tid(), 0);
    let (_, first) = receive(&mut rx).await;
    assert_eq!(first["kind"], "dismiss");
    let (_, retry) = receive(&mut rx).await;
    assert_eq!(retry["kind"], "dismiss");
    assert_ne!(
        retry["eventId"], first["eventId"],
        "a retry gets a new event id"
    );
    wait_for(&d, |s| s.sent == 2).await;
    task.abort();
}
#[tokio::test]
async fn dismiss_without_a_whole_relay_result_stays_pending() {
    let partial = r#"{"accepted":1}"#;
    let (url, mut rx, task) = relay(vec![
        accepted(ALL_ACCEPTED),
        response("202 Accepted", ""),
        accepted(partial),
        accepted(partial),
        accepted(ALL_ACCEPTED),
    ])
    .await;
    let d = setup(url, Arc::new(Gate::with_badge(0)), None);
    d.ring(event(PushKind::BotReply));
    assert_eq!(receive(&mut rx).await.1["kind"], "bot_reply");
    wait_for(&d, |s| s.sent == 1).await;
    d.dismiss(&tid(), 0);
    // An empty body and two partial results are three refused attempts: the dismiss stays pending.
    for _ in 0..3 {
        assert_eq!(receive(&mut rx).await.1["kind"], "dismiss");
    }
    wait_for(&d, |s| s.failed == 1).await;
    // The next settle sends it again, and a whole result retires it.
    d.dismiss(&tid(), 0);
    assert_eq!(receive(&mut rx).await.1["kind"], "dismiss");
    wait_for(&d, |s| s.sent == 2).await;
    task.abort();
}

/// A panic while the doorbell state is locked must not turn every later ring, run timer and stats
/// read into a second panic: the doorbell keeps delivering with the state as it stands.
#[tokio::test]
async fn a_poisoned_state_lock_keeps_the_doorbell_ringing() {
    let (url, mut rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let d = setup(url, Arc::new(Gate::with_badge(0)), None);
    let shared = d.shared.clone().expect("spawned doorbell has shared state");
    let poisoned = std::thread::spawn(move || {
        let _guard = shared.state.lock();
        panic!("poison the doorbell state");
    })
    .join();
    assert!(poisoned.is_err());
    assert!(d.shared.as_ref().is_some_and(|s| s.state.is_poisoned()));

    d.note_run_started(&tid());
    assert!(d.take_run_duration_ms(&tid()).is_some());
    d.ring(event(PushKind::BotReply));
    assert_eq!(receive(&mut rx).await.1["kind"], "bot_reply");
    wait_for(&d, |s| s.sent == 1).await;
    task.abort();
}

// Phone alerts on the live socket (capability phone_alerts/1): the doorbell's own decision, with or without a relay.
fn phone_only(gate: Arc<dyn OutputGate>, idle: Option<Duration>, hub: &PhoneAlertHub) -> Doorbell {
    Doorbell::spawn_routes(
        None,
        gate,
        Arc::new(FixedProbe(idle)),
        Timeouts::default(),
        Some(hub.clone()),
    )
    .expect("doorbell HTTP client")
}
async fn next_alert(rx: &mut tokio::sync::broadcast::Receiver<PhoneAlert>) -> PhoneAlert {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
}
#[tokio::test]
async fn without_a_relay_every_alert_it_lets_through_reaches_the_phone_feed_alone() {
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    // Away (no idle reading): nothing holds the alerts back.
    let d = phone_only(Arc::new(Gate::allow(true)), None, &hub);
    d.ring(event(PushKind::Dismiss));
    let mut ask = event(PushKind::NeedsYou);
    ask.request_id = Some("req_1".into());
    d.ring(ask);
    d.ring(event(PushKind::TurnFailed));
    let first = next_alert(&mut rx).await;
    assert_eq!(first.kind, goat2_contracts::PhoneAlertKind::NeedsYou);
    assert_eq!(first.request_id.as_deref(), Some("req_1"));
    assert_eq!(first.bot_id.as_deref(), Some("main"));
    assert!(!first.via_push);
    let second = next_alert(&mut rx).await;
    assert_eq!(second.kind, goat2_contracts::PhoneAlertKind::TurnFailed);
    assert_ne!(first.event_id, second.event_id);
    assert!(matches!(
        second.frame(),
        goat2_contracts::HostFrame::PhoneAlert {
            via_push: false,
            ..
        }
    ));
    // A silent dismiss never became an alert, and nothing went to a relay.
    assert!(rx.try_recv().is_err());
    assert_eq!(d.stats().sent, 0);
    assert_eq!(d.stats().skipped_creds, 0);
}
#[tokio::test]
async fn without_a_relay_the_first_input_clears_a_reply_that_outlived_an_answered_ask() {
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let d = phone_only(Arc::new(Gate::allow(true)), None, &hub);
    let mut reply = event(PushKind::BotReply);
    reply.seq = 7;
    d.ring(reply);
    next_alert(&mut rx).await;
    let dismissals = goat2_host_kit::notification_dismiss::DismissHub::default();
    let mut dismissed = dismissals.subscribe();
    let (gate, thread) = (Gate::allow(true), tid());
    let settle = crate::push::dismiss::Settle {
        hub: &dismissals,
        doorbell: Some(&d),
        gate: &gate,
        thread: &thread,
        open_asks: 0,
    };
    settle.resolved(&[serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/log_line/request_resolved_saved.json"
    ))
    .unwrap()]);
    let answered = dismissed.try_recv().unwrap();
    assert_eq!(
        answered.reason,
        goat2_contracts::NotificationDismissReason::RequestResolved
    );
    // An open window moved the mark there before the person came back.
    settle.read(&ThreadRead::new(7, false, true), &mut None);
    settle.read(&ThreadRead::new(7, true, false), &mut None);
    let read = dismissed.try_recv().unwrap();
    assert_eq!(
        read.reason,
        goat2_contracts::NotificationDismissReason::ThreadRead
    );
}
#[tokio::test]
async fn an_alert_without_a_log_line_is_not_taken_for_read() {
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let d = phone_only(Arc::new(Gate::allow(true)), None, &hub);
    // The thread was read to its end before a routine failed to start there.
    d.cancel_thread_read(&tid(), 7);
    let mut written = event(PushKind::TurnFailed);
    written.seq = 7;
    d.ring(written);
    let mut never_started = event(PushKind::TurnFailed);
    never_started.content.subtitle = Some("Morning check".into());
    d.ring(never_started);
    let alert = next_alert(&mut rx).await;
    assert_eq!(alert.shown.subtitle.as_deref(), Some("Morning check"));
}
#[tokio::test]
async fn the_preview_reaches_the_phone_socket_and_never_the_push_relay() {
    let (url, mut relay_rx, task) = relay(vec![accepted(ALL_ACCEPTED)]).await;
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let d = Doorbell::spawn_routes(
        Some(Relay {
            cfg: PushRelayConfig {
                base_url: url,
                account_override: None,
                suppress_window: Duration::from_secs(60),
                seal_v1_enabled: true,
            },
            creds: Arc::new(Credentials),
        }),
        Arc::new(Gate::allow(true)),
        Arc::new(FixedProbe(None)),
        Timeouts::default(),
        Some(hub.clone()),
    )
    .expect("doorbell HTTP client");
    let mut reply = event(PushKind::BotReply);
    reply.content.body = Some("Deploy key rotated for staging".into());
    d.ring(reply);
    let alert = next_alert(&mut rx).await;
    assert_eq!(
        alert.shown.body.as_deref(),
        Some("Deploy key rotated for staging")
    );
    assert!(alert.via_push);
    let (_, body) = receive(&mut relay_rx).await;
    verify(&body);
    assert_eq!(body["kind"], "bot_reply");
    assert!(
        !body.to_string().contains("Deploy key"),
        "the relay body carries no message text: {body}"
    );
    task.abort();
}

#[tokio::test]
async fn hide_previews_redacts_sensitive_body_while_preserving_thread_routing_and_delivery() {
    struct PrivacyGate(bool);
    impl OutputGate for PrivacyGate {
        fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
            Box::pin(async { true })
        }
        fn notification_settings(&self) -> HostNotificationSettings {
            HostNotificationSettings {
                hide_previews: self.0,
                ..HostNotificationSettings::default()
            }
        }
    }

    let (url, mut relay_rx, task) =
        relay(vec![accepted(ALL_ACCEPTED), accepted(ALL_ACCEPTED)]).await;
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let spawn_with_privacy = |hide: bool| {
        Doorbell::spawn_routes(
            Some(Relay {
                cfg: PushRelayConfig {
                    base_url: url.clone(),
                    account_override: None,
                    suppress_window: Duration::from_secs(60),
                    seal_v1_enabled: true,
                },
                creds: Arc::new(Credentials),
            }),
            Arc::new(PrivacyGate(hide)),
            Arc::new(FixedProbe(None)),
            Timeouts::default(),
            Some(hub.clone()),
        )
        .expect("doorbell HTTP client")
    };

    // Enabled: no words leave the host, while routing and delivery stay intact.
    let redacted_doorbell = spawn_with_privacy(true);
    let mut sensitive = event(PushKind::NeedsYou);
    sensitive.request_id = Some("req_secret".into());
    sensitive.content.body = Some("Approve wire transfer for $42,000?".into());
    redacted_doorbell.ring(sensitive);

    let alert = next_alert(&mut rx).await;
    assert_eq!(alert.thread_id, ThreadId::from("thr_opaque_1"));
    assert_eq!(alert.bot_id.as_deref(), Some("main"));
    assert_eq!(alert.request_id.as_deref(), Some("req_secret"));
    assert_eq!(
        alert.shown.body.as_deref(),
        None,
        "the phone words a hidden alert itself"
    );
    assert!(alert.via_push);
    let (_, relay_body) = receive(&mut relay_rx).await;
    verify(&relay_body);
    assert_eq!(relay_body["threadId"], "thr_opaque_1");
    assert!(!relay_body.to_string().contains("42,000"));

    // Disabled (default): normal preview text is preserved.
    let normal_doorbell = spawn_with_privacy(false);
    let mut normal = event(PushKind::BotReply);
    normal.content.body = Some("Build finished cleanly".into());
    normal_doorbell.ring(normal);

    let unredacted = next_alert(&mut rx).await;
    assert_eq!(unredacted.thread_id, ThreadId::from("thr_opaque_1"));
    assert_eq!(
        unredacted.shown.body.as_deref(),
        Some("Build finished cleanly")
    );
    let (_, normal_body) = receive(&mut relay_rx).await;
    verify(&normal_body);
    assert_eq!(normal_body["threadId"], "thr_opaque_1");

    task.abort();
}
#[tokio::test]
async fn without_a_relay_alerts_reach_the_phone_at_the_desktop_and_a_closed_gate_still_holds() {
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let d = phone_only(Arc::new(Gate::allow(true)), Some(Duration::ZERO), &hub);
    d.ring(event(PushKind::TurnCompleted));
    assert_eq!(
        next_alert(&mut rx).await.kind,
        goat2_contracts::PhoneAlertKind::TurnCompleted
    );
    let refused = phone_only(Arc::new(Gate::allow(false)), None, &hub);
    refused.ring(event(PushKind::NeedsYou));
    wait_for(&refused, |s| s.skipped_gate == 1).await;
    assert!(rx.try_recv().is_err());
}
#[tokio::test]
async fn without_a_relay_a_held_ask_reaches_the_phone_only_when_the_person_leaves_and_never_once_answered()
 {
    use goat2_contracts::HostNotificationSettings;
    struct HoldingGate;
    impl OutputGate for HoldingGate {
        fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
            Box::pin(async { true })
        }
        fn notification_settings(&self) -> HostNotificationSettings {
            HostNotificationSettings {
                phone_delivery: Some(PhoneDelivery::WhenAway),
                phone_only_when_away: Some(true),
                held_escalation_secs: 300,
                ..HostNotificationSettings::default()
            }
        }
        fn has_active_desktop(&self) -> bool {
            true
        }
    }
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let d = phone_only(Arc::new(HoldingGate), Some(Duration::ZERO), &hub);
    let tid = ThreadId::new("thr_opaque_1");
    let mut answered = event(PushKind::NeedsYou);
    answered.request_id = Some("req_answered".into());
    d.ring(answered);
    let mut open = event(PushKind::NeedsYou);
    open.request_id = Some("req_open".into());
    d.ring(open);
    // Both are held while the desktop is in use; one is answered there.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            {
                let state = d.shared.as_ref().unwrap().state.lock().unwrap();
                if state.queue.is_empty() && state.held.len() == 2 {
                    break;
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    d.cancel_request(&tid, "req_answered");
    assert!(rx.try_recv().is_err());
    // The person leaves the desktop: the still-open ask reaches the phone.
    d.flush_held_on_away();
    let alert = next_alert(&mut rx).await;
    assert_eq!(alert.request_id.as_deref(), Some("req_open"));
    assert!(rx.try_recv().is_err());
}
#[tokio::test]
async fn with_a_relay_the_phone_feed_gets_the_alert_when_the_host_admits_it_not_after_the_relay_answers()
 {
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    // The relay holds its answer until released: a slow or failing relay must not delay the phone.
    let (url, mut relay_rx, task) = relay(vec![format!("wait:{}", accepted(ALL_ACCEPTED))]).await;
    let d = Doorbell::spawn_routes(
        Some(Relay {
            cfg: PushRelayConfig {
                base_url: url,
                account_override: None,
                suppress_window: Duration::from_secs(60),
                seal_v1_enabled: true,
            },
            creds: Arc::new(Credentials),
        }),
        Arc::new(Gate::allow(true)),
        Arc::new(FixedProbe(None)),
        Timeouts {
            connect: Duration::from_millis(500),
            total: Duration::from_secs(30),
            backoff_base: Duration::from_millis(1),
        },
        Some(hub.clone()),
    )
    .expect("doorbell HTTP client");
    let mut ask = event(PushKind::NeedsYou);
    ask.request_id = Some("req_1".into());
    d.ring(ask);
    let alert = next_alert(&mut rx).await;
    let (_, body) = receive(&mut relay_rx).await;
    // The relay still has not answered, and the phone already has the alert, under the push's event id.
    assert_eq!(d.stats().sent, 0);
    assert_eq!(alert.request_id.as_deref(), Some("req_1"));
    assert!(alert.via_push);
    assert_eq!(body["eventId"].as_str(), Some(alert.event_id.as_str()));
    RELAY_RELEASE.notify_one();
    wait_for(&d, |s| s.sent == 1).await;
    assert!(rx.try_recv().is_err(), "one alert per event");
    task.abort();
}

struct NoCredentials;
impl CredentialSource for NoCredentials {
    fn load(&self) -> Result<PushCredentials, CredError> {
        Err(CredError::Read)
    }
}
fn with_relay(url: String, creds: Arc<dyn CredentialSource>, hub: &PhoneAlertHub) -> Doorbell {
    Doorbell::spawn_routes(
        Some(Relay {
            cfg: PushRelayConfig {
                base_url: url,
                account_override: None,
                suppress_window: Duration::from_secs(60),
                seal_v1_enabled: true,
            },
            creds,
        }),
        Arc::new(Gate::allow(true)),
        Arc::new(FixedProbe(None)),
        Timeouts {
            connect: Duration::from_millis(500),
            total: Duration::from_secs(30),
            backoff_base: Duration::from_millis(1),
        },
        Some(hub.clone()),
    )
    .expect("doorbell HTTP client")
}
const NONE_REACHED: &str =
    r#"{"accepted":0,"coalesced":0,"duplicate":0,"rateLimited":0,"unavailable":0}"#;
#[tokio::test]
async fn changed_scope_stops_retry_and_phone_fallback() {
    struct ChangingGate(std::sync::atomic::AtomicUsize);
    impl OutputGate for ChangingGate {
        fn allowed<'a>(&'a self, _: &'a ThreadId) -> BoxFuture<'a, bool> {
            Box::pin(async move { self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 })
        }
    }
    let hub = PhoneAlertHub::default();
    let mut alerts = hub.subscribe();
    let (url, mut requests, task) = relay(vec![response("503 Service Unavailable", "")]).await;
    let d = Doorbell::spawn_routes(
        Some(Relay {
            cfg: PushRelayConfig {
                base_url: url,
                account_override: None,
                suppress_window: Duration::from_secs(60),
                seal_v1_enabled: true,
            },
            creds: Arc::new(Credentials),
        }),
        Arc::new(ChangingGate(std::sync::atomic::AtomicUsize::new(0))),
        Arc::new(FixedProbe(None)),
        Timeouts {
            connect: Duration::from_millis(500),
            total: Duration::from_secs(2),
            backoff_base: Duration::from_millis(1),
        },
        Some(hub),
    )
    .unwrap();
    d.ring(event(PushKind::TurnFailed));
    assert!(next_alert(&mut alerts).await.via_push);
    receive(&mut requests).await;
    wait_for(&d, |s| s.failed == 1).await;
    assert!(
        requests.try_recv().is_err(),
        "scope change must prevent retry"
    );
    assert!(
        alerts.try_recv().is_err(),
        "scope change must prevent socket fallback"
    );
    task.abort();
}
#[tokio::test]
async fn a_push_that_did_not_reach_every_device_falls_back_to_the_phone_socket_once() {
    for answers in [
        vec![response("503 Service Unavailable", "")],
        vec![accepted(RATE_LIMITED)],
        vec![accepted(NONE_REACHED)],
    ] {
        let hub = PhoneAlertHub::default();
        let mut rx = hub.subscribe();
        let (url, _relay_rx, task) = relay(answers).await;
        let d = with_relay(url, Arc::new(Credentials), &hub);
        d.ring(event(PushKind::TurnFailed));
        let first = next_alert(&mut rx).await;
        assert!(first.via_push);
        let fallback = next_alert(&mut rx).await;
        assert!(!fallback.via_push, "the phone shows it itself");
        assert_eq!(fallback.event_id, first.event_id, "one event, one banner");
        wait_for(&d, |s| s.sent + s.failed == 1).await;
        assert!(rx.try_recv().is_err());
        task.abort();
    }
}
#[tokio::test]
async fn unreadable_push_credentials_fall_back_to_the_phone_socket() {
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let d = with_relay("http://127.0.0.1:9".into(), Arc::new(NoCredentials), &hub);
    d.ring(event(PushKind::NeedsYou));
    let first = next_alert(&mut rx).await;
    let fallback = next_alert(&mut rx).await;
    assert!(first.via_push && !fallback.via_push);
    assert_eq!(fallback.event_id, first.event_id);
}
#[tokio::test]
async fn an_ask_answered_while_its_push_is_in_flight_never_falls_back() {
    let hub = PhoneAlertHub::default();
    let mut rx = hub.subscribe();
    let (url, mut relay_rx, task) = relay(vec![
        format!("wait:{}", response("503 Service Unavailable", "")),
        response("503 Service Unavailable", ""),
    ])
    .await;
    let d = with_relay(url, Arc::new(Credentials), &hub);
    let mut ask = event(PushKind::NeedsYou);
    ask.request_id = Some("req_1".into());
    d.ring(ask);
    assert!(next_alert(&mut rx).await.via_push);
    let _ = receive(&mut relay_rx).await;
    // Answered on the desktop while the relay still holds the push; then the relay fails.
    d.cancel_request(&ThreadId::new("thr_opaque_1"), "req_1");
    RELAY_RELEASE.notify_one();
    wait_for(&d, |s| s.failed == 1).await;
    assert!(
        rx.try_recv().is_err(),
        "a settled ask never reaches the phone again"
    );
    task.abort();
}

#[path = "send_tests.rs"]
mod sealed_push;
