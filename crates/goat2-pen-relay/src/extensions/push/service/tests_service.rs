//! Service tests: Go's defaults and settings rules, alert copy and collapse ids, token buckets, the wall-clock
//! arithmetic, lock independence (`push_internal_test.go`) and closing.

use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, UNIX_EPOCH};

use super::testutil::{FakeProvider, ManualClock};
use super::*;
use crate::extensions::push::provider::{
    PUSH_KIND_BOT_REPLY, PUSH_KIND_DISMISS, PUSH_KIND_NEEDS_YOU, PUSH_KIND_TURN_COMPLETED,
    PUSH_PLATFORM_IOS, PushProvider,
};

fn ios_config(clock: Arc<ManualClock>) -> PushConfig {
    let mut cfg = PushConfig {
        clock,
        ..PushConfig::default()
    };
    cfg.providers.insert(
        PUSH_PLATFORM_IOS.into(),
        FakeProvider::new() as Arc<dyn PushProvider>,
    );
    cfg
}

fn reg(account: &str, device: &str, ts_ms: i64) -> Registration {
    Registration {
        account: account.into(),
        device: device.into(),
        platform: "ios".into(),
        env: "production".into(),
        token: format!("tok-{device}"),
        owner: [0; 32],
        ts_ms,
        erasures: 0,
    }
}

fn needs_you(account: &str, event: &str) -> Notify {
    Notify {
        account: account.into(),
        event_id: event.into(),
        kind: PUSH_KIND_NEEDS_YOU.into(),
        ttl: DEFAULT_PUSH_NEEDS_YOU_TTL,
        host: [0; 32],
        ..Notify::default()
    }
}

#[tokio::test]
async fn p3d_defaults_match_go() {
    let p = PushService::new(PushConfig::default()).unwrap();
    let s = &p.shared.cfg;
    assert_eq!((s.max_devices_per_account, s.max_devices), (16, 100_000));
    assert_eq!(s.coalesce_window, Duration::from_secs(3));
    assert_eq!(
        (s.needs_you_ttl, s.bot_reply_ttl),
        (Duration::from_secs(300), Duration::from_secs(3600))
    );
    assert_eq!((s.device_rate, s.device_burst), (1.0 / 3.0, 10.0));
    assert_eq!((s.host_rate, s.host_burst), (10.0, 50.0));
    assert_eq!((s.notify_source_rate, s.notify_source_burst), (30.0, 100.0));
    assert_eq!((s.workers, s.queue_size), (8, 4096));
    assert_eq!(s.send_timeout, Duration::from_secs(15));
    assert_eq!((s.dedupe_entries, s.compact_every), (200_000, 1024));
    assert_eq!(s.save_every, Duration::from_secs(2));
    assert!(s.store.is_none());
    assert_eq!(PUSH_SKEW, Duration::from_secs(300));
    assert_eq!(PUSH_DEDUPE_TTL, Duration::from_secs(660));
    assert_eq!(PUSH_TOMBSTONE_TTL, Duration::from_secs(660));
    p.close().await.unwrap();
}

#[tokio::test]
async fn p3d_settings_rules_match_go() {
    // The notify source limit is at least the host limit; TTLs are capped; the account cap fits the total cap.
    let p = PushService::new(PushConfig {
        host_rate: 40.0,
        host_burst: 500.0,
        needs_you_ttl: Duration::from_secs(7200),
        bot_reply_ttl: Duration::from_secs(48 * 3600),
        max_devices_per_account: 50,
        max_devices: 20,
        device_rate: f64::NAN,
        ..PushConfig::default()
    })
    .unwrap();
    let s = &p.shared.cfg;
    assert_eq!((s.notify_source_rate, s.notify_source_burst), (40.0, 500.0));
    assert_eq!(
        (s.needs_you_ttl, s.bot_reply_ttl),
        (MAX_PUSH_NEEDS_YOU_TTL, MAX_PUSH_BOT_REPLY_TTL)
    );
    assert_eq!((s.max_devices_per_account, s.max_devices), (20, 20));
    assert_eq!(
        s.device_rate, DEFAULT_PUSH_DEVICE_RATE,
        "NaN takes the default"
    );
    p.close().await.unwrap();

    let mut cfg = PushConfig::default();
    cfg.providers.insert(
        "windows\n".into(),
        FakeProvider::new() as Arc<dyn PushProvider>,
    );
    let err = PushService::new(cfg).expect_err("unknown platform accepted");
    assert_eq!(
        err.to_string(),
        r#"relayserver: push provider for unknown platform "windows\n""#
    );
}

#[test]
fn p3d_alert_copy_and_collapse_ids_match_go() {
    let base = |kind: &str| Notify {
        account: "a".into(),
        event_id: "ev-1".into(),
        kind: kind.into(),
        ttl: Duration::from_secs(60),
        badge: Some(2),
        thread_id: "thr".into(),
        bot_id: "main".into(),
        environment_id: "node".into(),
        ..Notify::default()
    };
    let m = notify::message(&base(PUSH_KIND_BOT_REPLY));
    assert_eq!(
        (m.title.as_str(), m.body.as_str(), m.collapse_id.as_str()),
        ("GOAT", "New bot reply", "goat-bot-reply")
    );
    assert_eq!(
        (m.badge, m.ttl, m.thread_id.as_str(), m.bot_id.as_str()),
        (Some(2), Duration::from_secs(60), "thr", "main")
    );
    let m = notify::message(&base(PUSH_KIND_NEEDS_YOU));
    assert_eq!(
        (m.body.as_str(), m.collapse_id.as_str()),
        ("Needs your attention", "")
    );
    let m = notify::message(&base(PUSH_KIND_TURN_COMPLETED));
    assert_eq!(
        (m.body.as_str(), m.collapse_id.as_str()),
        ("Turn finished", "goat-turn:thr")
    );
    // A dismiss has no copy, no bot and no collapse id (push_dismiss_test.go:TestDismissMessageHasNoCopyAndNeedsAThread).
    let m = notify::message(&base(PUSH_KIND_DISMISS));
    assert_eq!(
        (
            m.title.as_str(),
            m.body.as_str(),
            m.collapse_id.as_str(),
            m.bot_id.as_str()
        ),
        ("", "", "", "")
    );
    assert_eq!(
        (
            m.kind.as_str(),
            m.thread_id.as_str(),
            m.environment_id.as_str(),
            m.badge
        ),
        (PUSH_KIND_DISMISS, "thr", "node", Some(2))
    );

    assert_eq!(notify::turn_collapse_id("", "ev"), "ev");
    let long = "e".repeat(65);
    let want = format!(
        "goat-turn:{}",
        &hex::encode(<sha2::Sha256 as sha2::Digest>::digest(long.as_bytes()))[..32]
    );
    assert_eq!(notify::turn_collapse_id("", &long), want);
    assert_eq!(
        notify::turn_collapse_id(&"t".repeat(54), "ev"),
        format!("goat-turn:{}", "t".repeat(54))
    );
    assert_eq!(notify::turn_collapse_id(&"t".repeat(55), "ev").len(), 42);
    assert_eq!(notify::dismiss_collapse_id("thr"), "goat-dismiss:thr");
    assert_eq!(notify::dismiss_collapse_id(&"t".repeat(52)).len(), 45);
}

#[test]
fn p3d_dedupe_key_is_gos_sha256_prefix() {
    let mut h = <sha2::Sha256 as sha2::Digest>::new();
    sha2::Digest::update(&mut h, b"acct\0ev\0dev\0");
    let sum = sha2::Digest::finalize(h);
    assert_eq!(notify::dedupe_key("acct", "ev", "dev")[..], sum[..16]);
}

#[test]
fn p3d_bucket_matches_go() {
    let t0: i128 = 1_000_000_000_000;
    let sec = 1_000_000_000;
    let mut b = registry::Bucket::default();
    assert!(b.full(t0, 1.0, 2.0), "an unused bucket is full");
    assert!(b.take(t0, 1.0, 2.0) && b.take(t0, 1.0, 2.0));
    assert!(!b.take(t0, 1.0, 2.0), "burst spent");
    assert!(!b.full(t0 + sec, 1.0, 2.0));
    assert!(b.take(t0 + sec, 1.0, 2.0), "one token per second");
    assert!(
        !b.take(t0 - sec, 1.0, 2.0),
        "a clock that steps back adds nothing"
    );
    assert!(b.full(t0 + 10 * sec, 1.0, 2.0));

    // A full keyed map drops idle buckets first, and refuses when every bucket is busy.
    let mut m = std::collections::HashMap::new();
    assert!(registry::take_keyed(
        &mut m,
        "a".to_string(),
        t0,
        1.0,
        1.0,
        2
    ));
    assert!(registry::take_keyed(
        &mut m,
        "b".to_string(),
        t0,
        1.0,
        1.0,
        2
    ));
    assert!(!registry::take_keyed(
        &mut m,
        "c".to_string(),
        t0,
        1.0,
        1.0,
        2
    ));
    assert!(registry::take_keyed(
        &mut m,
        "c".to_string(),
        t0 + sec,
        1.0,
        1.0,
        2
    ));
    assert_eq!(m.len(), 1);
}

#[test]
fn p3d_wall_clock_arithmetic_matches_go() {
    assert_eq!(unix_ms(0), 0);
    assert_eq!(unix_ms(1_999_999), 1);
    assert_eq!(unix_ms(-1), -1, "UnixMilli floors");
    assert_eq!(unix_ms(-1_000_000), -1);
    assert_eq!(unix_ms(-1_000_001), -2);
    // Windows SystemTime (FILETIME) has 100 ns tick granularity, so sub-100 ns offsets truncate to 0 there.
    assert_eq!(wall_ns(UNIX_EPOCH + Duration::from_nanos(500)), 500);
    assert_eq!(wall_ns(UNIX_EPOCH - Duration::from_nanos(500)), -500);
    #[cfg(not(windows))]
    {
        assert_eq!(wall_ns(UNIX_EPOCH + Duration::from_nanos(5)), 5);
        assert_eq!(wall_ns(UNIX_EPOCH - Duration::from_nanos(5)), -5);
    }
    assert_eq!(from_unix_ms(-3), -3_000_000);
}

#[tokio::test]
async fn p3d_allow_source_does_not_contend_on_the_state_lock() {
    let p = Arc::new(PushService::new(PushConfig::default()).unwrap());
    let guard = p.shared.state();
    let (tx, rx) = std_mpsc::channel();
    let q = p.clone();
    std::thread::spawn(move || {
        let _ = tx.send(q.allow_source("198.51.100.1") && q.allow_notify_source("198.51.100.1"));
    });
    let got = rx.recv_timeout(Duration::from_secs(2));
    drop(guard);
    assert_eq!(
        got,
        Ok(true),
        "allow_source blocked on the state lock or refused a fresh source"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p3d_store_compaction_does_not_block_notify_or_stats() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let now = clock.now_ms();
    let mut cfg = ios_config(clock);
    cfg.store_path = Some(path.clone());
    cfg.compact_every = 2;
    let p = Arc::new(PushService::new(cfg).unwrap());
    p.register(Registration {
        account: "acct_compact".into(),
        ..reg("acct_compact", "dev-1", now)
    })
    .unwrap();

    let (entered_tx, entered_rx) = std_mpsc::channel::<()>();
    let (release_tx, release_rx) = std_mpsc::channel::<()>();
    let entered_tx = std::sync::Mutex::new(Some(entered_tx));
    let release_rx = std::sync::Mutex::new(release_rx);
    let target = path.clone();
    p.set_hooks(move |h| {
        h.write_atomic = Some(Arc::new(move |at: &std::path::Path, b: &[u8]| {
            if at == target
                && let Some(tx) = entered_tx.lock().unwrap().take()
            {
                let _ = tx.send(());
                let _ = release_rx.lock().unwrap().recv();
            }
            store::write_file_atomic(at, b)
        }));
    });
    let q = p.clone();
    let reg_done = std::thread::spawn(move || q.register(reg("acct_compact", "dev-2", now + 1)));
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("compaction did not reach the write hook");

    // While the compaction is stalled in its atomic write, stats, the source limits and notify all complete.
    let (done_tx, done_rx) = std_mpsc::channel();
    let q = p.clone();
    std::thread::spawn(move || {
        let r = (|| {
            if q.stats().registered != 2 {
                return Err("unexpected registered count during compaction".to_string());
            }
            if !q.allow_source("203.0.113.10") || !q.allow_notify_source("203.0.113.10") {
                return Err("rate limiter refused a fresh source during compaction".into());
            }
            let res = q
                .notify(needs_you("acct_compact", "ev-during-compact"))
                .map_err(|e| e.to_string())?;
            if res.accepted != 2 {
                return Err(format!(
                    "expected 2 accepted notifications during compaction: {res:?}"
                ));
            }
            Ok(())
        })();
        let _ = done_tx.send(r);
    });
    let got = done_rx.recv_timeout(Duration::from_secs(2));
    release_tx.send(()).unwrap();
    assert_eq!(
        got,
        Ok(Ok(())),
        "concurrent push operations stalled behind store compaction"
    );
    reg_done.join().unwrap().expect("register with compaction");
}

#[tokio::test]
async fn p3d_close_is_idempotent_and_refuses_afterwards() {
    let clock = ManualClock::new();
    let now = clock.now_ms();
    let p = Arc::new(PushService::new(ios_config(clock)).unwrap());
    p.register(reg("acct", "dev-1", now)).unwrap();
    let (a, b) = tokio::join!(p.close(), p.close());
    a.unwrap();
    b.unwrap();
    p.close().await.unwrap();
    assert_eq!(
        p.register(reg("acct", "dev-2", now)),
        Err(RegistryError::Closed)
    );
    assert_eq!(
        p.unregister("acct", "dev-1", &[0; 32], now + 1),
        Err(RegistryError::Closed)
    );
    assert_eq!(
        p.notify(needs_you("acct", "ev")).map(|_| ()),
        Err(NotifyError::Closed)
    );
    assert!(
        p.shared.tasks_finished(),
        "workers and the background task stopped"
    );
}

#[tokio::test(start_paused = true)]
async fn p3d_a_stuck_send_is_bounded_by_the_send_timeout() {
    let bp = super::testutil::BlockingProvider::new();
    let clock = ManualClock::new();
    let now = clock.now_ms();
    let mut cfg = PushConfig {
        clock,
        send_timeout: Duration::from_secs(2),
        ..PushConfig::default()
    };
    cfg.providers.insert(
        PUSH_PLATFORM_IOS.into(),
        bp.clone() as Arc<dyn PushProvider>,
    );
    let p = Arc::new(PushService::new(cfg).unwrap());
    p.register(reg("acct", "dev-1", now)).unwrap();
    assert_eq!(p.notify(needs_you("acct", "ev-1")).unwrap().accepted, 1);
    assert_eq!(bp.started().await, "ev-1");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        p.stats().failed,
        1,
        "a send past its timeout counts as failed"
    );
    p.close().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn p3d_close_drops_pending_coalesced_replies() {
    let clock = ManualClock::new();
    let now = clock.now_ms();
    let ios = FakeProvider::new();
    let mut cfg = PushConfig {
        clock,
        coalesce_window: Duration::from_secs(5),
        ..PushConfig::default()
    };
    cfg.providers.insert(
        PUSH_PLATFORM_IOS.into(),
        ios.clone() as Arc<dyn PushProvider>,
    );
    let p = Arc::new(PushService::new(cfg).unwrap());
    p.register(reg("acct", "dev-1", now)).unwrap();
    let reply = |ev: &str| Notify {
        kind: PUSH_KIND_BOT_REPLY.into(),
        ttl: DEFAULT_PUSH_BOT_REPLY_TTL,
        ..needs_you("acct", ev)
    };
    assert_eq!(p.notify(reply("r-1")).unwrap().accepted, 1);
    assert_eq!(p.notify(reply("r-2")).unwrap().coalesced, 1);
    assert_eq!(ios.next().await.msg.event_id, "r-1");
    p.close().await.unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    ios.none();
}
